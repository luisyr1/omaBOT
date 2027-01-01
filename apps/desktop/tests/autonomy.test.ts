import assert from 'node:assert/strict';
import { test } from 'node:test';
import { autonomy, untilLabel } from '../src/lib/autonomy.ts';
import { setTransport } from '../src/lib/transport.ts';

test('la hora se dice sin fecha si es hoy', () => {
  const at = (hour: number) => Date.UTC(2027, 0, 1, hour, 30);
  assert.equal(untilLabel(at(18), at(10), 'UTC'), 'hasta las 18:30');
  assert.equal(untilLabel(at(26), at(18), 'UTC'), 'hasta las 02:30 de mañana');
});

test('manda lo justo y ante la duda no dice que esté apagado', async () => {
  const calls: unknown[] = [];
  let answer: () => unknown = () => ({ state: 'off' });
  setTransport({
    listen: async () => () => {},
    invoke: async (cmd, args) => { calls.push([cmd, args]); return answer() as never; },
  });
  assert.deepEqual(await autonomy.get('b1'), { state: 'off' });
  answer = () => ({ state: 'on', until_ms: 5 });
  assert.deepEqual(await autonomy.on('b1', 'visto'), { state: 'on', until_ms: 5 });
  assert.deepEqual(calls, [
    ['bot_autonomy', { req: { type: 'get_autonomy', bot_id: 'b1' } }],
    ['bot_autonomy', { req: { type: 'set_autonomy', bot_id: 'b1', on: true, pass: 'visto' } }],
  ]);
  for (const [thrown, state] of [['unsupported', 'missing'], ['offline', 'unknown'], ['unknown', 'unknown'], [new Error('x'), 'unknown']] as const) {
    answer = () => { throw thrown; };
    assert.deepEqual(await autonomy.off('b1'), { state });
  }
  for (const odd of [undefined, {}, { state: 'del_futuro' }]) {
    answer = () => odd;
    assert.deepEqual(await autonomy.get('b1'), { state: 'unknown' });
  }
});
