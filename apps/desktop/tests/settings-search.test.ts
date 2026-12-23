import assert from 'node:assert/strict';
import test from 'node:test';
import { hiddenMatches, highlight } from '../src/lib/settingsSearch.ts';

const hits = (text: string, query: string) => highlight(text, query).filter((part) => part.hit).map((part) => part.text);

test('el resaltado ignora tildes y mayúsculas y conserva el texto entero', () => {
  assert.deepEqual(hits('Bóveda', 'boveda'), ['Bóveda']);
  assert.deepEqual(hits('Compactación de contexto', 'CION'), ['ción']);
  assert.deepEqual(hits('Modelos auxiliares', 'auxiliares mod'), ['Mod', 'auxiliares']);
  assert.equal(highlight('Sesión «rara»', 'sion').map((part) => part.text).join(''), 'Sesión «rara»');
  assert.deepEqual(highlight('Uso', ''), [{ text: 'Uso', hit: false }]);
});

test('explica un resultado solo si lo que coincide no se ve en la fila', () => {
  const keywords = 'Nombre, Memoria, MEMORY.md, Skills';
  assert.deepEqual(hiddenMatches('memor', keywords, 'Redactor'), ['Memoria', 'MEMORY.md']);
  assert.deepEqual(hiddenMatches('redactor', keywords, 'Redactor'), []);
  assert.deepEqual(hiddenMatches('redactor skills', keywords, 'Redactor'), ['Skills']);
});
