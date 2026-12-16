import assert from 'node:assert/strict';
import { test } from 'node:test';

import { EYES, GAZES, KINDS, MATERIALS, normalizeShape } from '../src/lib/mascot.ts';
import { describeLook, mascotToSave, surprise, type EditedLook } from '../src/lib/mascotEdit.ts';
import { MASCOT_COLORS } from '../src/lib/mascotPalette.ts';

const base: EditedLook = { kind: 'gota', material: 'mixto', eyes: 'pastillas', gaze: 'frente', color: '#f5a9c8' };

test('«Sorpréndeme» da siempre un aspecto válido con otra forma y otro color', () => {
  const hexes = MASCOT_COLORS.map((c) => c.hex);
  const shapes = new Set<string>();
  const colors = new Set<string>();
  let now = base;
  // Un barrido de todo el rango del azar, incluidos los extremos.
  for (let i = 0; i < 400; i++) {
    const r = i === 0 ? 0 : i === 1 ? 1 - Number.EPSILON : (i * 0.618034) % 1;
    const next = surprise(now, () => r);
    assert.ok(KINDS.includes(next.kind) && MATERIALS.includes(next.material));
    assert.ok(EYES.includes(next.eyes) && GAZES.includes(next.gaze));
    assert.ok(hexes.includes(next.color));
    assert.notEqual(next.kind, now.kind);
    assert.notEqual(next.color, now.color);
    shapes.add(next.kind);
    colors.add(next.color);
    now = next;
  }
  assert.equal(shapes.size, 16, 'salen todas las formas');
  assert.equal(colors.size, 16, 'salen todos los colores');
});

test('con un color fuera de la paleta, «Sorpréndeme» tampoco repite el que se ve', () => {
  // Se pinta como el azul de la paleta.
  const now = { ...base, color: '#7aa2f0' };
  for (let i = 0; i < 16; i++) assert.notEqual(surprise(now, () => i / 16).color, '#7aa2f7');
});

test('el aspecto se describe en una línea', () => {
  assert.equal(
    describeLook({ kind: 'hoja', material: 'solido', eyes: 'uno', gaze: 'lado', color: '#9ece6a' }),
    'hoja, color verde, estilo sólido, ojos uno solo, mirada de lado',
  );
});

test('editar otra cosa no toca la mascota guardada', () => {
  // De la familia de #117, con accesorio y un color que no es de la paleta.
  const saved = { kind: 'pompon', material: 'fur', color: '#123456', accessory: 'bow' };
  const opened = { ...normalizeShape(saved), color: saved.color };
  // Va también la leída, por si el daemon no conoce `keep_mascot`.
  assert.deepEqual(mascotToSave(saved, opened, { ...opened }), { mascot: saved, keep_mascot: true });
  // Un bot sin mascota propia sigue sin ella.
  for (const none of [undefined, null]) {
    assert.deepEqual(mascotToSave(none, base, { ...base }), { mascot: undefined, keep_mascot: true });
  }
});

test('al cambiar un rasgo se conservan los demás, el color y el accesorio', () => {
  const saved = { kind: 'pompon', material: 'fur', color: '#123456', accessory: 'bow' };
  const opened = { ...normalizeShape(saved), color: saved.color };
  assert.deepEqual(mascotToSave(saved, opened, { ...opened, eyes: 'uno' }), {
    mascot: { kind: 'nube', material: 'solido', eyes: 'uno', gaze: 'frente', color: '#123456', accessory: 'bow' },
  });
  // Al crear no hay nada anterior: se guarda lo elegido, aunque no se haya tocado.
  assert.deepEqual(mascotToSave(undefined, undefined, base), { mascot: base });
});
