import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  SHAPES,
  EYE_SIZES,
  eyePath,
  eyeScale,
  gazeOffset,
  MOTION,
  paint,
  roundedPolygon,
  topAt,
} from '../src/lib/mascotArt.ts';
import { ACCESSORIES, EYES, KINDS, MATERIALS, normalizeShape } from '../src/lib/mascot.ts';
import { EYE_INK, MASCOT_COLORS } from '../src/lib/mascotPalette.ts';
import { DETAIL_MIN, FACE_TRAIT_MIN, Painter, TRAIT_MIN, bodyMatrix, drawEyes, figure } from '../src/lib/mascotDraw.ts';
import { restPose } from '../src/lib/mascotRig.ts';
import { traitFor, traitParts, traitTop } from '../src/lib/mascotTraits.ts';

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

/** Alto y ancho de un path hecho solo de líneas. */
function box(d: string) {
  const pts = coords(d);
  const [xs, ys] = [pts.map((p) => p[0]), pts.map((p) => p[1])];
  return { w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys), top: Math.min(...ys), bottom: Math.max(...ys) };
}

test('ojos: cada uno con su forma, y el párpado los tapa por arriba sin borrarlos', () => {
  assert.equal(EYES.length, 5);
  const open = { ...EYE_SIZES.pastillas, lid: 0, slope: 0 };
  const pill = box(eyePath(50, 50, open));
  assert.ok(Math.abs(pill.h - EYE_SIZES.pastillas.h) < 0.1 && pill.h > pill.w);
  const slit = box(eyePath(50, 50, { ...EYE_SIZES.rendija, lid: 0, slope: 0 }));
  assert.ok(slit.w > slit.h);
  const half = box(eyePath(50, 50, { ...open, lid: 0.5 }));
  assert.ok(half.h < pill.h * 0.6 && Math.abs(half.bottom - pill.bottom) < 0.1, 'baja el párpado, no el ojo');
  for (const lid of [0, 0.5, 1]) assert.ok(box(eyePath(50, 50, { ...open, h: 0, lid })).h >= 2, 'cerrado queda una línea');
  // A 16 px se agrandan para seguir leyéndose.
  assert.ok(eyeScale(16) > eyeScale(24) && eyeScale(40) === 1);
});

test('cada estado se distingue en quieto, solo con ojos y postura', () => {
  const states = Object.keys(MOTION) as (keyof typeof MOTION)[];
  for (const eyes of EYES) {
    const f = figure({ kind: 'nube', material: 'solido', eyes, gaze: 'frente' }, 60);
    const seen = new Set(states.map((st) => JSON.stringify([bodyMatrix(f, restPose(st)), drawEyes(f, restPose(st)), restPose(st).ex])));
    assert.equal(seen.size, states.length, eyes);
    // Error y bloqueado llevan cejas; el reposo, no.
    assert.ok(drawEyes(f, restPose('error')).brows && drawEyes(f, restPose('blocked')).brows);
    assert.equal(drawEyes(f, restPose('idle')).brows, '');
  }
  assert.ok(restPose('error').browTilt > 0.5, 'frunce el ceño');
  // Un movimiento por estado, el mismo para todas las formas.
  assert.equal(MOTION.idle, 'breathe');
  assert.equal(MOTION.working, 'work');
  assert.equal(MOTION.thinking, 'think');
  assert.equal(MOTION.sleeping, 'sleep');
});

test('quien tiene un solo ojo lo conserva en todos los estados', () => {
  const f = figure({ kind: 'arco', material: 'solido', eyes: 'uno', gaze: 'frente' }, 60);
  for (const st of Object.keys(MOTION) as (keyof typeof MOTION)[]) {
    assert.equal((drawEyes(f, restPose(st)).eyes.match(/M/g) ?? []).length, 1, st);
  }
});

test('el rasgo sale de lo que lleva puesto o, si no se conoce, de su forma', () => {
  assert.equal(traitFor('nube', 'headset'), 'cascos');
  assert.equal(traitFor('nube', 'none'), traitFor('nube'));
  assert.equal(traitFor('nube', 'corona'), traitFor('nube'));
  for (const k of KINDS) {
    for (const a of ACCESSORIES) {
      const look = { kind: k, material: 'solido', eyes: 'pastillas', gaze: 'frente', accessory: a } as const;
      const trait = traitFor(k, a);
      const parts = traitParts(trait, k, SHAPES[k].eye, SHAPES[k].gap);
      assert.ok(parts.length > 0, `${k} ${a}`);
      for (const s of parts.flatMap((part) => part.strokes)) assert.doesNotMatch(s.d, /NaN|undefined/);
      // Encoge lo justo para que lo de arriba quepa en el lienzo (−8 a 108).
      const f = figure(look, 60);
      assert.ok(f.foot - (f.foot - traitTop(trait, k)) * f.fit >= -8, `${k} ${a}: cabe`);
      assert.ok(f.fit > 0.85, `${k} ${a}: no se queda enana`);
      // En pequeño sería una mancha.
      assert.equal(figure(look, TRAIT_MIN - 2).parts.length, 0);
    }
    assert.ok(topAt(SHAPES[k], 50) < SHAPES[k].eye[1] && SHAPES[k].foot > SHAPES[k].eye[1]);
  }
});

test('la pajarita cabe entera dentro del cuerpo en las 16 formas', () => {
  for (const k of KINDS) {
    const [bow] = traitParts('pajarita', k, SHAPES[k].eye, SHAPES[k].gap)[0].strokes;
    const reach = bow.width! / 2;
    const ys = [...bow.d.matchAll(/([LV])(?:-?[\d.]+ )?(-?[\d.]+)/g)].map((m) => Number(m[2]));
    assert.ok(Math.max(...ys) + reach <= SHAPES[k].foot - 1, `${k}: no se come el borde de abajo`);
  }
});

test('los cascos van por encima de la cara y no copian la silueta', () => {
  for (const k of KINDS) {
    const { eye, gap } = SHAPES[k];
    const strokes = traitParts('cascos', k, eye, gap)[0].strokes;
    assert.ok(strokes.every((s) => s.d !== SHAPES[k].d), `${k}: la diadema no es el contorno`);
    // Una sola curva: sale de una almohadilla, sube por encima de los ojos y las cejas, y baja.
    const [x0, y0, , y1, , y2, x3, y3] = strokes[0].d.match(/-?[\d.]+/g)!.map(Number);
    assert.equal((strokes[0].d.match(/[MCLQA]/g) ?? []).join(''), 'MC');
    const apex = (y0 + 3 * y1 + 3 * y2 + y3) / 8;
    assert.ok(apex < eye[1] - 24, `${k}: libra la cara`);
    // Las almohadillas quedan a los lados de los ojos, a su altura.
    assert.ok(x0 + 6 < eye[0] - gap - 4 && x3 - 6 > eye[0] + gap + 4, `${k}: no tapan los ojos`);
    assert.ok(Math.abs(y0 - eye[1]) <= 2);
  }
});

test('en pequeño, lo que lleva puesto pierde los detalles antes que la silueta', () => {
  const look = { kind: 'nube', material: 'solido', eyes: 'pastillas', gaze: 'frente', accessory: 'headset' } as const;
  const count = (size: number) => figure(look, size).parts.flatMap((part) => part.strokes).length;
  assert.ok(count(DETAIL_MIN) > count(DETAIL_MIN - 1));
  assert.ok(count(TRAIT_MIN) > 0);
  assert.equal(count(TRAIT_MIN - 1), 0);
  // Gafas y pajarita se confunden con los ojos: se van antes que cascos y gorro.
  for (const accessory of ['glasses', 'bow'] as const) {
    assert.equal(figure({ ...look, accessory }, FACE_TRAIT_MIN - 1).parts.length, 0);
    assert.ok(figure({ ...look, accessory }, FACE_TRAIT_MIN).parts.length > 0);
  }
});

test('repetir la misma postura no vuelve a escribir en el SVG', () => {
  let writes = 0;
  const el = () => ({ setAttribute: () => writes++ }) as unknown as Element;
  const f = figure({ kind: 'nube', material: 'solido', eyes: 'pastillas', gaze: 'frente' }, 60);
  const painter = new Painter({ body: el(), face: el(), eyes: el(), brows: el(), shadow: el(), parts: [el()] }, f);
  painter.paint(restPose('idle'));
  const first = writes;
  painter.paint(restPose('idle'));
  assert.equal(writes, first);
  painter.paint({ ...restPose('idle'), stretch: 0.05 });
  assert.ok(writes - first <= 3, 'solo el cuerpo y su sombra');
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
  // Lo que lleva puesto viaja con el aspecto; «nada» y lo desconocido no se apuntan.
  assert.equal(normalizeShape({ accessory: 'glasses' }).accessory, 'glasses');
  assert.ok(!('accessory' in normalizeShape({ accessory: 'none' })) && !('accessory' in normalizeShape({ accessory: 'corona' })));
});
