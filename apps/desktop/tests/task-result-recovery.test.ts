import assert from 'node:assert/strict';
import test from 'node:test';
import { latestWorkDispatch } from '../src/lib/tasks.ts';
import type { Dispatch } from '../src/lib/types.ts';

// Los tests de carreras son un modelo local; latestWorkDispatch sí es la unidad real importada.
async function simulateReadIfCurrent<T>(read: () => Promise<T>, current: () => boolean, apply: (value: T) => void) {
  let value: T;
  try { value = await read(); }
  catch (error) { if (!current()) return { kind: 'stale' as const }; throw error; }
  if (!current()) return { kind: 'stale' as const };
  apply(value);
  return { kind: 'applied' as const, value };
}

const dispatch = (id: string, attempt: number, state: Dispatch['state'], summary: string, task_id = 'tarea'): Dispatch => ({
  id, task_id, bot_id: 'redactor', attempt, state, summary, started_at_ms: attempt, ended_at_ms: null,
});

test('helper real: el resultado leído al reconectar prevalece sobre running obsoleto', () => {
  const staleEvent = dispatch('entrega-1', 1, 'running', '');
  const recovered = dispatch('entrega-1', 1, 'done', 'Informe recuperado');
  assert.equal(latestWorkDispatch('tarea', [staleEvent], [recovered]), recovered);
  assert.equal(latestWorkDispatch('tarea', [recovered], [staleEvent])?.summary, 'Informe recuperado');
});

test('helper real: elige el intento de trabajo más reciente y excluye revisiones', () => {
  const old = dispatch('anterior', 1, 'done', 'Informe anterior');
  const review = { ...dispatch('revision', 3, 'running', ''), kind: 'review' } as Dispatch;
  const latest = dispatch('nuevo', 2, 'blocked', 'Informe actual');
  assert.equal(latestWorkDispatch('tarea', [old, review, latest]), latest);
});

test('modelo Node de lectura: error/reintento y separación por tarea al cambiar de selección', async () => {
  let connection = 1;
  const reads: Record<string, 'loading' | 'error' | 'ready'> = { actas: 'loading' };
  const reports: Record<string, string> = {};
  await assert.rejects(simulateReadIfCurrent(async () => { throw new Error('corte simulado'); },
    () => connection === 1, () => { reads.actas = 'ready'; }), /corte simulado/);
  reads.actas = 'error';
  assert.equal(reads.actas, 'error');

  let finishActas!: (value: string) => void;
  const actasRetry = simulateReadIfCurrent(() => new Promise<string>(resolve => { finishActas = resolve; }),
    () => connection === 1, value => { reports.actas = value; reads.actas = 'ready'; });
  let selected = 'actas';
  let visibleRead: Promise<unknown> = actasRetry;
  reads.notas = 'loading';
  let finishNotas!: (value: string) => void;
  const notasRead = simulateReadIfCurrent(() => new Promise<string>(resolve => { finishNotas = resolve; }),
    () => connection === 1, value => { reports.notas = value; reads.notas = 'ready'; });
  selected = 'notas';
  visibleRead = notasRead;
  finishActas('Informe de actas');
  assert.deepEqual(await actasRetry, { kind: 'applied', value: 'Informe de actas' });
  assert.equal(reports[selected], undefined, 'la lectura tardía se guarda bajo su tarea y no sustituye la vista actual');
  assert.equal(visibleRead, notasRead);
  finishNotas('Informe de notas');
  assert.deepEqual(await visibleRead, { kind: 'applied', value: 'Informe de notas' });
  assert.equal(reports[selected], 'Informe de notas');

  assert.equal(reads.actas, 'ready');
  assert.equal(reads.notas, 'ready');
});

test('modelo Node de lectura: descarta un error tardío de la conexión anterior', async () => {
  let connection = 1;
  let finish!: (error: Error) => void;
  let state = 'loading';
  const revision = connection;
  const pending = simulateReadIfCurrent(() => new Promise<string>((_, reject) => { finish = reject; }),
    () => connection === revision, () => { state = 'ready'; });
  connection++;
  finish(new Error('fallo tardío del socket anterior'));
  assert.deepEqual(await pending, { kind: 'stale' });
  assert.equal(state, 'loading');
});
