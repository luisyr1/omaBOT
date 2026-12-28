import assert from 'node:assert/strict';
import test from 'node:test';
import { CLOSED_PAGE, COLUMNS, TASK_GUIDANCE, TASK_LABELS, ReadinessRequests, TaskSnapshots, ReadPool, closedTaskPage, countFinishedToday, latestWorkDispatch, localDayBounds, nextTaskPage, openWithoutPr, rememberSeenResult, runningTaskForBot, taskBoardColumn, taskCiLabel, elapsed, taskBotLine, taskColumn, taskCounts, taskPage, taskStatus, when } from '../src/lib/tasks.ts';
import type { Dispatch, MergeReadiness, Task } from '../src/lib/types.ts';

const attempt = (id: string, attempt: number, state: Dispatch['state'], extra: Partial<Dispatch> = {}): Dispatch => ({
  id, task_id: 'tarea', bot_id: 'bot-ficticio', attempt, state, started_at_ms: attempt * 10, ...extra,
});

/** Daemon ficticio cuyas respuestas suelta la prueba, una a una o en bloque. */
function heldDaemon() {
  const held: { id: string; answer: (value: string) => void; fail: (error: Error) => void }[] = [];
  let requests = 0;
  let running = 0;
  let peak = 0;
  const read = (id: string) => () => new Promise<string>((resolve, reject) => {
    requests += 1;
    running += 1;
    peak = Math.max(peak, running);
    const done = () => { running -= 1; };
    held.push({ id, answer: (value) => { done(); resolve(value); }, fail: (error) => { done(); reject(error); } });
  });
  const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
  return {
    read, held, settle,
    get requests() { return requests; },
    get peak() { return peak; },
    /** Suelta las `n` primeras retenidas (todas sin `n`) y deja que la cola avance. */
    async release(n = held.length, value = (id: string) => `informe-${id}`) {
      for (const h of held.splice(0, n)) h.answer(value(h.id));
      await settle();
    },
  };
}

test('dos cargas solapadas con 21 tareas comparten una cola de 8, también si la segunda llega en el segundo lote y al revés', async () => {
  const ids = Array.from({ length: 21 }, (_, i) => `tarea-${i}`);
  for (const order of [ids, [...ids].reverse()]) {
    const pool = new ReadPool<string>(8);
    const daemon = heldDaemon();
    const first = Promise.allSettled(ids.map((id) => pool.run(id, daemon.read(id))));
    await daemon.settle();
    assert.equal(daemon.held.length, 8);
    // Suelta el primer lote, retiene el segundo y lanza la otra carga.
    await daemon.release(8);
    assert.equal(daemon.held.length, 8);
    const second = Promise.allSettled(order.map((id) => pool.run(id, daemon.read(id))));
    await daemon.settle();
    while (daemon.held.length) await daemon.release();
    const results = [...await first, ...await second];
    assert.equal(results.every((r) => r.status === 'fulfilled'), true);
    assert.equal(daemon.peak, 8, 'como mucho 8 lecturas a la vez entre las dos cargas');
    // La segunda carga relee las 8 ya terminadas; las otras 13 se comparten.
    assert.equal(daemon.requests, 29);
  }
});

test('tras un corte, la respuesta antigua no pisa la nueva aunque llegue después, y lo que esperaba en cola no se pide', async () => {
  const pool = new ReadPool<string>(2);
  const daemon = heldDaemon();
  const stored: Record<string, string> = {};
  const load = (id: string) => pool.run(id, daemon.read(id)).then((value) => { stored[id] = value; }, () => undefined);
  // Antes del corte: «tarea» y «otra» en marcha; «en-cola» espera plaza.
  const before = [load('tarea'), load('otra'), load('en-cola')];
  await daemon.settle();
  assert.deepEqual(daemon.held.map((h) => h.id), ['tarea', 'otra']);
  pool.clear();
  const fresh = load('tarea');
  await daemon.settle();
  // Termina «otra» (antigua, se descarta); la plaza pasa por «en-cola», que ya no se pide, y llega a la nueva.
  const [stale, other] = daemon.held.splice(0, 2);
  other.answer('antigua');
  await daemon.settle();
  assert.deepEqual(daemon.held.map((h) => h.id), ['tarea']);
  // La nueva responde «done» primero; la antigua, «running» después.
  await daemon.release(undefined, () => 'done');
  stale.answer('running');
  await Promise.all([...before, fresh]);
  assert.deepEqual(stored, { tarea: 'done' });
  assert.equal(daemon.requests, 3, 'la que esperaba en la cola anterior no llega a pedirse');
});

test('al reconectar, la entrega leída de nuevo cuenta como resultado y la respuesta desfasada no la devuelve a abierta', async () => {
  const task = { id: 'tarea', title: 'Primer encargo', state: 'in_progress' as const, created_at_ms: 1, updated_at_ms: 1 };
  const pool = new ReadPool<string>(8);
  const daemon = heldDaemon();
  const stored: Record<string, Dispatch[]> = {};
  const load = (id: string) => pool.run(id, daemon.read(id))
    .then((value) => { stored[id] = JSON.parse(value) as Dispatch[]; }, () => undefined);
  // El evento en vivo vio el intento en marcha y el fin llegó durante el corte.
  const live = [attempt('i-1', 1, 'running')];
  const old = load('tarea');
  await daemon.settle();
  pool.clear();
  const fresh = load('tarea');
  await daemon.settle();
  const [stale, current] = daemon.held.splice(0, 2);
  current.answer(JSON.stringify([attempt('i-1', 1, 'done', { summary: 'Informe ficticio' })]));
  stale.answer(JSON.stringify([attempt('i-1', 1, 'running')]));
  await Promise.all([old, fresh]);
  const work = latestWorkDispatch('tarea', stored.tarea, live);
  assert.equal(work?.state, 'done');
  assert.equal(work?.summary, 'Informe ficticio');
  assert.deepEqual(taskCounts([task], () => work, () => false), { open: 0, results: ['tarea'] });
  // Una vez visto, deja de contar sin volver a «En curso».
  assert.deepEqual(taskCounts([task], () => work, (id) => id === 'i-1'), { open: 0, results: [] });
});

test('al reabrir con 21 entregas sin PR ya vistas, se leen todas y solo la lectura fallida queda abierta', async () => {
  const tasks = Array.from({ length: 21 }, (_, i) => ({
    id: `tarea-${i}`, title: `Entrega ${i}`, state: 'in_progress' as const, created_at_ms: i, updated_at_ms: i,
  }));
  const pool = new ReadPool<Dispatch>(8);
  const daemon = heldDaemon();
  const read: Record<string, Dispatch> = {};
  const loads = tasks.filter(openWithoutPr).map(({ id }) => pool.run(id, daemon.read(id))
    .then((value) => { read[id] = JSON.parse(value) as Dispatch; }, () => undefined));
  await daemon.settle();
  while (daemon.held.length) {
    const failing = daemon.held.findIndex((h) => h.id === 'tarea-3');
    if (failing >= 0) {
      daemon.held.splice(failing, 1)[0].fail(new Error('lectura fallida ficticia'));
      await daemon.settle();
    }
    await daemon.release(undefined, (id) => JSON.stringify(attempt(`i-${id}`, 1, 'done', { task_id: id })));
  }
  await Promise.all(loads);
  assert.equal(daemon.peak <= 8, true);
  // Un fallo no corta el resto: la última también se lee, y solo la fallida sigue abierta.
  assert.equal(read['tarea-20']?.state, 'done');
  const seen = (id: string) => id.startsWith('i-');
  assert.deepEqual(taskCounts(tasks, (id) => read[id], seen), { open: 1, results: [] });
});

test('el último intento de trabajo ignora revisiones y otras tareas, y prefiere la copia en vivo', () => {
  const read = [attempt('uno', 1, 'failed'), attempt('dos', 2, 'running')];
  const live = [attempt('dos', 2, 'done', { summary: 'Informe ficticio' }), attempt('rev', 3, 'done', { kind: 'review' }),
    { ...attempt('otra', 9, 'done'), task_id: 'otra-tarea' }];
  assert.equal(latestWorkDispatch('tarea', read, live)?.summary, 'Informe ficticio');
  assert.equal(latestWorkDispatch('tarea', read)?.state, 'running');
  assert.equal(latestWorkDispatch('tarea', undefined, []), undefined);
});

test('tras un corte, la copia «en curso» del chat no tapa el informe leído al reconectar, en ningún orden', () => {
  const read = [attempt('dos', 2, 'done', { summary: 'Informe ficticio' })];
  const stale = [attempt('dos', 2, 'running')];
  assert.equal(latestWorkDispatch('tarea', read, stale)?.summary, 'Informe ficticio');
  assert.equal(latestWorkDispatch('tarea', stale, read)?.summary, 'Informe ficticio');
  // Entre dos estados terminales, manda la copia más reciente (la de la última lista).
  assert.equal(latestWorkDispatch('tarea', [attempt('dos', 2, 'blocked')], read)?.state, 'done');
  // Un intento nuevo en marcha sí sustituye al anterior terminado.
  assert.equal(latestWorkDispatch('tarea', read, [attempt('tres', 3, 'running')])?.state, 'running');
});

test('una tarea sin PR ya entregada sale de las abiertas y cuenta como resultado hasta verlo', () => {
  const tasks: Task[] = [
    { id: 'entregada', title: 'Resumen ficticio', state: 'in_progress', created_at_ms: 1, updated_at_ms: 1 },
    { id: 'en-marcha', title: 'Otra ficticia', state: 'in_progress', created_at_ms: 1, updated_at_ms: 1 },
    { id: 'con-pr', title: 'Con PR ficticio', state: 'in_progress', pr_number: 3, created_at_ms: 1, updated_at_ms: 1 },
    { id: 'bloqueada', title: 'Bloqueada ficticia', state: 'assigned', created_at_ms: 1, updated_at_ms: 1 },
    { id: 'pendiente', title: 'Pendiente ficticia', state: 'pending', created_at_ms: 1, updated_at_ms: 1 },
    { id: 'cerrada', title: 'Cerrada ficticia', state: 'merged', created_at_ms: 1, updated_at_ms: 1 },
  ];
  const work: Record<string, Pick<Dispatch, 'id' | 'state'>> = {
    entregada: { id: 'i-entregada', state: 'done' }, 'en-marcha': { id: 'i-marcha', state: 'running' },
    'con-pr': { id: 'i-pr', state: 'done' }, bloqueada: { id: 'i-bloqueada', state: 'blocked' },
  };
  const counts = (seen: string[]) => taskCounts(tasks, (id) => work[id], (id) => seen.includes(id));
  // La bloqueada espera una decisión y la del PR sigue su flujo: siguen abiertas.
  assert.deepEqual(counts([]), { open: 4, results: ['entregada'] });
  assert.deepEqual(counts(['i-entregada']), { open: 4, results: [] });
  // Sin datos del intento, se cuenta como antes.
  assert.deepEqual(taskCounts(tasks, () => undefined, () => false), { open: 5, results: [] });
});

test('desde la tarea se dice dónde está su bot y desde cuándo', () => {
  const now = Date.UTC(2026, 11, 22, 12);
  const at = (place: 'here' | 'elsewhere' | 'stopped' | 'idle', minutes?: number) =>
    ({ task_id: 't', bot_id: 'b', place, since_ms: minutes === undefined ? undefined : now - minutes * 60_000 });
  assert.equal(elapsed(now - 20_000, now), 'menos de 1 min');
  assert.equal(elapsed(now - 125 * 60_000, now), '2 h 5 min');
  assert.equal(elapsed(now - 50 * 3_600_000, now), '2 días');
  assert.equal(taskBotLine(at('here', 4), 'Lumi', undefined, now).text, 'Lumi trabaja en esta tarea desde hace 4 min.');
  assert.equal(taskBotLine(at('elsewhere', 4), 'Lumi', 'Otra', now).text, 'Lumi está ahora en otra tarea, «Otra», desde hace 4 min.');
  assert.match(taskBotLine(at('elsewhere'), 'Lumi', undefined, now).text, /fuera de esta tarea\.$/);
  const stopped = taskBotLine(at('stopped', 23), 'Lumi', undefined, now);
  assert.match(stopped.text, /^Lumi está parado desde hace 23 min/);
  assert.equal(stopped.tone, 'bad');
  assert.equal(taskBotLine(at('idle'), 'Lumi', undefined, now).text, 'Lumi aún no ha empezado.');
});

test('la hora de las tareas sale en 24 h con dos dígitos', () => {
  const early = new Date();
  early.setHours(1, 6, 0, 0);
  assert.equal(when(early.getTime()), '01:06');
  early.setHours(13, 6, 0, 0);
  assert.equal(when(early.getTime()), '13:06');
});

test('el día local respeta los cambios de hora', () => {
  const original = process.env.TZ;
  try {
    process.env.TZ = 'Europe/Madrid';
    const spring = localDayBounds(new Date(2026, 2, 29, 12));
    const autumn = localDayBounds(new Date(2026, 9, 25, 12));
    assert.equal(spring.end - spring.start, 23 * 60 * 60 * 1000);
    assert.equal(autumn.end - autumn.start, 25 * 60 * 60 * 1000);
  } finally {
    if (original === undefined) delete process.env.TZ;
    else process.env.TZ = original;
  }
});

test('el recuento excluye la medianoche siguiente para fusiones y entregas', async () => {
  const start = 1000, end = 2000;
  const tasks: Task[] = [
    { ...task, id: 'm1', state: 'merged', updated_at_ms: end },
    { ...task, id: 'm2', state: 'merged', updated_at_ms: end },
    { ...task, id: 'd1', state: 'in_progress', pr_number: undefined },
    { ...task, id: 'd2', state: 'in_progress', pr_number: undefined },
  ];
  const result = await countFinishedToday(tasks, start, end, {
    current: () => true,
    timeline: async (id) => ({ entries: [{ id: 1, ts_ms: id === 'm1' ? end - 1 : end, kind: 'task', title: '', state: 'merged', from: 'awaiting_merge' }] }),
    work: async (id) => ({ state: 'done', ended_at_ms: id === 'd1' ? start : end }),
  });
  assert.deepEqual(result, { count: 2, incomplete: false });
});

test('una fusión anterior conocida no deja el dato incompleto aunque se edite hoy', async () => {
  const merged: Task = { ...task, id: 'm', state: 'merged', updated_at_ms: 1500 };
  let pages = 0;
  const result = await countFinishedToday([merged], 1000, 2000, {
    current: () => true,
    timeline: async (_id, before) => {
      pages++;
      return before === undefined
        ? { entries: [{ id: 2, ts_ms: 1500, kind: 'note', text: 'editada' }], next_before: 2 }
        : { entries: [{ id: 1, ts_ms: 999, kind: 'task', title: '', state: 'merged', from: 'awaiting_merge' }] };
    },
    work: async () => undefined,
  });
  assert.equal(pages, 2);
  assert.deepEqual(result, { count: 0, incomplete: false });
  const missing = await countFinishedToday([merged], 1000, 2000, {
    current: () => true, timeline: async () => ({ entries: [] }), work: async () => undefined,
  });
  assert.deepEqual(missing, { count: 0, incomplete: true });
});

test('tras un corte no se atribuye al bot el intento antiguo de un PR terminado', () => {
  const pr: Task = { ...task, id: 'tarea', state: 'in_review' };
  let work = attempt('intento', 1, 'running');
  let fresh = true;
  const find = (tasks: Task[]) => runningTaskForBot(tasks, 'bot-ficticio', () => work, () => fresh);
  assert.equal(find([pr])?.id, pr.id);
  fresh = false; // Se perdió la conexión y la caché aún conserva el intento anterior.
  assert.equal(find([pr]), undefined);
  assert.equal(find([{ ...pr, state: 'merged' }]), undefined);
  work = { ...work, state: 'done' }; // Al reconectar llega el intento terminado.
  fresh = true;
  assert.equal(find([pr]), undefined);
  work = { ...work, state: 'running' };
  assert.equal(find([{ ...pr, state: 'merged' }]), undefined);
});

test('una lectura caducada no pide más páginas ni tareas después de sus respuestas', async () => {
  const tasks: Task[] = Array.from({ length: 10 }, (_, i) => ({ ...task, id: String(i), state: 'merged', updated_at_ms: 1000 }));
  let current = true;
  let calls = 0;
  const pending: (() => void)[] = [];
  const result = countFinishedToday(tasks, 1000, 2000, {
    current: () => current,
    timeline: async () => {
      calls++;
      await new Promise<void>(resolve => pending.push(resolve));
      return { entries: [], next_before: 5 };
    },
    work: async () => undefined,
  });
  assert.equal(calls, 4);
  current = false;
  pending.forEach(resolve => resolve());
  assert.equal(await result, undefined);
  assert.equal(calls, 4);
});

test('sin PR, la tarea entregada sale de «En curso»; con PR o sin terminar, sigue su estado', () => {
  assert.equal(taskColumn({ state: 'in_progress' }, { state: 'done' }), 'done');
  assert.equal(taskColumn({ state: 'assigned' }, { state: 'done' }), 'done');
  assert.equal(taskColumn({ state: 'in_progress' }, { state: 'running' }), 'doing');
  assert.equal(taskColumn({ state: 'in_progress' }, { state: 'blocked' }), 'doing');
  assert.equal(taskColumn({ state: 'in_progress', pr_number: 3 }, { state: 'done' }), 'doing');
  assert.equal(taskColumn({ state: 'merged' }, { state: 'done' }), 'done');
  assert.equal(taskColumn({ state: 'in_progress' }), 'doing');
});

test('sin PR, una tarea en curso con el informe entregado no dice que el bot sigue trabajando', () => {
  assert.equal(taskStatus('in_progress', { state: 'done' }).label, 'informe por revisar');
  assert.equal(taskStatus('in_progress', { state: 'done', seen: true }).label, 'informe visto');
  assert.equal(taskStatus('assigned', { state: 'blocked' }).label, 'espera una decisión');
  // En marcha, con PR o ya cerrada, manda el estado de la tarea.
  assert.equal(taskStatus('in_progress', { state: 'running' }).label, 'en curso');
  assert.equal(taskStatus('in_progress', { state: 'done', pr: true }).label, 'en curso');
  assert.equal(taskStatus('cancelled', { state: 'done' }).label, 'cancelada');
  assert.equal(taskStatus('in_progress', { state: 'failed' }).label, 'en curso');
});

const task: Task = {
  id: 'tarea', title: 'Tarea ficticia', state: 'pending', created_at_ms: 1, updated_at_ms: 1,
  pr_number: 4, head_sha: 'abc',
};

test('un estado de una versión futura sigue accesible con etiqueta de respaldo', () => {
  assert.equal(taskBoardColumn('estado_futuro'), 'other');
  assert.equal(taskStatus('estado_futuro').label, 'Estado desconocido');
  assert.equal(taskStatus('constructor').label, 'Estado desconocido');
});

test('cada estado explica qué espera o cómo terminó la tarea', () => {
  assert.equal(taskStatus('pending').guidance, 'Espera a que un bot la tome.');
  assert.equal(taskStatus('in_progress').guidance, 'El bot está trabajando; abre Actividad para ver sus avances.');
  assert.equal(taskStatus('awaiting_merge').guidance, 'El PR está listo; te toca decidir si se integra.');
  assert.equal(taskStatus('changes_requested').guidance, 'Un revisor pidió cambios; el bot los corrige antes de seguir.');
  assert.equal(taskStatus('changes_requested').label, 'en corrección');
  assert.equal(taskStatus('awaiting_merge').label, 'espera tu aprobación');
  assert.equal(taskStatus('failed').guidance, 'El intento terminó con error; abre Actividad para ver el motivo.');
  assert.deepEqual(Object.keys(TASK_GUIDANCE).sort(), Object.keys(TASK_LABELS).sort());
});

test('mostrar más pagina las terminadas y excluye las fallidas', () => {
  const tasks: Task[] = Array.from({ length: CLOSED_PAGE + 3 }, (_, i) =>
    ({ ...task, id: String(i), state: i < CLOSED_PAGE ? 'merged' : 'failed' }));
  const first = closedTaskPage(tasks, CLOSED_PAGE);
  assert.equal(first.total, CLOSED_PAGE);
  assert.equal(first.items.length, CLOSED_PAGE);
  assert.deepEqual(closedTaskPage(tasks, CLOSED_PAGE * 2).items, tasks.slice(0, CLOSED_PAGE));
});

test('las fallidas también se paginan y la reanudable de la segunda página sigue accesible', () => {
  const failures: Task[] = Array.from({ length: CLOSED_PAGE + 3 }, (_, i) =>
    ({ ...task, id: String(i), state: 'failed', ...(i === CLOSED_PAGE + 1 ? { pr_number: 4, worktree_path: '/ficticio' } : {}) }));
  assert.equal(taskPage(failures, CLOSED_PAGE).items.length, CLOSED_PAGE);
  const more = taskPage(failures, CLOSED_PAGE * 2);
  assert.equal(more.total, CLOSED_PAGE + 3);
  assert.equal(more.items[CLOSED_PAGE + 1].pr_number, 4);
  assert.equal(more.items[CLOSED_PAGE + 1].worktree_path, '/ficticio');
});

test('la tarea que se sigue aparece en terminadas aunque quede fuera de la página', () => {
  const tasks: Task[] = Array.from({ length: CLOSED_PAGE + 3 }, (_, i) => ({ ...task, id: String(i), state: 'merged' }));
  const page = closedTaskPage(tasks, CLOSED_PAGE, String(CLOSED_PAGE + 2));
  assert.equal(page.items.length, CLOSED_PAGE + 1);
  assert.equal(page.items[0].id, String(CLOSED_PAGE + 2));
  assert.equal(page.total, CLOSED_PAGE + 3);
  assert.equal(closedTaskPage(tasks, CLOSED_PAGE, '0').items.length, CLOSED_PAGE);
  assert.equal(closedTaskPage([{ ...task, id: 'viva', state: 'in_progress' }], CLOSED_PAGE, 'viva').items.length, 0);
});

test('una entrega sin revisar permanece accesible fuera de la primera página', () => {
  const tasks: Task[] = Array.from({ length: CLOSED_PAGE + 3 }, (_, i) => ({
    ...task, id: String(i), state: i === CLOSED_PAGE + 1 ? 'in_progress' : 'merged',
    pr_number: i === CLOSED_PAGE + 1 ? undefined : 4,
  }));
  const unseenId = String(CLOSED_PAGE + 1);
  const page = closedTaskPage(tasks, CLOSED_PAGE, null, id => id === unseenId ? { state: 'done' } : undefined, new Set([unseenId]));
  assert.equal(page.total, CLOSED_PAGE + 3);
  assert.equal(page.items.filter(item => item.id === unseenId).length, 1);
  assert.equal(page.items.length, CLOSED_PAGE + 1);
});

test('leer 201 informes vigentes no devuelve el primero a pendientes', () => {
  const tasks: Task[] = Array.from({ length: 201 }, (_, i) => ({
    ...task, id: `t-${i}`, state: 'in_progress', pr_number: undefined,
  }));
  const workOf = (id: string) => ({ id: `intento-${id}`, state: 'done' as const });
  let seen: string[] = [];
  for (const item of tasks) seen = rememberSeenResult(seen, workOf(item.id).id, tasks, workOf, true);
  assert.equal(seen.length, 201);
  assert.equal(taskCounts(tasks, workOf, id => seen.includes(id)).results.length, 0);
  const old = Array.from({ length: 201 }, (_, i) => `viejo-${i}`);
  assert.equal(rememberSeenResult(old, 'nuevo', [], () => undefined, false).length, 202);
  assert.equal(rememberSeenResult(old, 'nuevo', [], () => undefined, true).length, 201);
});

test('mostrar más salta páginas enteramente visibles por informes sin revisar', () => {
  const tasks: Task[] = Array.from({ length: 41 }, (_, i) => ({
    ...task, id: String(i), state: i >= 20 && i < 40 ? 'in_progress' : 'merged',
    pr_number: i >= 20 && i < 40 ? undefined : 4,
  }));
  const unseen = new Set(tasks.slice(20, 40).map(item => item.id));
  const pageAt = (limit: number) => closedTaskPage(tasks, limit, null, id => unseen.has(id) ? { state: 'done' } : undefined, unseen);
  assert.equal(pageAt(20).items.length, 40);
  const next = nextTaskPage(20, tasks, pageAt(20).items);
  assert.equal(next.limit, 60);
  assert.equal(next.firstAdded, '40');
  assert.equal(pageAt(next.limit).items.length, 41);
});

test('mostrar más localiza la primera ausencia entre muchas páginas y respeta las ancladas', () => {
  const tasks: Task[] = Array.from({ length: 1001 }, (_, i) => ({ ...task, id: String(i), state: 'merged' }));
  const unseen = new Set(tasks.slice(20, 1000).map(item => item.id));
  const page = closedTaskPage(tasks, 20, '1000', undefined, unseen);
  assert.equal(page.items.length, 1001);
  assert.deepEqual(nextTaskPage(20, tasks, page.items), { limit: 20, firstAdded: undefined });
  const withoutPinned = closedTaskPage(tasks, 20, null, undefined, unseen);
  assert.deepEqual(nextTaskPage(20, tasks, withoutPinned.items), { limit: 1020, firstAdded: '1000' });
  assert.equal(new Set(withoutPinned.items.map(item => item.id)).size, 1000);
});

test('el detalle descarta la respuesta de A cuando llega después de B', () => {
  const requests = new ReadinessRequests();
  const a = requests.start();
  const b = requests.start();
  const taskB = { ...task, head_sha: 'def' };
  const replyB = { task_id: task.id, pr_number: 4, head_sha: 'def', ci: 'success' } as MergeReadiness;
  assert.equal(requests.resolve(b, taskB, replyB), replyB);
  assert.equal(requests.resolve(a, task, { ...replyB, head_sha: 'abc' }), null);
  assert.equal(requests.resolve(b, taskB, { ...replyB, head_sha: 'abc' }), null);
  requests.invalidate();
  assert.equal(requests.resolve(b, taskB, replyB), null);
});

test('todos los estados tienen una única columna y las terminadas van aparte', () => {
  const states = COLUMNS.flatMap((column) => column.states).sort();
  assert.deepEqual(states, Object.keys(TASK_LABELS).filter((state) => state !== 'failed' && state !== 'cancelled').sort());
  assert.deepEqual(COLUMNS.filter((column) => column.closed).flatMap((column) => column.states),
    ['merged']);
  assert.equal(COLUMNS.find((column) => column.states.includes('changes_requested')),
    COLUMNS.find((column) => column.states.includes('in_progress')));
  assert.notEqual(COLUMNS.find((column) => column.states.includes('awaiting_merge')),
    COLUMNS.find((column) => column.states.includes('in_review')));
});

test('un evento durante la carga mueve la tarea sin duplicarla', () => {
  const sync = new TaskSnapshots();
  const ticket = sync.start();
  const event: Task = { ...task, state: 'in_progress' };
  sync.event(event);
  assert.deepEqual(sync.finish(ticket, [task]), [event]);
});

test('reconectar invalida la carga anterior y toma la lista de la nueva conexión', () => {
  const sync = new TaskSnapshots();
  const old = sync.start();
  sync.invalidate();
  const next = sync.start();
  const event: Task = { ...task, state: 'awaiting_merge', updated_at_ms: 2 };
  sync.event(event);
  assert.equal(sync.finish(old, [task]), undefined);
  assert.deepEqual(sync.finish(next, []), [event]);
});

test('la CI solo describe el PR y la cabecera que aparecen en la tarea', () => {
  const readiness = { task_id: task.id, pr_number: 4, head_sha: 'abc', ci: 'success' } as MergeReadiness;
  assert.equal(taskCiLabel(task, readiness), 'En verde');
  assert.equal(taskCiLabel(task, { ...readiness, ci: 'no_checks' }), 'Sin comprobaciones');
  assert.equal(taskCiLabel(task, { ...readiness, ci: 'unknown' }), 'Sin datos');
  assert.equal(taskCiLabel({ ...task, head_sha: 'otra' }, readiness), 'Sin datos');
  assert.equal(taskCiLabel({ ...task, pr_number: 5 }, readiness), 'Sin datos');
  assert.equal(taskCiLabel(task, null), 'Sin datos');
});

test('al reabrir, un encargo con informe guardado aparece una sola vez por ID y cuenta una vez como resultado', () => {
  const task: Task = { id: 'tarea', title: 'Encargo ficticio', state: 'in_progress', created_at_ms: 1, updated_at_ms: 1 };
  // El informe ya estaba guardado; al reabrir, la lista y el evento en vivo traen la misma tarea,
  // y el intento en vivo aún figura en marcha.
  const stored = [attempt('i-1', 1, 'done', { summary: 'Informe ficticio' })];
  const sync = new TaskSnapshots();
  const ticket = sync.start();
  sync.event({ ...task, updated_at_ms: 2 });
  const tasks = sync.finish(ticket, [task]) ?? [];
  assert.equal(tasks.filter((t) => t.id === 'tarea').length, 1, 'una sola tarjeta para el ID');
  const work = latestWorkDispatch('tarea', stored, [attempt('i-1', 1, 'running')]);
  assert.equal(work?.summary, 'Informe ficticio');
  assert.equal(taskColumn(tasks[0], work), 'done');
  assert.deepEqual(taskCounts(tasks, () => work, () => false), { open: 0, results: ['tarea'] });
});
