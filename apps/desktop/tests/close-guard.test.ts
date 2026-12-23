// Cerrar la ventana con un borrador pendiente (#1573): pregunta si hace falta y nunca deja la ventana atrapada.
import assert from 'node:assert/strict';
import test from 'node:test';
import { closeGuard, type CloseGuardOptions } from '../src/lib/close-guard.ts';

const later = (ms = 5) => new Promise((ok) => setTimeout(ok, ms));

/** Una ventana como la de Tauri: con alguien escuchando no se cierra sola. */
function desk(options: Partial<CloseGuardOptions> & { destroy?: () => Promise<void>; listen?: () => Promise<never> } = {}) {
  const state = { closed: false, asked: 0, saved: 0, stuck: 0, unsaved: false };
  let handler: ((event: { preventDefault: () => void }) => unknown) | undefined;
  const window = {
    onCloseRequested: async (run: typeof handler) => { if (options.listen) return options.listen(); handler = run; return () => { handler = undefined; }; },
    destroy: options.destroy ?? (async () => { state.closed = true; }),
  };
  const guard = closeGuard({
    window: () => window, linger: 10, patience: 30, pending: () => state.unsaved, save: () => { state.saved += 1; },
    ask: () => { state.asked += 1; return true; }, stuck: () => { state.stuck += 1; }, ...options,
  });
  return { state, guard, listening: () => !!handler,
    set(unsaved: boolean) { state.unsaved = unsaved; guard.update(); return later(); },
    async close() {
      if (!handler) { state.closed = true; return; }
      await handler({ preventDefault() {} });
    } };
}

test('sin nada pendiente no se escucha: el sistema cierra como siempre', async () => {
  const { state, set, close, listening } = desk();
  await set(false);
  assert.equal(listening(), false);
  await set(true);
  assert.equal(listening(), true);
  await set(false);
  await later(30);
  assert.equal(listening(), false, 'al quedar guardado se deja de escuchar');
  await close();
  assert.deepEqual([state.closed, state.asked, state.saved], [true, 0, 0]);
});

test('lo pendiente se intenta guardar; si se guarda, se cierra sin preguntar', async () => {
  const at = desk({ save: () => { at.state.unsaved = false; } });
  await at.set(true);
  await at.close();
  assert.deepEqual([at.state.closed, at.state.asked], [true, 0]);
});

test('si no cabe, pregunta y espera; «Cerrar igualmente» cierra', async () => {
  const { state, set, close, guard } = desk();
  await set(true);
  await close();
  await close();
  assert.deepEqual([state.closed, state.asked, state.saved], [false, 2, 2]);
  await guard.leave();
  assert.equal(state.closed, true);
});

test('un fallo en el propio código cierra la ventana', async () => {
  const broken = () => { throw new Error('fallo ficticio'); };
  for (const options of [{ save: broken }, { ask: broken }, { ask: () => false }]) {
    const { state, set, close } = desk(options);
    await set(true);
    await close();
    assert.equal(state.closed, true, Object.keys(options)[0]);
  }
  const deaf = desk({ listen: () => Promise.reject(new Error('sin permiso')) });
  await deaf.set(true);
  await deaf.close();
  assert.equal(deaf.state.closed, true, 'sin poder escuchar, cierra el sistema');
});

test('si no se puede cerrar desde la página, deja de escuchar y la siguiente vez cierra el sistema', async () => {
  for (const destroy of [() => Promise.reject(new Error('sin permiso')), () => new Promise<void>(() => {})]) {
    const { state, set, close, guard, listening } = desk({ destroy });
    await set(true);
    await guard.leave();
    assert.deepEqual([state.stuck, listening()], [1, false]);
    await set(true);
    assert.equal(listening(), false, 'no vuelve a frenar');
    await close();
    assert.equal(state.closed, true);
  }
});
