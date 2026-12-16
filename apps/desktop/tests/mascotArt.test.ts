import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  SHAPES,
  browPaths,
  expression,
  eyeScale,
  eyeShapes,
  frowns,
  gazeOffset,
  MOTION,
  paint,
  phase,
  roundedPolygon,
} from '../src/lib/mascotArt.ts';
import { EYES, KINDS, MATERIALS, normalizeShape } from '../src/lib/mascot.ts';
import { EYE_INK, MASCOT_COLORS } from '../src/lib/mascotPalette.ts';

/** Puntos (x, y) de un path: todos los números por pares. */
function coords(d: string): number[][] {
  const nums = (d.match(/-?\d+(\.\d+)?/g) ?? []).map(Number);
  const out: number[][] = [];
  for (let i = 0; i + 1 < nums.length; i += 2) out.push([nums[i], nums[i + 1]]);
  return out;
}

test('hay 16 formas, cerradas, dentro del lienzo y con los ojos dentro', () => {
  assert.equal(KINDS.length, 16);
  for (const k of KINDS) {
    const s = SHAPES[k];
    assert.match(s.d, /^M.*Z$/, k);
    const [ex, ey] = s.eye;
    assert.ok(ex - s.gap > 15 && ex + s.gap < 85 && ey > 20 && ey < 80, `${k}: ojos centrados`);
    // Los arcos llevan radios y banderas: solo se comprueban las formas sin arcos.
    if (!s.d.includes('A')) {
      for (const [x, y] of coords(s.d)) assert.ok(x >= 2 && x <= 98 && y >= 2 && y <= 98, `${k}: ${x},${y}`);
    }
  }
});

test('roundedPolygon suaviza cada esquina sin pasarse de media arista', () => {
  const d = roundedPolygon(
    [
      [0, 0],
      [10, 0],
      [10, 10],
      [0, 10],
    ],
    50,
  );
  assert.equal((d.match(/Q/g) ?? []).length, 4);
  assert.ok(d.startsWith('M0 5Q0 0 5 0'), d);
});

test('cada estilo pinta como en el diseño', () => {
  assert.deepEqual(MATERIALS, ['trazo', 'solido', 'mixto']);
  const c = '#7aa2f7';
  assert.deepEqual(paint('trazo', c), { fill: c, fillOpacity: 0.1, stroke: c, strokeWidth: 5, eye: c });
  assert.deepEqual(paint('solido', c), { fill: c, fillOpacity: 1, stroke: 'none', strokeWidth: 0, eye: EYE_INK });
  assert.deepEqual(paint('mixto', c), { fill: c, fillOpacity: 0.35, stroke: c, strokeWidth: 5, eye: c });
  // Mixto: ojos y contorno del color de la mascota y relleno al 35 %, en toda la paleta.
  for (const { id, hex } of MASCOT_COLORS) {
    const p = paint('mixto', hex);
    assert.equal(p.eye, hex, id);
    assert.equal(p.stroke, hex, id);
    assert.equal(p.fillOpacity, 0.35, id);
  }
});

test('ojos: pastillas de 6×13 con radio 3, uno solo y arcos contentos', () => {
  assert.equal(EYES.length, 5);
  const pills = eyeShapes('pastillas', [50, 50], 10);
  assert.deepEqual(pills, [
    { t: 'rect', x: 37, y: 43.5, w: 6, h: 13, r: 3 },
    { t: 'rect', x: 57, y: 43.5, w: 6, h: 13, r: 3 },
  ]);
  assert.equal(eyeShapes('uno', [50, 50], 10).length, 1);
  assert.equal(eyeShapes('puntos', [50, 50], 10)[0].t, 'circle');
  assert.ok(eyeShapes('contento', [50, 50], 10).every((e) => e.t === 'path'));
  assert.ok(eyeShapes('rendija', [50, 50], 10).every((e) => e.t === 'rect' && e.w > e.h));
  // A 16 px se agrandan para seguir leyéndose.
  assert.ok(eyeScale(16) > eyeScale(24) && eyeScale(40) === 1);
  const small = eyeShapes('pastillas', [50, 50], 10, eyeScale(16))[0];
  assert.ok(small.t === 'rect' && small.h > 13);
});

test('el estado manda en la expresión, y al pulsar cambia un momento', () => {
  assert.equal(expression('pastillas', 'idle'), 'pastillas');
  assert.equal(expression('pastillas', 'sleeping'), 'cerrados');
  assert.equal(expression('rendija', 'celebrating'), 'contento');
  assert.equal(expression('uno', 'waiting_approval'), 'redondos');
  assert.equal(expression('pastillas', 'idle', true), 'contento');
  assert.equal(expression('contento', 'idle', true), 'redondos');
  assert.ok(frowns('error') && !frowns('idle'));
  assert.equal(browPaths([50, 50], 10).length, 2);
  // Un movimiento por estado, el mismo para todas las formas.
  assert.equal(MOTION.idle, 'breathe');
  assert.equal(MOTION.working, 'work');
  assert.equal(MOTION.thinking, 'think');
  assert.equal(MOTION.sleeping, 'sleep');
});

test('el desfase de cada bot es estable y acotado', () => {
  assert.equal(phase(undefined), 0);
  assert.equal(phase(1234), phase(1234));
  assert.notEqual(phase(1), phase(2));
  for (const s of [0, 1, 996, 997, 2 ** 32 - 1, -5]) {
    const p = phase(s);
    assert.ok(p >= 0 && p < 5, `${s}: ${p}`);
  }
});

test('la mirada sigue al puntero cerca y se apaga lejos', () => {
  assert.deepEqual(gazeOffset(0, 0), [0, 0]);
  assert.deepEqual(gazeOffset(500, 0), [0, 0]);
  assert.deepEqual(gazeOffset(100, 0), [3.5, 0]);
  const [x, y] = gazeOffset(-60, -80);
  assert.ok(x < 0 && y < 0 && Math.abs(Math.hypot(x, y) - 3.5) < 0.1);
  const [fx] = gazeOffset(390, 0);
  assert.ok(fx > 0 && fx < 1, 'se apaga al acercarse al radio');
});

test('los valores de la familia anterior se leen como su equivalente', () => {
  assert.deepEqual(normalizeShape({ kind: 'pompon', material: 'felt' }), {
    kind: 'nube',
    material: 'solido',
    eyes: 'pastillas',
    gaze: 'frente',
  });
  const pairs: [string, string][] = [
    ['gota', 'gota'],
    ['bollito', 'alubia'],
    ['peluche', 'pastilla'],
    ['mochi', 'arco'],
    ['pixel', 'cuadrado'],
  ];
  for (const [old, now] of pairs) assert.equal(normalizeShape({ kind: old }).kind, now);
  assert.equal(normalizeShape({ material: 'gummy' }).material, 'mixto');
  assert.equal(normalizeShape({ material: 'flat' }).material, 'trazo');
  // El daemon manda en `kind` y `material` el equivalente antiguo: mandan `shape` y `style`.
  const wire = normalizeShape({ kind: 'pompon', material: 'flat', shape: 'flor', style: 'trazo' });
  assert.equal(wire.kind, 'flor');
  assert.equal(wire.material, 'trazo');
  // Lo desconocido cae en el aspecto base; lo nuevo se respeta.
  assert.deepEqual(normalizeShape({ kind: 'dragón', eyes: 'tres', gaze: 'arriba' }), {
    kind: 'nube',
    material: 'solido',
    eyes: 'pastillas',
    gaze: 'frente',
  });
  assert.deepEqual(normalizeShape({ kind: 'hoja', material: 'trazo', eyes: 'uno', gaze: 'lado' }), {
    kind: 'hoja',
    material: 'trazo',
    eyes: 'uno',
    gaze: 'lado',
  });
});
