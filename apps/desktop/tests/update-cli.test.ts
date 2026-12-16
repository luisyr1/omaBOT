import assert from 'node:assert/strict';
import { test } from 'node:test';
import { get } from 'svelte/store';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { desktopUpdateNotice, tauriUpdateNotice } from '../src/lib/updateTauri.ts';
import { createUpdateNotice } from '../src/lib/update.ts';
import { cliAdapter, type RunUpdate } from '../src/lib/updateCli.ts';

const id = '00000000-0000-0000-0000-000000000001';
const offer = {
  schema: 1, type: 'result', message: 'Disponible', status: 'available', can_install: true,
  origin: { channel: 'development', url: 'https://example.invalid/r', branch: 'next' },
  installed: { version: '1', sha: 'a'.repeat(40) },
  candidate: { version: '1', sha: 'b'.repeat(64) },
};
const result = (status: string) => ({
  schema: 1, type: 'result', can_install: false, status, operation_id: id,
});
const progress = (stage: string) => ({ schema: 1, type: 'progress', stage, operation_id: id });

function fixture() {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
    removeItem: (key: string) => values.delete(key),
  };
  const calls: Parameters<RunUpdate>[0][] = [];
  const pending = Promise.withResolvers<unknown>();
  let emit!: (event: unknown) => void;
  const fake = {
    check: structuredClone(offer),
    saved: result('installed') as unknown,
    emit: (event: unknown) => emit(event),
    calls, pending, storage,
    open(profile = 'omabot') {
      return createUpdateNotice(cliAdapter(profile, storage, async (request, report) => {
        calls.push(request);
        switch (request.action) {
          case 'check': return fake.check;
          case 'install': emit = report!; return pending.promise;
          case 'cancel': return result('cancel_requested');
          case 'result': return fake.saved;
        }
      }));
    },
  };
  return fake;
}

function mockWindow(t: { after(fn: () => void): void }) {
  Object.defineProperty(globalThis, 'window', { value: { crypto }, configurable: true });
  t.after(() => {
    clearMocks();
    Reflect.deleteProperty(globalThis, 'window');
  });
}

test('Tauri reabre con el perfil nativo y recupera el progreso tras un fallo sin UUID', async t => {
  const { storage } = fixture();
  mockWindow(t);
  const calls: unknown[] = [];
  mockIPC((command, args) => {
    if (command === 'update_profile') return 'omabot';
    assert.equal(command, 'run_update');
    const { operation, progress: channel } = args as {
      operation: Parameters<RunUpdate>[0]; progress: { onmessage(value: unknown): void };
    };
    calls.push(operation);
    if (operation.action === 'check') return offer;
    if (operation.action === 'install') {
      channel.onmessage(progress('restarting'));
      return { schema: 1, type: 'result', status: 'state_error', can_install: false };
    }
    return result('installed');
  });
  const notice = await tauriUpdateNotice(storage);
  await notice.check();
  await notice.install();
  assert.deepEqual(get(notice), { state: 'failed' });
  assert.equal(storage.getItem('omabot.update.omabot'), id);
  const reopened = await tauriUpdateNotice(storage);
  await reopened.check();
  assert.deepEqual(get(reopened), { state: 'updated', reopen: false });
  assert.deepEqual(calls, [
    { action: 'check' }, { action: 'install', origin: offer.origin, sha: offer.candidate.sha },
    { action: 'result', id },
  ]);
});

test('Una respuesta que no es una comprobación válida no muestra aviso', async () => {
  for (const change of [
    { schema: 2 }, { status: 'up_to_date' }, { can_install: 1 }, { operation_id: id },
    { candidate: offer.installed }, { candidate: { version: '1', sha: 'abcd' } },
  ]) {
    const fake = fixture();
    Object.assign(fake.check, change);
    const notice = fake.open();
    await notice.check();
    assert.equal(get(notice), undefined);
    await notice.install();
    assert.deepEqual(fake.calls, [{ action: 'check' }]);
  }
});

test('Sin permiso, con perfil explícito o con destino no válido queda el aviso informativo', async () => {
  for (const [profile, change] of [
    ['omabot', { can_install: false }],
    ['omabot-demo', {}],
    ...[{ channel: 'production' }, { url: 'http://example.invalid/r' },
      { url: 'https://example.invalid/../r' }, { branch: '--json' }, { branch: 'a b' }]
      .map(fields => ['omabot', { origin: { ...offer.origin, ...fields } }] as const),
  ] as const) {
    const fake = fixture();
    Object.assign(fake.check, change);
    const notice = fake.open(profile);
    await notice.check();
    assert.deepEqual(get(notice), { state: 'checked', offer: { ...fake.check, can_install: false } });
    await notice.install();
    assert.deepEqual(fake.calls, [{ action: 'check' }]);
  }
});

test('Tauri con perfil explícito avisa sin ofrecer la instalación', async t => {
  const { storage } = fixture();
  mockWindow(t);
  const calls: unknown[] = [];
  mockIPC((command, args) => {
    if (command === 'update_profile') return 'omabot-demo';
    calls.push((args as { operation: unknown }).operation);
    return offer;
  });
  const notice = await tauriUpdateNotice(storage);
  await notice.check();
  assert.deepEqual(get(notice), { state: 'checked', offer: { ...offer, can_install: false } });
  await notice.install();
  assert.deepEqual(calls, [{ action: 'check' }]);
});

test('Los estados de error anteriores al contrato publicado o un reason ajeno no se aceptan', async () => {
  for (const response of [
    result('profile_error'), result('build_error'), result('unsupported_daemon'),
    { ...result('install_error'), reason: 'otro' }, { ...result('installed'), reason: 'build_error' },
  ]) {
    const fake = fixture();
    const notice = fake.open();
    await notice.check();
    fake.pending.resolve(response);
    await notice.install();
    assert.deepEqual(get(notice), { state: 'failed' });
    assert.equal(fake.storage.getItem('omabot.update.omabot'), null);
  }
});

for (const reason of ['profile_error', 'build_error', 'unsupported_daemon']) {
  test(`install_error con ${reason} se recupera una sola vez por perfil y UUID`, async () => {
    const fake = fixture();
    const profile = 'omabot';
    const key = 'omabot.update.' + profile;
    const other = 'omabot.update.omabot-otro';
    const otherId = id.replace(/1$/, '2');
    const status = 'install_error';
    fake.storage.setItem(other, otherId);
    const notice = fake.open(profile);
    await notice.check();
    fake.pending.resolve({ ...result(status), reason });
    await notice.install();
    assert.deepEqual(get(notice), { state: 'failed', reason });
    assert.equal(fake.storage.getItem(key), id);

    const reopened = fake.open(profile);
    fake.saved = { ...result(status), reason };
    await reopened.check();
    assert.deepEqual(get(reopened), { state: 'failed', reason });
    assert.equal(fake.storage.getItem(key), null);
    assert.equal(fake.storage.getItem(other), otherId);

    fake.check.can_install = false;
    await reopened.check();
    assert.deepEqual(get(reopened), { state: 'checked', offer: fake.check });
    await reopened.install();
    assert.deepEqual(fake.calls, [
      { action: 'check' }, { action: 'install', origin: offer.origin, sha: offer.candidate.sha },
      { action: 'result', id }, { action: 'check' },
    ]);
  });
}

test('Sin el puente de instalación se conserva el aviso de solo lectura', async t => {
  mockWindow(t);
  const commands: string[] = [];
  mockIPC(command => {
    commands.push(command);
    if (command === 'check_update') return { ...offer, can_install: false };
    throw new Error('Comando desconocido');
  });
  const notice = await desktopUpdateNotice(fixture().storage);
  await notice.check();
  assert.deepEqual(get(notice), { state: 'checked', offer: { ...offer, can_install: false } });
  await notice.install();
  assert.deepEqual(commands, ['update_profile', 'check_update']);
});

test('Una consulta fallida tras install_error conserva el fallo y su reintento', async () => {
  const fake = fixture();
  const notice = fake.open();
  await notice.check();
  fake.pending.resolve({ ...result('install_error'), reason: 'build_error' });
  await notice.install();
  const failed = { state: 'failed', reason: 'build_error' };
  assert.deepEqual(get(notice), failed);
  // null del puente (salida 1 de la CLI), error de la CLI y salida ajena.
  const current = { ...offer, status: 'up_to_date', can_install: false, installed: offer.candidate };
  for (const response of [null, { schema: 1, type: 'result', status: 'source_error', can_install: false }, 'ayuda',
    // Respuestas contradictorias, fuera del contrato de #799.
    { ...offer, status: 'up_to_date' }, { ...offer, status: 'up_to_date', can_install: false },
    { ...current, can_install: true }, { ...current, operation_id: id },
    { ...offer, status: 'unknown_revision', can_install: false },
    { ...current, status: 'unknown_revision', installed: { version: '1', sha: null }, candidate: { version: '1', sha: null } },
  ]) {
    fake.check = response as typeof fake.check;
    await notice.check();
    assert.deepEqual(get(notice), failed);
  }
  fake.check = structuredClone(offer);
  await notice.check();
  assert.deepEqual(get(notice), { state: 'checked', offer });
  assert.equal(fake.calls.filter(c => c.action === 'install').length, 1);
  for (const response of [current, { ...current, status: 'unknown_revision', installed: { version: '1', sha: null } }]) {
    fake.check = structuredClone(offer);
    await notice.check();
    assert.equal(get(notice)?.state, 'checked');
    fake.check = response as unknown as typeof fake.check;
    await notice.check();
    assert.equal(get(notice), undefined);
  }
});

test('Un fallo antes del UUID requiere nueva comprobación y consentimiento', async () => {
  const fake = fixture();
  const notice = fake.open();
  await notice.check();
  fake.pending.resolve({ schema: 1, type: 'result', status: 'state_error', can_install: false });
  await notice.install();
  assert.deepEqual(get(notice), { state: 'failed' });
  await notice.install();
  await notice.check();
  assert.equal(get(notice)?.state, 'checked');
  assert.deepEqual(fake.calls.map(c => c.action), ['check', 'install', 'check']);
});

test('La CLI recibe solo el destino confirmado y una cancelación durante la espera', async () => {
  const fake = fixture();
  const notice = fake.open();
  fake.check.can_install = false;
  await notice.check();
  await notice.install();
  assert.deepEqual(fake.calls, [{ action: 'check' }]);
  fake.check.can_install = true;
  await notice.check();
  fake.check.origin.branch = 'otra';
  fake.check.candidate.sha = 'c'.repeat(40);
  const done = notice.install();
  await notice.install();
  await notice.cancel!();
  fake.emit(progress('waiting'));
  await Promise.all([notice.cancel!(), notice.cancel!()]);
  assert.deepEqual(get(notice), { state: 'progress', step: 'waiting', cancellation: 'pending' });
  assert.deepEqual(fake.calls.slice(2), [
    { action: 'install', origin: offer.origin, sha: offer.candidate.sha },
    { action: 'cancel', id },
  ]);
  fake.pending.resolve(result('cancelled'));
  await done;
  assert.deepEqual(get(notice), { state: 'cancelled' });
});

test('El reinicio conserva el UUID y solo se recupera el resultado del perfil propio', async () => {
  const fake = fixture();
  const notice = fake.open();
  await notice.check();
  const done = notice.install();
  for (const stage of ['waiting', 'installing', 'restarting', 'waiting']) fake.emit(progress(stage));
  await notice.cancel!();
  await notice.check();
  assert.deepEqual(get(notice), { state: 'progress', step: 'restarting' });
  const other = fake.open('otro');
  await other.check();
  assert.equal(get(other)?.state, 'checked');
  const reopened = fake.open();
  fake.saved = { schema: 1, type: 'result', status: 'busy', can_install: false };
  await reopened.check();
  assert.deepEqual(get(reopened), { state: 'busy' });
  fake.saved = result('installed');
  fake.pending.resolve(fake.saved);
  await done;
  fake.emit(progress('waiting'));
  assert.deepEqual(get(notice), { state: 'updated', reopen: true });
  await reopened.check();
  assert.deepEqual(get(reopened), { state: 'updated', reopen: false });
  assert.deepEqual(fake.calls.slice(2), [{ action: 'check' }, { action: 'result', id }, { action: 'result', id }]);
  await fake.open().check();
  assert.deepEqual(fake.calls.at(-1), { action: 'check' });
});

test('Perder el flujo no repite la instalación ni acepta un resultado ajeno', async () => {
  const fake = fixture();
  const notice = fake.open();
  await notice.check();
  const done = notice.install();
  fake.emit(progress('waiting'));
  fake.pending.reject(new Error('Desconexión'));
  await done;
  fake.saved = { ...result('installed'), operation_id: id.replace(/1$/, '2') };
  await notice.check();
  assert.deepEqual(get(notice), { state: 'failed' });
  assert.deepEqual(fake.calls.at(-1), { action: 'result', id });
  fake.saved = { schema: 1, type: 'result', status: 'no_result', can_install: false };
  await notice.check();
  assert.deepEqual(fake.calls.at(-1), { action: 'result', id });
  assert.deepEqual(get(notice), { state: 'failed' });
  await notice.check();
  assert.equal(get(notice)?.state, 'checked');
  assert.equal(fake.calls.filter(c => c.action === 'install').length, 1);
});

test('Un fallo de lectura al reabrir conserva el UUID del perfil hasta recuperar el resultado', async () => {
  for (const response of [
    { schema: 1, type: 'result', status: 'state_error', can_install: false },
    { schema: 1, type: 'result', status: 'state_error', can_install: false, operation_id: null },
    null,
    result('desconocido'),
    { ...result('installed'), can_install: true },
  ]) {
    const fake = fixture();
    const notice = fake.open();
    await notice.check();
    const done = notice.install();
    fake.emit(progress('restarting'));
    fake.pending.reject(new Error('Desconexión'));
    await done;
    await fake.open('otro').check();
    const reopened = fake.open();
    fake.saved = response;
    await reopened.check();
    assert.deepEqual(get(reopened), { state: 'failed' });
    fake.saved = result('installed');
    await reopened.check();
    assert.deepEqual(get(reopened), { state: 'updated', reopen: false });
    assert.deepEqual(fake.calls.slice(2), [
      { action: 'check' }, { action: 'result', id }, { action: 'result', id },
    ]);
    assert.equal(fake.calls.filter(c => c.action === 'install').length, 1);
  }
});
