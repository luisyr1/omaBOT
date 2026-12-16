/**
 * Galería `state=dos-encargos`: dos encargos sin PR de bots distintos (Faro y Nube) terminan en el
 * mismo milisegundo. Datos ficticios, sin daemon ni red. Lo usa `first-hour-gallery.ts`.
 *
 * ?caso=exito-fallo | exito-exito
 * ?fase=inicial (ambos en curso, lista en orden normal) | reabierta (ambos terminados, lista inversa)
 * ?cruce=1 control negativo: el doble devuelve a cada tarea el informe de la otra.
 */
import { emit } from '@tauri-apps/api/event';
import { store } from '../src/lib/store.svelte';
import type { Dispatch, Task } from '../src/lib/types';

export function twoReports(query: URLSearchParams, coordinatorId: string) {
  const caso = query.get('caso') === 'exito-exito' ? 'exito-exito' : 'exito-fallo';
  const fase = query.get('fase') === 'reabierta' ? 'reabierta' : 'inicial';
  const crossed = query.get('cruce') === '1';

  const now = new Date().setHours(1, 0, 0, 0);
  /** Fin común de los dos intentos: el mismo milisegundo (hoy, 01:06). */
  const endedAt = now + 6 * 60_000;
  const bot = (id: string, name: string, template: string, color: string, kind: string) => ({
    id, name, template, is_front: false, engine: 'fake', mascot_seed: name.length,
    created_at_ms: now - 3_600_000, channel_id: `canal-${id}`, capabilities: ['memory'],
    mascot: { kind, material: 'mixto', eyes: 'pastillas', gaze: 'frente', color },
  });
  const faro = bot('bot-faro', 'Faro', 'writer', '#e0af68', 'gota');
  const nube = bot('bot-nube', 'Nube', 'researcher', '#9ece6a', 'nube');

  const expected = {
    'tarea-faro-a1': {
      title: 'Inventariar los faros del norte', bot: 'Faro', dispatch: 'intento-faro-a1', outcome: 'done' as const,
      report: 'INFORME-FARO-A1: catorce faros revisados, dos sin luz.',
    },
    'tarea-nube-b2': caso === 'exito-fallo'
      ? {
        title: 'Prever la nubosidad del puerto', bot: 'Nube', dispatch: 'intento-nube-b2', outcome: 'failed' as const,
        report: 'INFORME-NUBE-B2-FALLO: el radar ficticio no da datos; no puedo prever la nubosidad.',
      }
      : {
        title: 'Prever la nubosidad del puerto', bot: 'Nube', dispatch: 'intento-nube-b2', outcome: 'done' as const,
        report: 'INFORME-NUBE-B2: cielo cubierto hasta el jueves.',
      },
  };
  type TaskId = keyof typeof expected;
  const ids = Object.keys(expected) as TaskId[];
  const owner = (id: TaskId) => (expected[id].bot === 'Faro' ? faro : nube);

  const running = (id: TaskId): Dispatch => ({
    id: expected[id].dispatch, task_id: id, bot_id: owner(id).id, dispatched_by: coordinatorId, attempt: 1,
    kind: 'work', state: 'running', started_at_ms: now,
  });
  const finished = (id: TaskId): Dispatch => ({
    ...running(id), state: expected[id].outcome, summary: expected[id].report, ended_at_ms: endedAt,
  });
  const openTask = (id: TaskId): Task => ({
    id, title: expected[id].title, description: `Encargo ficticio ${id}`, state: 'in_progress',
    assigned_bot_id: owner(id).id, created_by_bot_id: coordinatorId, created_at_ms: now, updated_at_ms: now,
  });
  /** Como el daemon: sin PR, el éxito deja la tarea «en curso»; el fallo la pasa a «failed». */
  const closedTask = (id: TaskId): Task => ({
    ...openTask(id), state: expected[id].outcome === 'failed' ? 'failed' : 'in_progress', updated_at_ms: endedAt,
  });

  let tasks: Task[] = ids.map(fase === 'reabierta' ? closedTask : openTask);
  let dispatches: Dispatch[] = ids.map(fase === 'reabierta' ? finished : running);
  const states = new Map<string, string>([[faro.id, 'idle'], [nube.id, 'idle']]);
  if (fase === 'inicial') { states.set(faro.id, 'working'); states.set(nube.id, 'working'); }
  let reversed = fase === 'reabierta';
  /** `list_tasks_orders`: los ID que devolvió cada lectura de `list_tasks`, en su orden. */
  const calls = { list_tasks: 0, list_tasks_orders: [] as string[][], list_dispatches: [] as string[] };
  const event = (payload: Record<string, unknown>) => emit('omabot:event', payload);

  /** Los dos intentos terminan en el mismo milisegundo; sus eventos salen a la vez. */
  async function finishBoth() {
    const done = ids.map(finished);
    const updated = ids.map(closedTask);
    dispatches = done;
    tasks = tasks.map((t) => updated.find(({ id }) => id === t.id) ?? t);
    states.set(faro.id, 'idle');
    states.set(nube.id, 'idle');
    await Promise.all([
      ...done.map((dispatch) => event({ type: 'dispatch_updated', dispatch })),
      ...updated.map((task) => event({ type: 'task_updated', task })),
      event({ type: 'bot_state_changed', bot_id: faro.id, state: 'idle' }),
      event({ type: 'bot_state_changed', bot_id: nube.id, state: 'idle' }),
    ]);
    return done.map(({ id, state, ended_at_ms }) => ({ id, state, ended_at_ms }));
  }

  /** Respuesta del doble, o `undefined` si la petición no es suya. */
  function reply(req: Record<string, unknown>) {
    if (req.type === 'list_tasks') {
      calls.list_tasks += 1;
      const list = reversed ? [...tasks].reverse() : [...tasks];
      calls.list_tasks_orders.push(list.map(({ id }) => id));
      return { tasks: list };
    }
    if (req.type === 'list_dispatches') {
      calls.list_dispatches.push(String(req.task_id));
      const own = dispatches.filter(({ task_id }) => task_id === req.task_id);
      if (!crossed) return { dispatches: own };
      return { dispatches: own.map((d) => ({ ...d, summary: dispatches.find((o) => o.task_id !== d.task_id)?.summary })) };
    }
    return undefined;
  }

  if (fase === 'inicial') localStorage.removeItem('omabot.seenResults');
  return {
    bots: [faro, nube],
    channels: [faro, nube].map((b) => ({
      id: b.channel_id, name: b.name.toLowerCase(), created_at_ms: now - 3_600_000, bot_id: b.id, members: [b.id],
    })),
    botStates: () => [...states].map(([bot_id, state]) => ({ bot_id, state })),
    reply,
    api: {
      caso, fase, expected, finishBoth,
      reverse: () => { reversed = true; },
      get calls() { return structuredClone(calls); },
      view: () => JSON.parse(JSON.stringify(store.view)),
    },
  };
}
