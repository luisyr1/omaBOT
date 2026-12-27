import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  aliasError, createdBy, groupAccounts, otherSite, passwordManager, problemOf, PROBLEMS, readSite, sameEntry, siteForms, suggestAlias, surelyNotSaved, type ManagerChoice,
} from '../src/lib/password-manager.ts';
import { setTransport } from '../src/lib/transport.ts';

const item = (over: Partial<ManagerChoice> = {}): ManagerChoice => ({
  choice: 'c', account_id: 'a'.repeat(26), user_id: null, vault_id: 'b'.repeat(26), item_id: 'c'.repeat(26), title: 'Portal', ...over,
});

test('de una dirección pegada solo queda el sitio', () => {
  for (const text of ['portal.example', ' https://portal.example/entrar?token=abc#x ', 'HTTPS://Portal.Example:443/', 'http://portal.example', 'portal.example.', 'portal.example/ruta']) {
    assert.deepEqual(readSite(text), { ascii: 'portal.example' }, text);
  }
});

test('un dominio con tildes o eñes da las dos formas, se escriba como se escriba', () => {
  const both = { ascii: 'xn--caera-pta.example', unicode: 'cañera.example' };
  assert.deepEqual(readSite('https://Cañera.example/x'), both);
  assert.deepEqual(readSite('cañera.example'), both, 'con la tilde de la eñe suelta');
  assert.deepEqual(readSite('xn--caera-pta.example'), both);
  for (const name of ['peluquería-ñandú.example', 'münchen.example', '日本語.example', 'пример.example', 'a.камión.example']) {
    const ascii = new URL(`https://${name}`).hostname;
    assert.equal(siteForms(ascii).unicode, name.normalize('NFC'));
  }
  assert.deepEqual(siteForms('xn--a.example'), { ascii: 'xn--a.example' }, 'lo que no se puede leer se enseña como está');
});

test('lo que no es una web se explica sin adivinar', () => {
  const errors: [string, string][] = [['', 'empty'], ['ana@portal.example', 'mail'], ['https://portal.example@otro.example/', 'mail'], ['mailto:ana@portal.example', 'mail'],
    ['ftp://portal.example', 'scheme'], ['op://a/b/c', 'scheme'], ['javascript:alert(1)', 'scheme'], ['https://portal.example:8443', 'port'], ['192.168.1.2', 'address'],
    ['http://[::1]/', 'address'], ['localhost', 'address'], ['portal', 'invalid'], ['dos palabras.example', 'invalid'], ['*.portal.example', 'invalid'], ['por​tal.example', 'hidden'], ['portal.example‮', 'hidden']];
  for (const [text, error] of errors) assert.deepEqual(readSite(text), { error }, text);
});

test('con y sin «www.» son webs distintas', () => {
  assert.equal(otherSite('www.portal.example'), 'portal.example');
  assert.equal(otherSite('portal.example'), 'www.portal.example');
  assert.equal(otherSite('www.example'), 'www.www.example');
});

test('las cuentas se separan y solo los títulos repetidos llevan con qué distinguirlos', () => {
  assert.equal(groupAccounts([item({ account_name: 'Trabajo' })])[0].name, 'Trabajo (…aaaa)');
  for (const account_name of ['Trabajo', 'portal.example', 'a@b', 'https://portal.example']) {
    const groups = groupAccounts([item({ account_name }), item({ account_name, account_id: 'b'.repeat(22) + 'aaaa' })]);
    assert.deepEqual(groups.map(g => g.name), ['Cuenta 1 (…aaaa)', 'Cuenta 2 (…aaaa)']);
    assert.notEqual(groups[0].key, groups[1].key);
  }
  assert.equal(groupAccounts([item({ account_name: 'portal.example' })])[0].name, 'Cuenta 1 (…aaaa)');
  const user = 'u'.repeat(22);
  const groups = groupAccounts([item(), item({ item_id: 'x'.repeat(22) + 'zz99', title: 'Portal ' }), item({ title: 'Otra' }), item({ user_id: `${user}AB12` }), item({ user_id: `${user}CD34` })]);
  assert.deepEqual(groups.map((group) => [group.name, group.entries.map((entry) => entry.detail)]), [
    ['Cuenta 1 (…aaaa)', ['Caja fuerte …bbbb, entrada …cccc', 'Caja fuerte …bbbb, entrada …zz99', undefined]],
    ['Cuenta 2 (…AB12)', [undefined]], ['Cuenta 3 (…CD34)', [undefined]],
  ]);
  assert.ok(sameEntry(item(), item({ choice: 'otro' })) && !sameEntry(item(), item({ user_id: user })));
});

test('una etiqueta real no se confunde con un número generado con el mismo sufijo', () => {
  const first = item({ account_name: 'Cuenta 2', choice: 'primera' });
  const second = item({ account_id: 'b'.repeat(22) + 'aaaa', choice: 'segunda' });
  const [a, b] = groupAccounts([first, second]);
  assert.notEqual(a.name, b.name);
  assert.match(a.name, /Cuenta 2/);
  assert.notEqual(a.key, b.key);
  assert.equal(a.entries[0].choice, first.choice);
  assert.equal(b.entries[0].choice, second.choice);
});

test('una entrada ambigua pide revisar el listado sin aconsejar borrar una cuenta', () => {
  const { title, text } = PROBLEMS[problemOf('ambiguous')];
  assert.doesNotMatch(title + text, /cuenta repetida|quita|elimina|borra/i);
  assert.match(text, /revisa el listado/i);
});

test('un mismo rechazo inesperado solo deja incertidumbre al vincular', async () => {
  const error = new Error('detalle ficticio');
  setTransport({ listen: async () => () => {}, invoke: async () => { throw error; } });
  try {
    assert.equal(problemOf((await passwordManager.select('portal.example')).state), 'unavailable');
    assert.equal(problemOf((await passwordManager.link('c', 'Casa')).state), 'unknown');
  } finally { setTransport(null); }
});

test('el nombre de partida no se repite y cumple las reglas del daemon', () => {
  const links = ['portal.example', 'portal.example 2'].map((alias, i) => ({ id: `${i}`, site: 'portal.example', alias, created_at_ms: 1 }));
  assert.equal(suggestAlias({ ascii: 'www.portal.example' }, links), 'portal.example 3');
  assert.equal(suggestAlias({ ascii: 'xn--caera-pta.example', unicode: 'cañera.example' }, []), 'cañera.example');
  for (const good of ['Casa', 'Cañería de Ana', 'x'.repeat(160)]) assert.equal(aliasError(good), null);
  for (const bad of ['  ', 'ñ'.repeat(81), 'Ca‮sa', 'a\tb', 'OP://a/b']) assert.ok(aliasError(bad), JSON.stringify(bad));
});

test('solo deshace un vínculo confirmado como nuevo por el daemon', () => {
  const link = { id: 'N', site: 'portal.example', alias: 'Casa', created_at_ms: 150 };
  const reply = { state: 'linked', link } as const;
  assert.equal(createdBy(reply, []), false);
  assert.equal(createdBy({ ...reply, created: false }, []), false);
  assert.equal(createdBy({ ...reply, created: true }, []), true);
  assert.equal(createdBy({ ...reply, created: true }, [link]), false);
  assert.ok(surelyNotSaved('cancelled') && surelyNotSaved('locked'));
  for (const state of ['revalidation_failed', 'timeout', 'save_failed'] as const) assert.equal(surelyNotSaved(state), true, state);
  for (const state of ['unknown', 'unavailable', 'write_unknown', 'offline', 'unsupported', 'linked'] as const) assert.equal(surelyNotSaved(state), false, state);
});

test('cada estado tiene su explicación sin deducir causas por la demora', () => {
  assert.equal(problemOf('unavailable'), 'unavailable');
  assert.equal(problemOf('revalidation_failed'), 'unavailable');
  assert.equal(problemOf('save_failed'), 'save_failed');
  assert.equal(problemOf('write_unknown'), 'unknown');
  assert.equal(problemOf('invalid_selection'), 'changed');
  assert.equal(problemOf('not_installed'), 'missing');
  assert.equal(problemOf('estado_futuro' as never), 'unavailable');
  assert.equal(problemOf('locked'), 'unavailable');
  for (const state of ['ambiguous', 'busy', 'timeout', 'offline', 'unsupported', 'unknown'] as const) assert.equal(problemOf(state), state);
  for (const { title, text } of Object.values(PROBLEMS)) assert.doesNotMatch(title + text, /daemon|socket|null|undefined/);
});

test('el selector distingue instalación, plazo del daemon, cancelación y error sin diagnóstico', async () => {
  const replies = ['not_installed', 'timeout', 'cancelled', 'unavailable', 'locked'];
  setTransport({
    listen: async () => () => {},
    invoke: async () => {
      const state = replies.shift();
      if (state === 'not_installed') throw state;
      return { state } as never;
    },
  });
  try {
    const select = async () => (await passwordManager.select('portal.example')).state;
    assert.equal(problemOf(await select()), 'missing');
    assert.equal(problemOf(await select()), 'timeout');
    assert.equal(await select(), 'cancelled');
    for (const state of ['unavailable', 'locked']) {
      const result = await select();
      assert.equal(result, state);
      const { title, text } = PROBLEMS[problemOf(result)];
      assert.match(text, /abierto y desbloqueado.*integración con «1Password CLI» esté activada/);
      assert.doesNotMatch(title + text, /está bloqueado|está desactivada/);
    }
  } finally { setTransport(null); }
});

test('el puente recibe solo la operación y un error suyo no arrastra texto', async () => {
  const calls: unknown[] = [];
  let fail: unknown;
  setTransport({ listen: async () => () => {}, invoke: async (cmd, args) => { calls.push([cmd, args]); if (fail) throw fail; return { state: 'unlinked' } as never; } });
  try {
    assert.deepEqual(await passwordManager.unlink('L'), { state: 'unlinked' });
    assert.deepEqual(calls, [['password_manager', { req: { type: 'manager_unlink', id: 'L' } }]]);
    fail = 'busy';
    assert.deepEqual(await passwordManager.list(), { state: 'busy' });
    fail = 'timeout';
    assert.deepEqual(await passwordManager.select('portal.example'), { state: 'offline' });
    assert.deepEqual(await passwordManager.link('c', 'Casa'), { state: 'unknown' });
    fail = new Error('título privado');
    assert.deepEqual(await passwordManager.list(), { state: 'unknown' });
  } finally { setTransport(null); }
});

test('ni la pantalla ni el puente escriben en registros, almacenamiento, URL o historial', () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
  const screen = read('../src/lib/PasswordManager.svelte') + read('../src/lib/password-manager.ts');
  assert.doesNotMatch(screen, /console\.|localStorage|sessionStorage|indexedDB|history\.|location\.|\{@html|innerHTML|store\.error|notify\(/);
  assert.doesNotMatch(read('../src-tauri/src/manager.rs'), /tracing::|println!|dbg!|\{:\?\}/);
});
