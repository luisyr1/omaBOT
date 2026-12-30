// Textos y cuentas de la vista «Uso» y del medidor de contexto (#38), sin interfaz.
// `npm run test:unit` (node --test con los tipos borrados).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { askedText, askedTurns, budgetHealth, contextMeter, costText, fmtTokens, fmtUsd, untilText } from '../src/lib/usage.ts';

test('formatea tokens y dólares como la CLI', () => {
  assert.equal(fmtTokens(830), '830');
  assert.equal(fmtTokens(3000), '3 k');
  assert.equal(fmtTokens(12_400), '12 k');
  assert.equal(fmtTokens(1_240_000), '1,2 M');
  assert.equal(fmtUsd(1_234_567), '1,23 $');
  assert.equal(fmtUsd(1_234), '0,0012 $');
});

test('nunca inventa un precio', () => {
  assert.equal(costText({ unpriced: 4 }), '—');
  assert.equal(costText({ cost_micros: 420_000, unpriced: 0 }), '0,42 $');
  assert.equal(costText({ cost_micros: 420_000, unpriced: 2 }), '0,42 $ + 2 sin precio');
});

test('la marca de ritmo dice si el gasto va por delante del tiempo', () => {
  assert.equal(budgetHealth({ used_fraction: 0.3, elapsed_fraction: 0.5 }), 'ok');
  assert.equal(budgetHealth({ used_fraction: 0.6, elapsed_fraction: 0.3 }), 'ahead');
  assert.equal(budgetHealth({ used_fraction: 0.85, elapsed_fraction: 0.9 }), 'warn');
  assert.equal(budgetHealth({ used_fraction: 1.2, elapsed_fraction: 0.4 }), 'over');
});

test('medidor de contexto solo con lo que informa el motor', () => {
  const base = {
    ts_ms: 0,
    bot_id: 'b',
    engine: 'claude',
    input_tokens: 1,
    output_tokens: 1,
    cache_read_tokens: 0,
    cache_write_tokens: 0,
  };
  assert.equal(contextMeter(null), null);
  assert.equal(contextMeter(base), null);
  assert.deepEqual(contextMeter({ ...base, context_tokens: 50_000, context_window: 200_000, model: 'm' }), {
    used: 50_000,
    window: 200_000,
    fraction: 0.25,
    model: 'm',
  });
  assert.equal(contextMeter({ ...base, context_tokens: 900 })?.fraction, null);
});

test('cuánto falta para un reinicio', () => {
  assert.equal(untilText(40 * 60000, 0), 'en 40 min');
  assert.equal(untilText(125 * 60000, 0), 'en 2 h 5 min');
  assert.equal(untilText(3 * 86_400_000, 0), 'en 3 días');
});

test('separa los turnos que pidió la persona de los automáticos y dice por qué (#1649)', () => {
  const origins = [
    { bot_id: 'coordi', origin: 'person' as const, turns: 3 },
    { bot_id: 'coordi', origin: 'system' as const, turns: 9 },
    { bot_id: 'coordi', origin: 'event' as const, turns: 2 },
    { bot_id: 'pixel', origin: 'bot' as const, turns: 1 },
  ];
  assert.equal(askedText(askedTurns(origins, 'coordi')!),
    '3 pedidos por ti · 11 automáticos (9 por avisos de omaBOT, 2 por novedades del servicio de proyectos)');
  assert.equal(askedText(askedTurns(origins, 'pixel')!), '0 pedidos por ti · 1 automático (1 por encargos de otros agentes)');
  assert.equal(askedTurns(origins)!.automatic, 12);
  // Un daemon anterior no lo manda: no se inventa un cero.
  assert.equal(askedTurns(undefined), null);
  assert.equal(askedTurns(origins, 'otro'), null);
});
