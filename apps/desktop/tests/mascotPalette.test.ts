import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MATERIALS } from '../src/lib/mascot.ts';
import { paint } from '../src/lib/mascotArt.ts';
import { EYE_INK, MASCOT_COLORS, SKIN_BACKGROUNDS, blend, contrast, nearestColor } from '../src/lib/mascotPalette.ts';

test('16 colores distintos y con nombre', () => {
  assert.equal(MASCOT_COLORS.length, 16);
  assert.equal(new Set(MASCOT_COLORS.map((c) => c.hex)).size, 16);
  assert.equal(new Set(MASCOT_COLORS.map((c) => c.id)).size, 16);
  for (const c of MASCOT_COLORS) assert.match(c.hex, /^#[0-9a-f]{6}$/);
});

test('cada color pasa 3:1 sobre los fondos de las tres pieles', () => {
  const bgs = Object.values(SKIN_BACKGROUNDS).flat();
  assert.equal(bgs.length, 9);
  for (const c of MASCOT_COLORS) {
    for (const bg of bgs) {
      const r = contrast(c.hex, bg);
      assert.ok(r >= 3, `${c.id} sobre ${bg}: ${r.toFixed(2)}`);
    }
  }
});

test('los ojos de cada estilo pasan 3:1 sobre su relleno efectivo en las tres pieles', () => {
  for (const m of MATERIALS) {
    for (const c of MASCOT_COLORS) {
      const p = paint(m, c.hex);
      for (const bg of Object.values(SKIN_BACKGROUNDS).flat()) {
        const r = contrast(p.eye, blend(p.fill, bg, p.fillOpacity));
        assert.ok(r >= 3, `${m} ${c.id} sobre ${bg}: ${r.toFixed(2)}`);
      }
    }
  }
});

test('blend compone la opacidad sobre el fondo', () => {
  assert.equal(blend('#ffffff', '#000000', 0.5), '#808080');
  assert.equal(blend('#7aa2f7', '#1f2233', 1), '#7aa2f7');
  // El caso que encontró la revisión: al 35 % los ojos oscuros se quedaban en torno a 2,2:1.
  assert.ok(contrast(EYE_INK, blend('#7aa2f7', '#1f2233', 0.35)) < 2.3);
});

test('contraste WCAG de referencia', () => {
  assert.equal(Math.round(contrast('#ffffff', '#000000')), 21);
  assert.equal(contrast('#777777', '#777777'), 1);
});

test('un color guardado se pinta con el más cercano de la paleta', () => {
  assert.equal(nearestColor('#7aa2f7').id, 'azul');
  assert.equal(nearestColor('#ff0000').id, 'rojo');
  assert.equal(nearestColor('#ffffff').id, 'blanco');
  assert.equal(nearestColor('#9ece6b').id, 'verde');
  assert.equal(nearestColor('azul').id, 'azul');
});
