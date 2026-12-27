import assert from 'node:assert/strict';
import test from 'node:test';
import { orderNotices } from '../src/lib/notice-order.ts';

test('sitúa varios avisos antes de su respuesta sin perder páginas parciales', () => {
  const reply = { id: '01', bot_id: 'bot' };
  const first = { id: '02', bot_id: null, system: true, notice_for: '01' };
  const second = { id: '03', bot_id: null, system: true, notice_for: '01' };
  const old = { id: '00', bot_id: null, system: true };
  assert.deepEqual(orderNotices([old, second, first]), [old, second, first]);
  assert.deepEqual(orderNotices([old, reply, second, first]), [old, first, second, reply]);
  assert.deepEqual(orderNotices([old, first, second, reply]), [old, first, second, reply]);
});

test('no reordena referencias que no señalan a una respuesta de bot', () => {
  const a = { id: '01', bot_id: null, system: true, notice_for: '02' };
  const b = { id: '02', bot_id: null, system: true, notice_for: '01' };
  assert.deepEqual(orderNotices([a, b]), [a, b]);
});
