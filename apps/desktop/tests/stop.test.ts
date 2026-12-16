// Parar (#358): resumen y «Esc dos veces». `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { describeStop, secondEsc, stopIsEmpty } from '../src/lib/stop.ts';

test('el resumen dice lo mismo que el daemon', () => {
  assert.equal(describeStop({ turn_ids: [] }), 'No había nada en marcha que parar.');
  assert.ok(stopIsEmpty({ turn_ids: [], kept: 2 }));
  assert.equal(
    describeStop({ turn_ids: ['a', 'b', 'c'], cascaded: 2, dropped: 1, kept: 2 }),
    'Parado: en cascada, 2 turnos de otros bots; 1 mensaje encargado descartado en cola; 2 mensajes tuyos en cola siguen.',
  );
  assert.equal(describeStop({ turn_ids: ['a'] }), 'Parado.');
  assert.equal(
    describeStop({ turn_ids: [], paused: true }),
    'No había nada en marcha que parar. Rutinas y rondas en pausa hasta que reanudes (/reanudar u omabot reanudar).',
  );
  assert.equal(
    describeStop({ turn_ids: ['a'], tasks: ['t'], permissions: 1 }),
    'Parado: 1 tarea parada (se puede retomar); 1 petición de permiso cerrada.',
  );
});

test('solo el segundo Esc seguido para', () => {
  assert.equal(secondEsc(null, 1000), false);
  assert.equal(secondEsc(1000, 1800), true);
  assert.equal(secondEsc(1000, 3000), false);
  assert.equal(secondEsc(2000, 1000), false);
});
