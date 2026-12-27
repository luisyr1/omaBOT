import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { ActionGate } from '../src/lib/action-gate.ts';
import { chatDispatches } from '../src/lib/chat-layout.ts';
import { latestWorkDispatch } from '../src/lib/tasks.ts';
import { askingKey, botSuggestions, panelDelegations, panelMilestones, panelScope, panelTurnLines, panelUsage, tabFromKey, turnLineLabel } from '../src/lib/right-panel.ts';
import type { AttentionItem, Bot, Channel, Dispatch, Suggestion, TimelineEntry, UsageRecord } from '../src/lib/types.ts';

const bot = { id: 'a', name: 'Ficticio', engine: 'fake', created_at_ms: 0, mascot_seed: 1 } satisfies Bot;
const channel = { id: 'canal', name: 'prueba', created_at_ms: 0, bot_id: 'a' } satisfies Channel;

test('el panel plegado no tiene ámbito y no arrastra el del canal anterior', () => {
  assert.equal(panelScope(false, channel, bot), null);
  assert.equal(panelScope(true, channel, bot)?.key, 'canal:a');
  assert.equal(panelScope(true, { ...channel, bot_id: 'b' }, bot), null);
  assert.equal(panelScope(true, undefined, bot), null);
  assert.equal(panelScope(true, { ...channel, bot_id: undefined, members: ['b'] }, bot), null);
  assert.equal(panelScope(true, { ...channel, id: 'otro' }, bot)?.key, 'otro:a');
  const usage = { bot_id: 'a', channel_id: 'canal', ts_ms: 1, engine: 'fake',
    input_tokens: 0, output_tokens: 1, cache_read_tokens: 0, cache_write_tokens: 0 } satisfies UsageRecord;
  assert.equal(panelUsage(usage, 'a', 'canal'), usage);
  assert.equal(panelUsage(usage, 'a', 'otro'), null);
  assert.equal(panelUsage(usage, 'b', 'canal'), null);
});

test('se muestran solo las sugerencias del bot y la actividad atribuible al canal', () => {
  const idea = { id: 's', bot_id: 'b', target_bot_id: 'a', kind: 'nudge', state: 'pending',
    title: 'prueba', detail: '', created_at_ms: 0 } satisfies Suggestion;
  assert.deepEqual(botSuggestions([idea, { ...idea, id: 't', state: 'accepted' }], 'a'), [idea]);
  assert.deepEqual(botSuggestions([idea], 'b'), []);
  const message: TimelineEntry = { id: 1, ts_ms: 1, kind: 'message', message_id: 'm', channel_id: 'canal',
    author: { kind: 'human' }, text: 'prueba', turn_id: 'turno' };
  const entries: TimelineEntry[] = [
    message,
    { ...message, id: 2, channel_id: 'otro', turn_id: 'ajeno' },
    { id: 3, ts_ms: 3, kind: 'state', state: 'thinking', turn_id: 'turno' },
    { id: 4, ts_ms: 4, kind: 'state', state: 'working', turn_id: 'turno' },
    { id: 5, ts_ms: 5, kind: 'tool', tool: 'leer', source: 'engine', turn_id: 'turno' },
    { id: 6, ts_ms: 6, kind: 'state', state: 'working', turn_id: 'ajeno' },
    { id: 7, ts_ms: 7, kind: 'error', message: 'ajeno', turn_id: 'ajeno' },
    { id: 8, ts_ms: 8, kind: 'state', state: 'idle', turn_id: 'turno' },
    { id: 9, ts_ms: 9, kind: 'state', state: 'idle' },
    { ...message, id: 10, turn_id: 'segundo' },
    { id: 11, ts_ms: 11, kind: 'state', state: 'working', turn_id: 'segundo' },
    { id: 12, ts_ms: 12, kind: 'error', message: 'fallo', turn_id: 'segundo' },
  ];
  // Hitos del canal, sin mensajes ni herramientas, un inicio por turno y nada de otros canales.
  assert.deepEqual(panelMilestones(entries, 'canal').map((m) => [m.id, m.kind]),
    [[3, 'start'], [8, 'end'], [11, 'start'], [12, 'error']]);
  assert.deepEqual(panelMilestones(entries, 'canal', 2).map((m) => m.id), [11, 12]);
  assert.deepEqual(panelMilestones(entries, 'otro').map((m) => [m.id, m.kind]), [[6, 'start'], [7, 'error']]);
  assert.deepEqual(panelMilestones([message], 'canal'), []);
});

test('«Ahora mismo» junta los turnos: el que sigue, los terminados en una línea y los errores aparte (#760)', () => {
  const m = (id: number, turn: string, kind: 'start' | 'end' | 'error' | 'cancelled') => ({ id, ts_ms: id, turn, kind });
  // Dos turnos terminados → una línea con cuántos y la hora del último; el tercero sigue.
  const lines = panelTurnLines([m(1, 'a', 'start'), m(2, 'a', 'end'), m(3, 'b', 'start'), m(4, 'b', 'end'), m(5, 'c', 'start')]);
  assert.deepEqual(lines.map((l) => [l.kind, l.count, l.ts_ms]), [['done', 2, 4], ['open', 1, 5]]);
  assert.deepEqual(lines.map(line => turnLineLabel(line)), [{ text: 'Terminó 2 turnos', at: 'el último, ' }, { text: 'Turno en curso', at: 'desde ' }]);
  assert.deepEqual(turnLineLabel({ id: 1, ts_ms: 1, kind: 'done', count: 1 }), { text: 'Terminó un turno', at: '' });
  // Un error queda aparte; un fin sin su inicio (recortado) cuenta como terminado.
  assert.deepEqual(panelTurnLines([m(1, 'a', 'end'), m(2, 'b', 'start'), m(3, 'b', 'error')]).map((l) => [l.kind, l.count]),
    [['done', 1], ['open', 1], ['error', 1]]);
});

test('«Ahora mismo» cuenta quién tiene cada encargo del chat y qué falta, sin lo ya visto', () => {
  const base: Dispatch = { id: 'i1', task_id: 't1', bot_id: 'redactor', dispatched_by: 'coordi', attempt: 1,
    kind: 'work', state: 'running', started_at_ms: 10 };
  const shown: Dispatch[] = [
    base,
    { ...base, id: 'i2', task_id: 't2', started_at_ms: 20 },
    { ...base, id: 'i3', task_id: 't3', started_at_ms: 30 },
    { ...base, id: 'i4', task_id: 't4', started_at_ms: 40 },
    { ...base, id: 'r1', task_id: 't5', kind: 'review', started_at_ms: 50 },
  ];
  // El último intento conocido manda (lectura o evento), no la copia que enseña el chat.
  const latest: Record<string, Dispatch> = {
    t1: { ...base, state: 'done', ended_at_ms: 60 },
    t2: { ...base, id: 'i2', task_id: 't2', state: 'blocked', started_at_ms: 20 },
    t3: { ...base, id: 'i3', task_id: 't3', state: 'done', ended_at_ms: 35 },
    t4: { ...base, id: 'i4', task_id: 't4', state: 'running', started_at_ms: 40 },
  };
  const titles: Record<string, string> = { t1: 'Resumen', t2: 'Agenda', t4: 'Portada' };
  const any = () => true;
  const items = panelDelegations(shown, (id) => latest[id], (id) => titles[id], (id) => id === 'i3', any);
  assert.deepEqual(items, [
    { taskId: 't1', botId: 'redactor', title: 'Resumen', need: 'result' },
    { taskId: 't4', botId: 'redactor', title: 'Portada', need: 'working' },
    { taskId: 't2', botId: 'redactor', title: 'Agenda', need: 'decision' },
  ]);
  // Con el informe visto, sale; sin intento conocido, tampoco se inventa; nunca más de `limit`.
  assert.deepEqual(panelDelegations(shown, (id) => latest[id], (id) => titles[id], () => true, any).map((i) => i.taskId), ['t4', 't2']);
  assert.deepEqual(panelDelegations(shown, () => undefined, () => 'x', () => false, any), []);
  assert.equal(panelDelegations(shown, (id) => latest[id], () => undefined, () => false, any, 1)[0].title, 'una tarea');
});

test('un encargo en marcha espera tu respuesta solo con una pregunta vinculada a él', () => {
  const work: Dispatch = { id: 'i1', task_id: 't1', bot_id: 'redactor', dispatched_by: 'coordi', attempt: 1, kind: 'work', state: 'running', started_at_ms: 1 };
  const pending = [
    { key: 'question:q1', kind: 'question', title: '¿Incluyo la lista?', bot_id: 'redactor', task_id: 't1', urgency: 'normal', created_at_ms: 1 },
    { key: 'question:q2', kind: 'question', title: '¿Reservo la sala?', bot_id: 'coordi', urgency: 'normal', created_at_ms: 1 },
    { key: 'bot_error:editor', kind: 'bot_error', title: 'Editor ha fallado', bot_id: 'editor', task_id: 't1', urgency: 'normal', created_at_ms: 1 },
    // Del mismo bot, pero de otro chat u otra tarea (o sin vínculo comprobado): no es la de t1.
    { key: 'question:otra', kind: 'question', title: '¿De otro encargo?', bot_id: 'redactor', task_id: 't9', urgency: 'normal', created_at_ms: 1 },
    { key: 'question:suelta', kind: 'approval', title: '¿Sin vínculo?', bot_id: 'redactor', urgency: 'normal', created_at_ms: 1 },
  ] satisfies AttentionItem[];
  const on = (bot_id: string, task_id: string, started_at_ms = 1) => ({ bot_id, task_id, started_at_ms });
  // Solo su pregunta vinculada a ese encargo; con dos, la primera de la bandeja.
  assert.equal(askingKey(pending, on('redactor', 't1')), 'question:q1');
  assert.equal(askingKey([pending[3], pending[4], { ...pending[0], key: 'question:q3' }, pending[0]], on('redactor', 't1')), 'question:q3');
  assert.equal(askingKey(pending, on('redactor', 't9')), 'question:otra');
  assert.equal(askingKey([pending[3], pending[4]], on('redactor', 't1')), undefined, 'por coincidir el bot no se atribuye');
  assert.equal(askingKey(pending, on('coordi', 't1')), undefined);
  assert.equal(askingKey(pending, on('editor', 't1')), undefined);
  assert.equal(askingKey([], on('redactor', 't1')), undefined);
  // Ya respondida desde aquí, aunque la bandeja aún la traiga: no se vuelve a ofrecer.
  assert.equal(askingKey(pending, on('redactor', 't1'), new Set(['question:q1'])), undefined);
  // Misma tarea encargada otra vez al mismo bot: la bandeja sin poner al día aún trae el vínculo
  // de la pregunta del intento anterior, que no es la de este.
  assert.equal(askingKey(pending, on('redactor', 't1', 50)), undefined, 'se atribuye la pregunta del intento anterior');
  assert.equal(askingKey([pending[0], { ...pending[0], key: 'question:nueva', created_at_ms: 60 }], on('redactor', 't1', 50)), 'question:nueva');
  // Vencida, no se ofrece aunque siga en la bandeja: pasa a la siguiente vigente.
  const late = [{ ...pending[0], expires_at_ms: 100 }, { ...pending[0], key: 'question:vigente', expires_at_ms: 300 }];
  assert.equal(askingKey(late, on('redactor', 't1'), new Set(), 200), 'question:vigente');
  assert.equal(askingKey(late, on('redactor', 't1'), new Set(), 50), 'question:q1');
  const first = (key: string | undefined, state: Dispatch['state'] = 'running') =>
    panelDelegations([work], () => ({ ...work, state }), () => 'Resumen', () => false, () => true, 3, () => key)[0];
  // La línea lleva la clave de la pregunta de su bot, no la de otro.
  assert.deepEqual(first('question:q1'), { taskId: 't1', botId: 'redactor', title: 'Resumen', need: 'answer', attentionKey: 'question:q1', dispatchId: 'i1' });
  // Contestada, vuelve a «trabaja»; terminado, el informe manda aunque quede otra pregunta suya.
  assert.deepEqual(first(undefined), { taskId: 't1', botId: 'redactor', title: 'Resumen', need: 'working' });
  assert.equal(first('question:q1', 'done')?.need, 'result');
  assert.equal(first('question:q1', 'done')?.attentionKey, undefined);
  assert.equal(first('question:q1', 'blocked')?.need, 'decision');
});

test('una tarea reasignada a otro bot no enseña su intento en un directo ajeno', () => {
  // Coordi → Redactor (intento 1) y luego Coordi → Editor (intento 2) de la misma tarea.
  const first: Dispatch = { id: 'a1', task_id: 't', bot_id: 'redactor', dispatched_by: 'coordi', attempt: 1,
    kind: 'work', state: 'cancelled', started_at_ms: 10, ended_at_ms: 15 };
  const titles = () => 'Resumen';
  for (const second of [
    { ...first, id: 'a2', bot_id: 'editor', attempt: 2, state: 'running', started_at_ms: 20, ended_at_ms: undefined },
    { ...first, id: 'a2', bot_id: 'editor', attempt: 2, state: 'done', started_at_ms: 20, ended_at_ms: 30 },
  ] satisfies Dispatch[]) {
    // Da igual que llegue por evento (en la lista del chat) o solo por lectura (en `workOf`).
    for (const known of [[first, second], [first]]) {
      const workOf = (id: string) => latestWorkDispatch(id, [first, second]);
      const rule = (direct?: string, general = false) => ({
        shown: chatDispatches(known, direct, 'coordi', general),
        inChat: (d: Dispatch) => chatDispatches([d], direct, 'coordi', general).length > 0,
      });
      const dm = rule('redactor');
      assert.deepEqual(panelDelegations(dm.shown, workOf, titles, () => false, dm.inChat), [],
        `el directo de Redactor enseña el intento ${second.state} de Editor`);
      const general = rule(undefined, true);
      assert.deepEqual(panelDelegations(general.shown, workOf, titles, () => false, general.inChat).map((i) => i.botId), ['editor'],
        'General, donde Coordi encargó los dos intentos, sí enseña el de Editor');
      // Directo de Editor: igual que su chat. Con la tarjeta de su intento (llegó el evento) lo
      // enseña; si solo se leyó y el chat no tiene tarjeta, tampoco el panel.
      const editor = rule('editor');
      assert.deepEqual(panelDelegations(editor.shown, workOf, titles, () => false, editor.inChat).map((i) => i.botId),
        known.includes(second) ? ['editor'] : [], `directo de Editor con ${known.length === 2 ? 'tarjeta' : 'solo lectura'}`);
    }
  }
});

test('«Ahora mismo» distingue sin conexión, error, carga y vacío y solo usa los encargos del chat', () => {
  const panel = readFileSync(new URL('../src/lib/RightPanel.svelte', import.meta.url), 'utf8');
  const activity = readFileSync(new URL('../src/lib/ActivityPanel.svelte', import.meta.url), 'utf8');
  assert.match(panel, /Conectando con omabotd…/);
  assert.match(panel, /Sin conexión con omabotd: la actividad vuelve al reconectar\./);
  assert.match(panel, /chatDispatches\(list, scope\.channel\.bot_id, store\.front\?\.id, store\.current === 'general'\)/);
  assert.match(panel, /ofThisChat\(store\.chatDispatches\)[\s\S]*\(d\) => ofThisChat\(\[d\]\)\.length > 0/);
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  const compact = activity.slice(activity.indexOf('{#if compactChannel}'), activity.indexOf('<div class="panel">'));
  for (const [key, wording] of [
    ['activity.botError', 'No se pudo leer la actividad de {name}.'],
    ['activity.retry', 'Reintentar'],
    ['activity.loading', 'Cargando actividad…'],
    ['activity.noTurns', '{name} no ha tenido turnos recientes en este canal.'],
  ]) {
    assert.ok(compact.includes(`t('${key}'`), key);
    assert.equal(es[key], wording);
  }
  assert.match(compact, /onclick=\{\(\) => retries\+\+\}>\{t\('activity\.retry'/);
  assert.doesNotMatch(panel + activity + JSON.stringify(es), /Sin datos de actividad/);
  // La lista compacta no repite mensajes del chat ni se pinta vacía.
  assert.match(activity, /\{:else if !milestones\.length\}[\s\S]*\{:else\}\s*<!--[^>]*-->\s*<ul class="recent"/);
  assert.doesNotMatch(activity.slice(activity.indexOf('{#if compactChannel}'), activity.indexOf('<div class="panel">')), /entry\.text|kind === 'message'/);
  // «Te necesita» dice el vacío una sola vez y sin una lista vacía.
  const inbox = readFileSync(new URL('../src/lib/InboxView.svelte', import.meta.url), 'utf8');
  assert.doesNotMatch(inbox, /Nada te necesita ahora mismo/);
  assert.match(inbox, /\{#if items\.length\}\s*<!--[^>]*-->\s*<ul class="list"/);
});

test('las dos superficies comparten el bloqueo de decisiones y las aprobaciones de grupo', async () => {
  const gate = new ActionGate();
  let release!: () => void;
  let calls = 0;
  const first = gate.run(['question:a', 'question:b'], () => {
    calls++;
    return new Promise<void>((resolve) => { release = resolve; });
  });
  await assert.rejects(gate.run(['question:b'], async () => { calls++; }), /ya está en curso/);
  assert.equal(calls, 1);
  release();
  await first;
  await gate.run(['question:b'], async () => { calls++; });
  assert.equal(calls, 2);
  await assert.rejects(gate.run(['merge:tarea'], async () => { throw Error('fallo'); }), /fallo/);
  assert.equal(await gate.run(['merge:tarea'], async () => 1), 1);
});

test('el interruptor exige compatibilidad y no sustituye la definición de la rutina', () => {
  const panel = readFileSync(new URL('../src/lib/PanelRoutines.svelte', import.meta.url), 'utf8');
  const api = readFileSync(new URL('../src/lib/api.ts', import.meta.url), 'utf8');
  assert.match(panel, /routine\.enabled \? 'Activa' : 'Inactiva'/);
  assert.match(panel, /capabilities\?\.includes\('set_routine_enabled'\)/);
  assert.match(panel, /\{#if canToggle\}\s*<button[^>]*role="switch"/);
  assert.match(panel, /await api\.setRoutineEnabled\(routine\.id, !routine\.enabled\)/);
  assert.doesNotMatch(panel, /api\.saveRoutine/);
  const toggle = api.match(/setRoutineEnabled: .*?\.routine\),/s)?.[0] ?? '';
  assert.match(toggle, /type: 'set_routine_enabled', id, enabled/);
  assert.doesNotMatch(toggle, /type: 'update_routine'/);
});

test('el panel se desmonta al plegarlo y sus pestañas siguen el orden de teclado', () => {
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(app, /<div[^>]*inert=\{overlay\}>\s*<Chat .*\/>\s*<\/div>\s*\{#if panelOpen\}\s*\{#await import\('\.\/lib\/RightPanel\.svelte'\)/);
  assert.match(app, /inert=\{overlay \|\| \(compact && !navigationOpen\)\} aria-hidden=\{compact && !navigationOpen\}>\s*<Sidebar\s+naming=\{[^\n]+\}\s+onNavigate=\{\(\) => \{ if \(compact\) void closeNavigation\(\); \}\}\s+onOpenPalette=\{\(\) => \{ if \(compact\) navigationOpen = false; \}\}\s+\/>/);
  assert.match(app, /class="main-content" inert=\{compact && navigationOpen\}/);
  assert.equal(tabFromKey('bot', 'ArrowRight'), 'attention');
  assert.equal(tabFromKey('attention', 'ArrowLeft'), 'bot');
  assert.equal(tabFromKey('attention', 'Home'), 'bot');
  assert.equal(tabFromKey('bot', 'End'), 'attention');
  assert.equal(tabFromKey('bot', 'Tab'), undefined);
});
