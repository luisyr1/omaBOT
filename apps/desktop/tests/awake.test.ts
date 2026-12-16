// Indicador de «mantener despierto» (#412), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { awakeTooltip, holderText, showCoffee } from '../src/lib/awake.ts';
import type { KeepAwakeStatus } from '../src/lib/types.ts';

const names: Record<string, string> = { b1: 'Lumi', b2: 'Pixel' };
const nameOf = (id: string) => names[id];

test('la taza solo sale con el inhibidor tomado', () => {
  assert.equal(showCoffee(null), false);
  assert.equal(showCoffee({ mode: 'auto', holding: false }), false);
  assert.equal(showCoffee({ mode: 'off', holding: true }), false);
  assert.equal(showCoffee({ mode: 'auto', holding: true }), true);
  assert.equal(showCoffee({ mode: 'sleep', holding: true }), true);
});

test('cada trabajo dice de quién es', () => {
  assert.equal(holderText({ kind: 'turn', bot_id: 'b1' }, nameOf), 'Lumi (turno)');
  assert.equal(
    holderText({ kind: 'routine', bot_id: 'b2', detail: 'Parte diario' }, nameOf),
    'Pixel (rutina «Parte diario»)',
  );
  assert.equal(holderText({ kind: 'routine_soon' }, nameOf), 'rutina a punto de vencer');
  // Un bot que ya no está: sin nombre, solo qué.
  assert.equal(holderText({ kind: 'check', bot_id: 'zz' }, nameOf), 'controles');
});

test('el aviso junta lo repetido y explica la espera', () => {
  const busy: KeepAwakeStatus = {
    mode: 'auto',
    holding: true,
    holders: [
      { kind: 'turn', bot_id: 'b1' },
      { kind: 'turn', bot_id: 'b1' },
      { kind: 'check', bot_id: 'b2' },
    ],
  };
  assert.equal(
    awakeTooltip(busy, nameOf),
    'omaBOT mantiene despierto el equipo: no se suspende ni al cerrar la tapa.\nTrabajando: Lumi (turno) ×2, Pixel (controles).',
  );
  const idle: KeepAwakeStatus = { mode: 'sleep', holding: true, release_in_ms: 12_300 };
  assert.equal(
    awakeTooltip(idle, nameOf),
    'omaBOT mantiene despierto el equipo: no se suspende (cerrar la tapa sí suspende).\nYa no hay trabajo; lo suelta en 13 s.',
  );
});
