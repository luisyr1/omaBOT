// Desde una página de Vite en blanco, a 480 y 1280 px:
// await (await import('/e2e/update-notice.ts')).checkUpdateNotice(document.body)
import { mount, tick, unmount } from 'svelte';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { tauriUpdateNotice } from '../src/lib/updateTauri';
import type { RunUpdate } from '../src/lib/updateCli';
import '../src/app.css';
import UpdateNotice from '../src/lib/UpdateNotice.svelte';
import { createUpdateNotice, readOnlyNotice, type UpdateAdapter, type UpdateOffer, type UpdateProgress, type UpdateResult, type UpdateSnapshot } from '../src/lib/update';

export async function checkUpdateNotice(target: HTMLElement) {
  const available = {
    schema: 1, type: 'result', status: 'available', can_install: false,
    message: 'Hay una actualización',
    origin: { channel: 'development', url: 'https://example.invalid/omabot.git', branch: 'main' },
    installed: { version: '0.4.0', sha: 'a'.repeat(40) },
    candidate: { version: '0.4.0', sha: 'b'.repeat(40) },
  } as const;
  const current = { ...available, status: 'up_to_date', installed: available.candidate, message: 'Al día' } as const;
  const unknown = {
    ...available, status: 'unknown_revision', installed: { version: '0.4.0', sha: null }, message: 'Revisión desconocida',
  } as const;
  const offer: UpdateOffer = {
    status: 'available', can_install: true,
    origin: available.origin, installed: available.installed, candidate: available.candidate,
  };
  let response: UpdateSnapshot = { state: 'checked', result: current };
  const requests: UpdateOffer[] = [];
  let cancellations = 0;
  let progress: (step: UpdateProgress) => void;
  let finish: (result: UpdateResult) => void;
  const adapter: UpdateAdapter = {
    async cancel() { cancellations++; return true; },
    async check() { return structuredClone(response); },
    install(selected, report) {
      requests.push(selected);
      progress = report;
      return new Promise((resolve) => { finish = resolve; });
    },
  };
  let calls = 0;
  let resolveQuery!: (value: unknown) => void;
  let query = new Promise<unknown>(resolve => { resolveQuery = resolve; });
  let notice = readOnlyNotice(() => { calls++; return query; });
  const open = () => mount(UpdateNotice, { target, props: { notice } });
  let view = open();
  const states: string[] = [];

  async function verify(label: string, text: string, button?: string) {
    await tick();
    await tick();
    const notice = target.querySelector('aside');
    const action = notice?.querySelector('button');
    if (text ? !notice?.innerText.includes(text) : notice) throw new Error(label);
    if (action?.innerText !== button || action?.disabled) throw new Error(label + ' (acción)');
    for (const element of [notice, action]) {
      if (!element) continue;
      const box = element.getBoundingClientRect();
      if (!box.height || box.left < 0 || box.right > innerWidth || element.scrollWidth > element.clientWidth) {
        throw new Error(label + ' (desbordamiento)');
      }
    }
    states.push(label);
    return action;
  }

  // Actualizar solo abre la confirmación del destino mostrado; dos pulsaciones
  // en cada paso no duplican la solicitud.
  async function accept(update: HTMLButtonElement | null | undefined, label: string, sent: () => number) {
    const before = sent();
    update!.click();
    update!.click();
    const confirm = await verify(label + ' (confirmación)', '¿Instalar esta revisión', 'Confirmar e instalar');
    if (sent() !== before) throw new Error(label + ': se instaló sin confirmar');
    confirm!.click();
    confirm!.click();
    if (sent() !== before + 1) throw new Error(label + ': se debe solicitar una sola vez');
  }

  try {
    await verify('consulta pendiente', '');
    await notice.check();
    if (calls !== 1) throw new Error('Consulta duplicada');
    resolveQuery(available);
    await verify('consulta v1 sin botón', 'Hay una actualización');
    query = Promise.resolve({ ...available, can_install: true });
    await notice.check();
    await verify('oferta instalable en modo de solo lectura', 'Hay una actualización');
    for (const result of [current, unknown, null, 'ayuda', { ...available, schema: 2 },
      { ...available, type: 'progress' }, { ...available, origin: null },
      { ...available, installed: available.candidate }]) {
      query = Promise.resolve(result);
      await notice.check();
      await verify('sin oferta válida', '');
    }
    query = Promise.reject(new Error('CLI ausente'));
    await notice.check();
    await verify('error de consulta', '');
    await unmount(view);
    notice = createUpdateNotice(adapter);
    view = open();
    await verify('al día', '');
    response = { state: 'checked', result: unknown };
    await notice.check();
    await verify('revisión desconocida', '');
    response = { state: 'checked', result: available };
    await notice.check();
    await verify('solo información', 'Hay una actualización');
    if (target.innerText.includes('instalador completo')) throw new Error('Explica un bloqueo que no consta');
    for (const [blocked, why] of [['no_service', 'no tiene instalado el servicio'], ['incomplete_service', 'se añadió a mano']] as const) {
      response = { state: 'checked', result: { ...available, blocked } };
      await notice.check();
      await verify('instalación sin actualización: ' + blocked, why);
      if (!target.innerText.includes('instalador completo')) throw new Error('No dice cómo seguir');
    }
    void notice.install();
    if (requests.length) throw new Error('Se instaló sin permiso');
    response = { state: 'checked', result: offer };
    await notice.check();
    const update = await verify('SHA diferente', 'Hay una actualización', 'Actualizar');
    for (const value of [...Object.values(offer.origin), offer.installed.sha, offer.candidate.sha]) {
      if (!target.innerText.includes(value)) throw new Error('Falta el origen o un SHA');
    }
    update!.click();
    await verify('confirmación', '¿Instalar esta revisión', 'Confirmar e instalar');
    const later = target.querySelectorAll('button')[1];
    if (later?.innerText !== 'Ahora no') throw new Error('Falta «Ahora no»');
    later.click();
    await verify('confirmación descartada', 'Hay una actualización', 'Actualizar');
    if (requests.length || target.innerText.includes('¿Instalar')) throw new Error('Se instaló sin confirmar');
    await accept(target.querySelector('button'), 'doble pulsación', () => requests.length);
    await verify('doble pulsación', 'Preparando');
    if (requests.length !== 1 || requests[0].candidate.sha !== offer.candidate.sha ||
      JSON.stringify(requests[0].origin) !== JSON.stringify(offer.origin)) {
      throw new Error('Se debe solicitar una sola vez el destino mostrado');
    }
    progress!('waiting');
    const cancel = await verify('espera', 'Esperando a que terminen los encargos', 'Cancelar espera');
    cancel!.click();
    cancel!.click();
    await verify('cancelación pendiente', 'Cancelación solicitada');
    if (cancellations !== 1) throw new Error('Cancelación duplicada');
    progress!('installing');
    await verify('fin de la espera', 'Instalando');
    progress!('restarting');
    await verify('reinicio', 'La desconexión es temporal');
    await unmount(view);
    view = open();
    await verify('remontaje en curso', 'La desconexión es temporal');
    void notice.install();
    if (requests.length !== 1) throw new Error('Solicitud duplicada al volver a montar');
    response = { state: 'updated', reopen: true };
    finish!(response);
    await verify('resultado en la nueva vista', 'Vuelve a abrir la aplicación');
    progress!('waiting');
    await verify('progreso tardío', 'Vuelve a abrir la aplicación');
    await unmount(view);
    notice = createUpdateNotice(adapter);
    view = open();
    await verify('resultado recuperado', 'Vuelve a abrir la aplicación');
    await unmount(view);
    response = { state: 'checked', result: offer };
    view = open();
    await accept(await verify('nueva oferta', 'Hay una actualización', 'Actualizar'), 'nueva oferta',
      () => requests.length);
    response = { state: 'failed' };
    finish!(response);
    await verify('fallo', 'No se pudo completar', 'Volver a comprobar');
    await unmount(view);
    notice = createUpdateNotice(adapter);
    view = open();
    const retry = await verify('fallo recuperado', 'No se pudo completar', 'Volver a comprobar');
    const changed = {
      ...offer, origin: { ...offer.origin, branch: 'next' },
      candidate: { ...offer.candidate, sha: 'c'.repeat(40) },
    };
    response = { state: 'checked', result: changed };
    const count = requests.length;
    retry!.click();
    const confirm = await verify('reintento', changed.candidate.sha, 'Actualizar');
    if (!target.innerText.includes(changed.origin.branch)) throw new Error('Falta el nuevo origen');
    if (requests.length !== count) throw new Error('Se instaló sin volver a confirmar');
    await accept(confirm, 'reintento', () => requests.length);
    if (requests.length !== count + 1 || requests[count].candidate.sha !== changed.candidate.sha ||
      requests[count].origin.branch !== changed.origin.branch) throw new Error('Consentimiento incorrecto');
    finish!({ state: 'updated', reopen: false });
    await verify('versión en uso', 'omaBOT se ha actualizado');
    if (target.innerText.includes('Vuelve a abrir')) throw new Error('Reapertura innecesaria');

    for (const replacement of [
      { ...offer, origin: { ...offer.origin, branch: 'next' } },
      { ...offer, candidate: { ...offer.candidate, sha: 'c'.repeat(40) } },
    ]) {
      await unmount(view);
      const pending = Promise.withResolvers<UpdateSnapshot>();
      const sent: UpdateOffer[] = [];
      let first = true;
      notice = createUpdateNotice({
        check() {
          if (!first) return pending.promise;
          first = false;
          return Promise.resolve<UpdateSnapshot>({ state: 'checked', result: offer });
        },
        async install(selected) {
          sent.push(selected);
          return { state: 'updated', reopen: false };
        },
      });
      view = open();
      await verify('oferta inicial', offer.candidate.sha, 'Actualizar');
      await unmount(view);
      view = open();
      await verify('sin oferta durante el remontaje', '');
      pending.resolve({ state: 'checked', result: replacement });
      const fresh = await verify('oferta sustituida', replacement.candidate.sha, 'Actualizar');
      if (!target.innerText.includes(replacement.origin.branch) || sent.at(0)) {
        throw new Error('Destino incorrecto o confirmado al remontar');
      }
      await accept(fresh, 'oferta sustituida', () => sent.length);
      if (sent.length !== 1 || sent[0].origin.branch !== replacement.origin.branch ||
        sent[0].candidate.sha !== replacement.candidate.sha) throw new Error('Falta la nueva confirmación');
    }

    // Contrato de #799 (#971): perfil, compilación y daemon antiguo llegan como
    // install_error con reason. El primer mensaje puede ser el resultado.
    const settle = () => new Promise(resolve => setTimeout(resolve, 0));
    for (const [reason, text] of [
      ['profile_error', 'Solo se puede actualizar la instalación predeterminada'],
      ['build_error', 'No se pudo preparar la actualización'],
      ['unsupported_daemon', 'actualiza manualmente una vez'],
    ]) {
      const id = '00000000-0000-0000-0000-000000000001';
      const otherId = '00000000-0000-0000-0000-000000000002';
      const key = 'omabot.update.omabot';
      const other = 'omabot.update.omabot-otro';
      const values = new Map([[other, otherId]]);
      const storage = {
        getItem: (k: string) => values.get(k) ?? null,
        setItem: (k: string, value: string) => values.set(k, value),
        removeItem: (k: string) => values.delete(k),
      };
      const sent: Parameters<RunUpdate>[0][] = [];
      mockIPC((command, args) => {
        if (command === 'update_profile') return 'omabot';
        if (command !== 'run_update') throw new Error(command);
        const operation = args?.operation as Parameters<RunUpdate>[0];
        sent.push(operation);
        if (operation.action === 'check') return { ...available, can_install: sent.length === 1 };
        return { schema: 1, type: 'result', status: 'install_error', reason, operation_id: id, can_install: false };
      });
      try {
        await unmount(view);
        notice = await tauriUpdateNotice(storage);
        view = open();
        await settle();
        await accept(await verify(reason, 'Hay una actualización', 'Actualizar'), reason,
          () => sent.filter(request => request.action === 'install').length);
        await settle();
        await verify(reason, text, 'Volver a comprobar');
        if (values.get(key) !== id) throw new Error(reason + ' sin UUID en el perfil');

        await unmount(view);
        notice = await tauriUpdateNotice(storage);
        view = open();
        await settle();
        const retry = await verify(reason + ' recuperado', text, 'Volver a comprobar');
        if (sent[2]?.action !== 'result' || sent[2].id !== id || values.has(key) || values.get(other) !== otherId) {
          throw new Error(reason + ' recuperado con UUID o perfil incorrecto');
        }
        retry!.click();
        await settle();
        await verify(reason + ' sin permiso', 'Hay una actualización');
        if (sent.map(request => request.action).join() !== 'check,install,result,check') {
          throw new Error(reason + ' con envío inesperado');
        }
      } finally {
        clearMocks();
      }
    }

    // Un perfil explícito nunca recibe el botón, aunque la CLI conceda el permiso.
    const explicit: string[] = [];
    mockIPC((command, args) => {
      if (command === 'update_profile') return 'omabot-demo';
      explicit.push((args?.operation as Parameters<RunUpdate>[0]).action);
      return { ...available, can_install: true };
    });
    try {
      await unmount(view);
      notice = await tauriUpdateNotice({ getItem: () => null, setItem() {}, removeItem() {} });
      view = open();
      await settle();
      await verify('perfil explícito', 'Hay una actualización');
      if (explicit.join() !== 'check') throw new Error('Perfil explícito con envío inesperado');
    } finally {
      clearMocks();
    }
  } finally {
    await unmount(view);
  }
  return { width: innerWidth, states };
}
