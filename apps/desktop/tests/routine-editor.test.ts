import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createServer } from './vite-server.ts';
import { createRoutineController, createRoutineDraft, routineControllerState } from '../src/lib/routine-controller.ts';
import { deleteRoutineRequest, describeSchedule, expectedRoutineVersion, invalidateRoutine, isCurrentRoutine, isRoutineVersionConflict, listNotice, previewNext, readSchedule, reconcilingRoutineIds, routineSpec, routineState, routineVersionField, runRoutineNowRequest, selectRoutine, triggerFor, updateRoutineRequest } from '../src/lib/routine-editor.ts';
import type { RoutineList, RoutineState } from '../src/lib/routine-editor.ts';
import type { Routine } from '../src/lib/types.ts';

const existing: Routine = {
  id: 'rutina', bot_id: 'bot', name: 'Resumen', instruction: 'Resume el trabajo',
  trigger: { kind: 'cron', expr: '30 9 * * 1-5' }, enabled: false, catch_up: false,
  updated_at_ms: 10, tools: [], precheck: { kind: 'changed' }, max_runs: 3, session: 'fresh',
};

test('las mutaciones usan la versión abierta solo si el daemon anuncia la capacidad', () => {
  assert.equal(expectedRoutineVersion(existing, ['routine_expected_version']), existing.updated_at_ms);
  assert.equal(expectedRoutineVersion(existing, []), undefined);
  assert.deepEqual(routineVersionField(expectedRoutineVersion(existing, ['routine_expected_version'])), {
    expected_updated_at_ms: 10,
  });
  assert.deepEqual(routineVersionField(expectedRoutineVersion(existing, undefined)), {});
  const expected = expectedRoutineVersion(existing, ['routine_expected_version']);
  const spec = routineSpec(existing, { bot_id: existing.bot_id, name: existing.name, instruction: existing.instruction, trigger: existing.trigger });
  assert.equal(updateRoutineRequest(existing.id, spec, expected).expected_updated_at_ms, 10);
  assert.equal(deleteRoutineRequest(existing.id, expected).expected_updated_at_ms, 10);
  assert.equal(runRoutineNowRequest(existing.id, expected).expected_updated_at_ms, 10);
  assert.ok(!('expected_updated_at_ms' in updateRoutineRequest(existing.id, spec)));
  assert.ok(!('expected_updated_at_ms' in deleteRoutineRequest(existing.id)));
  assert.ok(!('expected_updated_at_ms' in runRoutineNowRequest(existing.id)));
  assert.ok(isRoutineVersionConflict('la rutina ha cambiado desde que la leíste: vuelve a leerla'));
  assert.ok(!isRoutineVersionConflict('se perdió la conexión'));
});

test('el controlador envía la versión abierta y solo consulta la lista nueva tras un conflicto', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { createRoutineApi } = await vite.ssrLoadModule('/src/lib/api.ts');
    const conflict = new Error('la rutina ha cambiado desde que la leíste');
    const draft = routineSpec(existing, {
      bot_id: existing.bot_id, name: 'Borrador de la persona', instruction: 'Texto del borrador',
      trigger: existing.trigger,
    });
    const latest = { ...existing, updated_at_ms: 11, instruction: 'Otra persona editó la rutina' };
    for (const capabilities of [['routine_expected_version'], []] as const) {
      for (const action of ['save', 'delete', 'run'] as const) {
        const messages: unknown[] = [];
        const state = routineControllerState();
        let rows = [existing];
        let attempted = false;
        let release!: () => void;
        const reading = new Promise<void>((resolve) => { release = resolve; });
        const api = createRoutineApi(async (message: { type: string }) => {
          messages.push(message);
          if (message.type === 'list_routines') {
            if (attempted) await reading;
            return { routines: rows };
          }
          attempted = true;
          if (capabilities.length && !('expected_updated_at_ms' in message
            && message.expected_updated_at_ms === rows[0].updated_at_ms)) throw conflict;
          return { routine: latest, run: { status: 'ok' } };
        });
        const controller = createRoutineController(state, api, () => ({ connected: true, capabilities }));
        await controller.refresh();
        const opened = state.rows![0];
        if (action === 'save') {
          assert.ok(controller.edit(opened));
          Object.assign(state.editor!.draft, { name: draft.name, instruction: draft.instruction });
        } else assert.ok(controller.ask(opened, action));
        messages.length = 0;
        rows = [latest];
        const perform = () => action === 'save' ? controller.save(false) : controller.perform();
        if (capabilities.length) await assert.rejects(perform, conflict);
        else await perform();
        const expected = capabilities.length ? { expected_updated_at_ms: 10 } : {};
        const message = action === 'save'
          ? { type: 'update_routine', id: opened.id, routine: draft, ...expected }
          : action === 'delete'
            ? { type: 'delete_routine', id: opened.id, ...expected }
            : { type: 'run_routine_now', id: opened.id, ...expected };
        const read = { type: 'list_routines', bot_id: undefined };
        assert.deepEqual(messages, capabilities.length ? [message, read] : [message]);
        if (!capabilities.length) continue;
        const selection = (state.editor ?? state.confirmation)!;
        assert.equal(routineState(selection, state), 'loading');
        release();
        await new Promise<void>((resolve) => setImmediate(resolve));
        assert.equal(controller.conflictRoutine(), latest);
        assert.equal(selection.routine, opened);
        assert.equal(routineState(selection, state), 'changed');
        if (action === 'save') {
          assert.equal(state.editor!.draft.name, draft.name);
          assert.equal(state.editor!.draft.instruction, draft.instruction);
          await assert.rejects(perform, /La rutina cambió/);
        } else assert.equal(await perform(), undefined);
        assert.deepEqual(messages, [message, read]);
        if (action === 'save') {
          const newest = { ...latest, updated_at_ms: 12 };
          rows = [newest];
          const refreshing = controller.onEvent({ type: 'routine_changed', routine: newest });
          assert.equal(controller.conflictRoutine(), latest);
          assert.equal(routineState(selection, state), 'loading');
          await assert.rejects(() => controller.save(true), /La rutina cambió/);
          await refreshing;
          assert.deepEqual(messages, [message, read, read]);
          await controller.save(true);
          assert.deepEqual(messages, [message, read, read, {
            ...message, expected_updated_at_ms: 12,
          }]);
        }
      }
    }
  } finally {
    await vite.close();
  }
});

test('el editor traduce las opciones sencillas a cron sin cambiar su cadencia', () => {
  const schedule = readSchedule(existing);
  assert.equal(schedule.mode, 'workdays');
  assert.equal(schedule.time, '09:30');
  assert.equal(describeSchedule(existing), 'De lunes a viernes a las 09:30');
  assert.deepEqual(triggerFor(schedule), existing.trigger);
  assert.deepEqual(triggerFor({ ...schedule, mode: 'weekly', weekday: 0 }), { kind: 'cron', expr: '30 9 * * 0' });
  assert.deepEqual(triggerFor({ ...schedule, mode: 'hours', hours: 3 }), { kind: 'cron', expr: '0 */3 * * *' });
  const friday = new Date(2026, 11, 11, 10).getTime();
  assert.equal(previewNext(schedule, friday), new Date(2026, 11, 14, 9, 30).getTime());
});

test('editar conserva el disparador no horario y los límites, incluidas cero herramientas', () => {
  const trigger = { kind: 'event', on: { kind: 'pr_merged' } } as const;
  assert.deepEqual(triggerFor(readSchedule({ ...existing, trigger }), trigger), trigger);
  const edited = routineSpec(existing, { bot_id: 'bot', name: 'Otro nombre', instruction: existing.instruction, trigger });
  assert.equal(edited.enabled, false);
  assert.equal(edited.catch_up, false);
  assert.deepEqual(edited.tools, []);
  assert.deepEqual(edited.precheck, existing.precheck);
  assert.equal(edited.max_runs, 3);
  assert.equal(edited.session, 'fresh');
  assert.ok(!('updated_at_ms' in edited));
});

test('el cron avanzado conserva la zona y no inventa una próxima ejecución', () => {
  const trigger = { kind: 'cron', expr: '0 17 10 * *', tz: 'Europe/Madrid' } as const;
  const schedule = readSchedule({ ...existing, trigger });
  assert.equal(schedule.mode, 'advanced');
  assert.deepEqual(triggerFor(schedule), trigger);
  assert.equal(previewNext(schedule, 0), undefined);
});

test('un cambio invalida el guardado inmediatamente aunque la lista siga sin recargarse', () => {
  const rows = [existing];
  const draft = { routine: existing };
  assert.ok(isCurrentRoutine(draft, rows));
  const changed = { ...existing, max_runs: 2, updated_at_ms: 11 };
  const stale = invalidateRoutine(draft, { type: 'routine_changed', routine: changed });
  assert.equal(isCurrentRoutine(stale, rows), false);
  assert.equal(isCurrentRoutine(stale, [changed]), false);
  assert.ok(isCurrentRoutine({ routine: changed }, [changed]));
});

test('un aviso de estado refresca la lista sin bloquear el borrador, incluso si falla la lectura', async () => {
  const statusOnly = { ...existing, last_run_ms: 20, next_run_ms: 30 };
  const state = routineControllerState();
  state.rows = [existing];
  let fail = true;
  const api = {
    listRoutines: async () => { if (fail) throw new Error('sin conexión'); return [statusOnly]; },
    saveRoutine: async () => existing, deleteRoutine: async () => {}, runRoutineNow: async () => { throw new Error(); },
  };
  const controller = createRoutineController(state, api, () => ({ connected: true }));
  controller.edit(existing);
  const reading = controller.onEvent({ type: 'routine_changed', routine: statusOnly });
  assert.equal(routineState(state.editor!, state), 'current');
  await reading;
  assert.match(state.error, /sin conexión/);
  assert.equal(routineState(state.editor!, state), 'current');
  fail = false;
  await controller.refresh();
  assert.deepEqual(state.rows, [statusOnly]);
  state.pendingIds = [existing.id];
  fail = true;
  await controller.onEvent({ type: 'routine_changed', routine: statusOnly });
  assert.equal(routineState(state.editor!, state), 'failed');
});

test('cancelar y reabrir mientras sigue pendiente la consulta no habilita la fila vieja', () => {
  const staleRows = [existing];
  const event = { type: 'routine_changed', routine: { ...existing, instruction: 'Nueva', updated_at_ms: 11 } } as const;
  const pendingIds = reconcilingRoutineIds([], event, staleRows);
  const reopened = { routine: staleRows[0] };
  assert.equal(selectRoutine(reopened, pendingIds), undefined);
  assert.equal(selectRoutine({ routine: staleRows[0], action: 'run' }, pendingIds), undefined);
  assert.equal(selectRoutine({ routine: staleRows[0], action: 'delete' }, pendingIds), undefined);
  assert.equal(isCurrentRoutine(reopened, staleRows, pendingIds), false);
  assert.deepEqual(reconcilingRoutineIds(pendingIds, event, staleRows), pendingIds);
  const reconciledRows = [{ ...existing, instruction: 'Nueva', updated_at_ms: 11 }];
  assert.equal(isCurrentRoutine({ routine: reconciledRows[0] }, reconciledRows), true);
});

test('el error de recarga y reintento quedan visibles con el editor o la confirmación abiertos', () => {
  const view = readFileSync(new URL('../src/lib/RoutinesView.svelte', import.meta.url), 'utf8');
  const notice = view.indexOf('{#if reload}');
  const editorBranch = view.indexOf('{#if editor}');
  assert.ok(notice >= 0 && notice < editorBranch);
  // El bloque se cierra antes de elegir entre editor, confirmación y lista.
  const block = view.slice(notice, editorBranch);
  assert.equal(block.match(/\{#if/g)?.length, block.match(/\{\/if\}/g)?.length);
  assert.match(block, /reload\.action/);
  assert.match(block, /onclick=\{controller\.refresh\}/);
  assert.equal((view.match(/\{#if reload\}/g) ?? []).length, 1);
});

const error = 'No se pudieron leer las rutinas.';
const changed = { ...existing, instruction: 'Otra', updated_at_ms: 11 };
const pendingIds = [existing.id];
const states: [string, RoutineList, boolean, RoutineState, string | undefined][] = [
  ['al día', { rows: [existing], pendingIds: [], error: '' }, false, 'current', undefined],
  ['cargando', { rows: null, pendingIds: [], error: '' }, false, 'loading', undefined],
  ['carga fallida', { rows: null, pendingIds: [], error }, false, 'failed', 'Reintentar'],
  ['fila pendiente de recarga', { rows: [existing], pendingIds, error: '' }, true, 'loading', 'Consultar de nuevo'],
  ['recarga fallida', { rows: [existing], pendingIds, error }, true, 'failed', 'Reintentar'],
  ['falla la recarga por otra rutina', { rows: [existing], pendingIds: ['otra'], error }, false, 'current', 'Reintentar'],
  ['rutina cambiada', { rows: [changed], pendingIds: [], error: '' }, true, 'changed', undefined],
  ['cambio sin evento, visto al reconectar', { rows: [changed], pendingIds: [], error: '' }, false, 'changed', undefined],
  ['rutina borrada', { rows: [], pendingIds: [], error: '' }, true, 'deleted', undefined],
];

for (const [name, list, stale, expected, action] of states) {
  test(`estado de la lista, el editor y la confirmación: ${name}`, () => {
    assert.equal(listNotice(list, true)?.action, action);
    assert.equal(listNotice(list, false), undefined);
    for (const selection of [{ routine: existing, stale }, { routine: existing, stale, action: 'delete' }]) {
      assert.equal(routineState(selection, list), expected);
      assert.equal(isCurrentRoutine(selection, list.rows, list.pendingIds), expected === 'current');
    }
    // Una rutina nueva no depende de la lista.
    assert.equal(routineState({}, list), 'current');
  });
}

test('la lista avisa de que está cargando y cuántas filas faltan por recargar', () => {
  assert.equal(listNotice({ rows: null, pendingIds: [], error: '' }, true)?.text, 'Cargando rutinas…');
  assert.equal(listNotice({ rows: [], pendingIds: ['a', 'b'], error: '' }, true)?.text, 'Actualizando 2 rutinas…');
});

test('el editor explica cada estado y solo deja guardar la versión actual', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { default: Editor } = await vite.ssrLoadModule('/src/lib/RoutineEditor.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const html = (current: RoutineState): string => render(Editor, { props: {
      bots: [{ id: 'bot', name: 'Bot ficticio' }], routine: existing, draft: createRoutineDraft(existing), versionConflict: false, connected: true, current,
      save: async () => {}, cancel: () => {},
    } }).body;
    const expected: [RoutineState, RegExp][] = [
      ['loading', /role="status"[^>]*>Esperando la versión actual/],
      ['failed', /role="alert"[^>]*>No se pudo comprobar[^<]*«Reintentar»/],
      ['changed', /role="alert"[^>]*>La rutina cambió\. Cancela y vuelve a abrirla/],
      ['deleted', /role="alert"[^>]*>La rutina ya no existe/],
    ];
    assert.doesNotMatch(html('current'), /type="submit"[^>]*disabled|role="(alert|status)"/);
    for (const [state, message] of expected) {
      assert.match(html(state), message);
      assert.match(html(state), /type="submit"[^>]*disabled/);
    }
  } finally {
    await vite.close();
  }
});

test('el conflicto conserva el borrador y muestra la versión actual antes de decidir', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { default: Editor } = await vite.ssrLoadModule('/src/lib/RoutineEditor.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const html = render(Editor, { props: {
      bots: [{ id: 'bot', name: 'Bot ficticio' }], routine: existing, draft: createRoutineDraft(existing),
      currentRoutine: { ...existing, instruction: 'Versión actual', updated_at_ms: 11 },
      versionConflict: true, connected: true, current: 'changed', save: async () => {}, cancel: () => {},
    } }).body;
    assert.match(html, /Revisa la versión actual y decide si quieres guardar tu borrador/);
    assert.match(html, /guardar tu borrador sobre ella/);
    assert.match(html, /Versión actual: Resumen/);
    assert.match(html, /Versión actual<\/p>/);
    assert.match(html, /<textarea[^>]*>Resume el trabajo<\/textarea>/);
    assert.match(html, /type="submit"[^>]*disabled/);
    assert.match(html, /Guardar mi borrador sobre esta versión/);
    assert.doesNotMatch(html, /<button[^>]*type="button"[^>]*disabled[^>]*>Guardar mi borrador sobre esta versión/);
    const loadingHtml = render(Editor, { props: {
      bots: [{ id: 'bot', name: 'Bot ficticio' }], routine: existing, draft: createRoutineDraft(existing),
      currentRoutine: { ...existing, instruction: 'Versión actual', updated_at_ms: 11 },
      versionConflict: true, connected: true, current: 'loading', save: async () => {}, cancel: () => {},
    } }).body;
    assert.match(loadingHtml, /<button[^>]*type="button"[^>]*disabled[^>]*>Guardar mi borrador sobre esta versión/);
    assert.match(loadingHtml, /role="status"[^>]*>Esperando la versión actual/);
    for (const current of ['loading', 'failed'] as const) {
      const body = render(Editor, { props: {
        bots: [{ id: 'bot', name: 'Bot ficticio' }], routine: existing, draft: createRoutineDraft(existing),
        versionConflict: true, connected: true, current, save: async () => {}, cancel: () => {},
      } }).body;
      if (current === 'loading') {
        assert.match(body, /role="status"[^>]*>Esperando la versión actual/);
        assert.doesNotMatch(body, /No se pudo|Reintentar/);
      } else {
        assert.match(body, /role="alert"[^>]*>No se pudo comprobar[^<]*«Reintentar»/);
        assert.doesNotMatch(body, /Esperando la versión actual/);
      }
    }
  } finally {
    await vite.close();
  }
});

test('editar sin renombrar o borrar invalida la confirmación de ejecutar y borrar', () => {
  for (const action of ['run', 'delete'] as const) {
    const confirmation = { routine: existing, action };
    const rows = [existing];
    const changed = { ...existing, instruction: 'Otra instrucción', updated_at_ms: 11 };
    assert.ok(isCurrentRoutine(confirmation, rows));
    assert.equal(isCurrentRoutine(invalidateRoutine(confirmation, {
      type: 'routine_changed', routine: changed,
    }), rows), false);
    assert.equal(isCurrentRoutine(invalidateRoutine(confirmation, {
      type: 'routine_deleted', id: existing.id,
    }), rows), false);
    assert.ok(isCurrentRoutine(invalidateRoutine(confirmation, {
      type: 'routine_deleted', id: 'otra-rutina',
    }), rows));
  }
});

test('la estimación local omite la hora inexistente y recorre la hora repetida', () => {
  const tz = process.env.TZ;
  process.env.TZ = 'Europe/Madrid';
  try {
    const schedule = { ...readSchedule(), time: '02:30' };
    assert.equal(previewNext(schedule, Date.parse('2026-03-29T00:00:00Z')), Date.parse('2026-03-30T00:30:00Z'));
    assert.equal(previewNext(schedule, Date.parse('2026-10-25T00:45:00Z')), Date.parse('2026-10-25T01:30:00Z'));
  } finally {
    if (tz === undefined) delete process.env.TZ;
    else process.env.TZ = tz;
  }
});
