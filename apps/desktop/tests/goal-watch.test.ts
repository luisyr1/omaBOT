import assert from 'node:assert/strict';
import test from 'node:test';
import type { TaskGoal } from '../src/lib/types.ts';
import { watchGoal } from '../src/lib/goal-watch.ts';

test('el panel visible detecta objetivos de otro cliente sin cambios de tarea', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const goal: TaskGoal = {
    spec: { objective: 'Probar', criteria: 'Correcto', max_iterations: 2, timeout_s: 30, max_cost_micros: 10 },
    bot_id: 'bot', state: 'running', iteration: 1, started_at_ms: 1, cost_micros: 0,
    verdict: null, verdict_reason: null, reason: '',
  };
  const states: (TaskGoal | null)[] = [null, goal, { ...goal, state: 'done' }, { ...goal, started_at_ms: 2 }];
  const seen: string[] = [];
  let reads = 0;
  const stop = watchGoal(async () => states[reads++], goal => seen.push(goal?.state ?? 'empty'), assert.fail);
  await Promise.resolve();
  for (let i = 0; i < 3; i++) {
    t.mock.timers.tick(2500);
    await Promise.resolve();
  }
  assert.deepEqual(seen, ['empty', 'running', 'done', 'running']);
  stop();
  t.mock.timers.tick(60_000);
  assert.equal(reads, 4);
});

test('ocultar el panel durante una consulta descarta el resultado y detiene el reloj', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pending = Promise.withResolvers<null>();
  let reads = 0;
  let updates = 0;
  const stop = watchGoal(() => { reads++; return pending.promise; }, () => { updates++; }, assert.fail);
  t.mock.timers.tick(60_000);
  stop();
  pending.resolve(null);
  await Promise.resolve();
  t.mock.timers.tick(60_000);
  assert.deepEqual([reads, updates], [1, 0]);
});
