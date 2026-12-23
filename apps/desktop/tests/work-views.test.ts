import assert from 'node:assert/strict';
import test from 'node:test';
import { stackCards } from '../src/lib/draft-margin.ts';
import { flipPlan } from '../src/lib/work-motion.ts';
import { nextRunText, plainCron } from '../src/lib/routine-editor.ts';

test('los cron corrientes se dicen en palabras y los raros se dejan como están', () => {
  assert.equal(plainCron('15 7,19 * * *'), 'Cada día a las 07:15 y 19:15');
  assert.equal(plainCron('0 9 * * 1,3,5'), 'Cada lunes, miércoles y viernes a las 09:00');
  assert.equal(plainCron('0 9 * * 7'), 'Cada domingo a las 09:00');
  assert.equal(plainCron('30 8 1 * *', 'Atlantic/Canary'), 'El día 1 de cada mes a las 08:30 (hora de Canary)');
  assert.equal(plainCron('*/15 * * * *'), 'Cada 15 minutos');
  assert.equal(plainCron('0 */2 * * 1-5'), 'De lunes a viernes, cada 2 horas');
  // `*/7` no reparte la hora en partes iguales, y día del mes con día de la semana es «o», no «y».
  for (const odd of ['*/7 * * * *', '0 9 1 * 1', '0 9 * 1 *', '0 25 * * *', '61 9 * * *', '0 0 9 * * *', 'x']) assert.equal(plainCron(odd), undefined, odd);
});

test('la próxima ejecución se dice respecto a hoy, también al cambiar de mes', () => {
  const now = new Date(2026, 11, 30, 23, 50).getTime();
  assert.equal(nextRunText(new Date(2026, 11, 30, 23, 59).getTime(), now), 'Hoy a las 23:59');
  assert.equal(nextRunText(new Date(2026, 11, 31, 0, 5).getTime(), now), 'Mañana a las 00:05');
  assert.equal(nextRunText(new Date(2027, 0, 4, 9, 0).getTime(), now), 'El lunes a las 09:00');
  assert.equal(nextRunText(new Date(2027, 0, 20, 9, 0).getTime(), now), 'El 20 de enero a las 09:00');
});

test('las tarjetas del margen van junto a su texto y no se pisan', () => {
  const tops = stackCards([{ id: 2, target: 40, height: 50 }, { id: 1, target: 10, height: 60 }, { id: 3, target: 400, height: 50 }]);
  assert.deepEqual([tops.get(1), tops.get(2), tops.get(3)], [10, 80, 400]);
});

test('el plan de movimiento distingue irse, llegar, moverse y cambiar de orden', () => {
  const box = (top: number) => ({ left: 0, top, width: 10, height: 10 });
  const before = new Map([['a', box(0)], ['b', box(20)], ['c', box(40)]]);
  assert.deepEqual(flipPlan(before, new Map([['b', box(0)], ['c', box(20)]])),
    { moved: [{ key: 'b', dx: 0, dy: 20 }, { key: 'c', dx: 0, dy: 20 }], entered: [], left: ['a'], reordered: false });
  const arrival = flipPlan(before, new Map([['n', box(0)], ['a', box(20)], ['b', box(40)], ['c', box(60)]]));
  assert.deepEqual([arrival.entered, arrival.left, arrival.reordered], [['n'], [], false]);
  assert.equal(flipPlan(before, new Map([['b', box(0)], ['c', box(20)], ['a', box(40)]])).reordered, true);
});
