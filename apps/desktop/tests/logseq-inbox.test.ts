import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { cleanTaskText, createSelectionGate, groupTasks, readAfterSelection, recentlyClosed, staleDays, taskPriority, taskState } from '../src/lib/logseq-inbox.ts';
import { EMPTY_WORK_INBOX, ingestMessages, saveLocalDraft, visibleLocalThreads } from '../src/lib/work-inbox.ts';

const tasks = [
  { page: 'pages/Proyecto.md', line: 1, marker: 'TODO', text: 'Revisar [[informe]]' },
  { page: 'journals/2026_12_28.md', line: 2, marker: 'WAITING', text: 'Esperar respuesta' },
  { page: 'pages/Otra.md', line: 1, marker: 'DONE', text: 'Terminado' },
];

test('clasifica y busca por texto o página sin distinguir mayúsculas', () => {
  assert.equal(taskState(tasks[1]), 'waiting');
  assert.equal(taskState(tasks[2]), 'resolved');
  assert.equal(groupTasks(tasks, 'pending', 'INFORME', 'page')[0][1].length, 1);
  assert.equal(groupTasks(tasks, 'pending', 'proyecto', 'page')[0][0], 'Proyecto');
  assert.equal(groupTasks(tasks, 'pending', 'ausente', 'page').length, 0);
});

test('resueltos: últimos 30 días naturales o fecha de cierre desconocida', () => {
  const today = new Date(2026, 11, 28, 12);
  const resolved = tasks[2];
  assert.equal(recentlyClosed({ ...resolved, closed: '2026-11-29' }, today), true);
  assert.equal(recentlyClosed({ ...resolved, closed: '2026-11-28' }, today), false);
  assert.equal(recentlyClosed({ ...resolved, closed: '2026-12-29' }, today), false);
  assert.equal(recentlyClosed({ ...resolved, closed: '2026-02-30' }, today), false);
  assert.equal(recentlyClosed(resolved, today), false);
  assert.deepEqual(groupTasks([resolved], 'resolved', 'terminado', 'page'), [], 'sin fecha no se sabe si es reciente');
  assert.equal(recentlyClosed({ ...resolved, page: 'journals/2026_12_20.md' }, today), true, 'vale la fecha de la nota diaria');
});

test('agrupa por fecha de diario y limpia referencias de Logseq', () => {
  assert.equal(groupTasks(tasks, 'waiting', '', 'date')[0][0], '2026-12-28');
  assert.equal(groupTasks(tasks, 'pending', '', 'date')[0][0], 'Sin fecha');
  assert.equal(cleanTaskText('Ver [[proyecto]] #[[equipo]] ((01234567-89ab-cdef-0123-456789abcdef))'), 'Ver proyecto equipo');
});

test('mantiene visibles y localizables 63 tareas abiertas', () => {
  const many = Array.from({ length: 63 }, (_, index) => ({
    page: `pages/Proyecto${index % 3}.md`, line: index + 1, marker: 'TODO', text: `Tarea ${index + 1}`,
  }));
  const groups = groupTasks(many, 'pending', '', 'page');
  assert.equal(groups.length, 3);
  assert.equal(groups.reduce((sum, [, items]) => sum + items.length, 0), 63);
  assert.equal(groupTasks(many, 'pending', 'tarea 63', 'page')[0][1].length, 1);
});

test('conserva el borrador sin presentar el contenido de ejemplo', () => {
  const inbox = ingestMessages(EMPTY_WORK_INBOX, [{ id: 'demo-1', accountId: 'ejemplo', threadId: 'hilo', subject: 'Asunto de ejemplo', sender: 'ejemplo', receivedAt: 1, body: 'Mensaje de ejemplo', direction: 'incoming' }]);
  assert.equal(visibleLocalThreads(inbox).length, 0);
  const withDraft = saveLocalDraft(inbox, inbox.threads[0].key, 'Texto propio');
  const [shown] = visibleLocalThreads(withDraft);
  assert.equal(shown.subject, 'Borrador conservado');
  assert.deepEqual(shown.messageIds, []);
  assert.equal(shown.draft?.text, 'Texto propio');
  assert.equal(withDraft.threads[0].subject, 'Asunto de ejemplo');
});

test('una vista nueva espera la selección iniciada por la vista anterior', async () => {
  const gate = createSelectionGate<string>();
  let finish!: (value: string | null) => void;
  let calls = 0;
  const selecting = gate.start(() => { calls++; return new Promise(resolve => { finish = resolve; }); });
  await Promise.resolve();
  const remounted = gate.current();
  const duplicate = gate.start(async () => { calls++; return 'otra'; });
  finish('grafo elegido');
  assert.equal(await remounted, 'grafo elegido');
  assert.equal(await selecting, 'grafo elegido');
  assert.equal(await duplicate, 'grafo elegido');
  assert.equal(calls, 1);
  assert.equal(gate.current(), undefined);
  assert.equal(await gate.start(async () => null), null);
  await assert.rejects(gate.start(async () => { throw new Error('No se pudo elegir'); }), /No se pudo elegir/);
  assert.equal(gate.current(), undefined);
});

test('si falla la selección al remontar, recupera el grafo guardado y comunica el error', async () => {
  const gate = createSelectionGate<string>();
  let reject!: (reason: unknown) => void;
  const choosing = gate.start(() => new Promise((_resolve, fail) => { reject = fail; }));
  await Promise.resolve();
  const remounted = readAfterSelection(gate.current(), async () => 'grafo anterior');
  reject('Selección fallida');
  await assert.rejects(choosing);
  assert.deepEqual(await remounted, { value: 'grafo anterior', selectionError: 'Selección fallida' });
});

test('la espera por etiqueta, la prioridad y una carpeta atrasada', () => {
  const task = (text: string, marker = 'TODO') => ({ page: 'pages/P.md', line: 1, marker, text });
  assert.equal(taskState(task('Pedir precio #esperando')), 'waiting');
  assert.equal(taskState(task('Pedir precio #[[en-espera]].')), 'waiting');
  assert.equal(taskState(task('Leer #esperandoalgo')), 'pending');
  assert.equal(taskState(task('Hecho #esperando', 'DONE')), 'resolved');
  assert.equal(cleanTaskText('[#A] Pedir precio #esperando a [[Ana]]'), 'Pedir precio a Ana');
  assert.equal(cleanTaskText('Pedir precio #[[en-espera]] a [[Ana]]'), 'Pedir precio a Ana');
  assert.equal(taskPriority(task('[#A] Uno')), 'Alta');
  assert.equal(taskPriority(task('Uno')), undefined);
  const sorted = groupTasks([task('normal'), { ...task('[#B] media'), line: 2 }, { ...task('[#A] alta'), line: 3 }], 'pending', '', 'page');
  assert.deepEqual(sorted[0][1].map(({ line }) => line), [3, 2, 1]);
  const today = new Date(2026, 11, 28);
  assert.equal(staleDays('2026-10-26', today), 63);
  assert.equal(staleDays('2026-12-25', today), undefined);
  assert.equal(staleDays(undefined, today), undefined);
});
