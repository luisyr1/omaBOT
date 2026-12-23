// Paleta Ctrl+K y atajos (#130), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  SHORTCUTS,
  fuzzyScore,
  globalKey,
  matchesLiterally,
  rank,
  wantsFullText,
  type PaletteItem,
} from '../src/lib/palette.ts';

const noop = () => {};
const item = (id: string, section: PaletteItem['section'], label: string, extra: Partial<PaletteItem> = {}): PaletteItem => ({
  id,
  section,
  label,
  run: noop,
  ...extra,
});

const key = (k: string, mods: Partial<{ ctrl: boolean; alt: boolean; shift: boolean; meta: boolean; code: string }> = {}) => ({
  key: k,
  code: mods.code,
  ctrlKey: !!mods.ctrl,
  metaKey: !!mods.meta,
  altKey: !!mods.alt,
  shiftKey: !!mods.shift,
});

test('fuzzy: sin tildes ni mayúsculas, y gana lo que mejor casa', () => {
  assert.equal(fuzzyScore('', 'Lo que sea'), 0);
  assert.ok(fuzzyScore('lumi', 'Lumi')! > fuzzyScore('lum', 'Lumi')!);
  assert.ok(fuzzyScore('lum', 'Lumi')! > fuzzyScore('lum', 'Columna')!);
  // Palabra que empieza por la consulta antes que «contiene».
  assert.ok(fuzzyScore('tar', 'Nueva tarea')! > fuzzyScore('tar', 'Guitarra')!);
  assert.ok(fuzzyScore('CANCION', 'Canción del día') !== null);
  assert.ok(fuzzyScore('ajustes', 'Ajustes del canal') !== null);
  // Letras en orden (iniciales): «nt» → «Nueva tarea».
  assert.ok(fuzzyScore('nt', 'Nueva tarea') !== null);
  assert.equal(fuzzyScore('zq', 'Nueva tarea'), null);
});

test('rank agrupa por sección, ordena y respeta el máximo por sección', () => {
  const items = [
    item('r1', 'routines', 'Triaje matinal'),
    item('b1', 'bots', 'Pixel', { hint: 'Programador' }),
    item('b2', 'bots', 'Lumi', { hint: 'Compañía' }),
    item('c1', 'channels', '#general'),
    item('a1', 'actions', 'Nueva tarea', { keywords: 'crear tarea' }),
    item('s1', 'settings', 'Modelos', { keywords: 'motores claude codex' }),
  ];
  // Sin consulta: todas, en el orden de las secciones y el de entrada.
  assert.deepEqual(rank(items, '').map((i) => i.id), ['b1', 'b2', 'c1', 'a1', 's1', 'r1']);
  // «pro» casa con la pista de Pixel (Programador); nada más.
  assert.deepEqual(rank(items, 'pro').map((i) => i.id), ['b1']);
  // Palabras clave.
  assert.deepEqual(rank(items, 'codex').map((i) => i.id), ['s1']);
  assert.deepEqual(rank(items, 'tarea').map((i) => i.id), ['a1']);
  // Máximo por sección.
  const many = Array.from({ length: 10 }, (_, i) => item(`b${i}`, 'bots', `Bot ${i}`));
  assert.equal(rank(many, 'bot', 4).length, 4);
  // El empujón (no leídos) sube a un bot sin consulta.
  const boosted = [item('x', 'bots', 'Alfa'), item('y', 'bots', 'Beta', { boost: 50 })];
  assert.deepEqual(rank(boosted, '').map((i) => i.id), ['y', 'x']);
});

test('las letras sueltas de las palabras clave no encuentran una acción', () => {
  const stop = item('stop', 'actions', 'Parar todo', {
    keywords: 'cancelar detener stop all todos turnos pausa',
    hint: 'Para todos los turnos en marcha y pausa lo programado; lo tuyo en cola se queda',
  });
  assert.deepEqual(rank([stop], 'piñones'), []);
  for (const query of ['par', 'parar', 'Parar todo', 'detener', 'pausa', 'partod']) {
    assert.deepEqual(rank([stop], query), [stop], query);
  }
  assert.equal(matchesLiterally('detener', stop), true);
  assert.equal(matchesLiterally('partod', stop), false);
});

test('cuándo se busca también en las conversaciones', () => {
  assert.equal(wantsFullText(''), false);
  assert.equal(wantsFullText('a'), false);
  assert.equal(wantsFullText('ca'), true);
  assert.equal(wantsFullText('"x"'), true);
  assert.equal(wantsFullText('""'), false);
});

test('atajos globales: Ctrl+K, Ctrl+1–9, Ctrl+/ y ?', () => {
  assert.deepEqual(globalKey(key('k', { ctrl: true }), true), { kind: 'palette' });
  assert.deepEqual(globalKey(key('K', { ctrl: true, shift: true }), false), { kind: 'palette' });
  assert.deepEqual(globalKey(key('1', { ctrl: true, code: 'Digit1' }), true), { kind: 'bot', index: 0 });
  assert.deepEqual(globalKey(key('9', { ctrl: true }), false), { kind: 'bot', index: 8 });
  assert.equal(globalKey(key('0', { ctrl: true, code: 'Digit0' }), false), null);
  // En la distribución española «/» va con Mayús.
  assert.deepEqual(globalKey(key('/', { ctrl: true, shift: true, code: 'Digit7' }), true), { kind: 'help' });
  assert.deepEqual(globalKey(key('?', {}), false), { kind: 'help' });
  // Escribiendo, «?» es texto.
  assert.equal(globalKey(key('?', {}), true), null);
  assert.deepEqual(globalKey(key('n', { alt: true }), true), { kind: 'inbox' });
  assert.equal(globalKey(key('k', {}), false), null);
  // Con Alt no es la paleta (Hyprland y el sistema usan esas combinaciones).
  assert.equal(globalKey(key('k', { ctrl: true, alt: true }), false), null);
  assert.ok(SHORTCUTS.some((s) => s.keys.startsWith('Ctrl+K')));
});

test('Ctrl+, abre Ajustes incluso al escribir y no captura la coma sola', () => {
  assert.deepEqual(globalKey(key(',', { ctrl: true }), true), { kind: 'settings' });
  assert.deepEqual(globalKey(key(',', { meta: true }), false), { kind: 'settings' });
  assert.equal(globalKey(key(','), true), null);
  assert.equal(globalKey(key(',', { ctrl: true, alt: true }), false), null);
  assert.equal(globalKey(key(',', { ctrl: true, shift: true }), false), null);
  assert.ok(SHORTCUTS.some((s) => s.keys === 'Ctrl+,'));
});
