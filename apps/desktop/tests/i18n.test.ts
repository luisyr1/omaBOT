import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { detectLanguage, formatMessage, translate } from '../src/lib/i18n-core.ts';

const spanish = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8')) as Record<string, string>;
const english = JSON.parse(readFileSync(new URL('../src/locales/en.json', import.meta.url), 'utf8')) as Record<string, string>;

test('los diccionarios de traducción contienen las mismas claves', () => {
  assert.deepEqual(Object.keys(english).sort(), Object.keys(spanish).sort());
});

test('detecta inglés y usa español para otros idiomas del sistema', () => {
  assert.equal(detectLanguage('en-GB'), 'en');
  assert.equal(detectLanguage('es-ES'), 'es');
  assert.equal(detectLanguage(undefined), 'es');
});

test('traduce mensajes y sustituye parámetros', () => {
  assert.equal(translate('appearance.title', 'en'), 'Appearance');
  assert.equal(translate('language.label', 'en'), 'Interface language');
  assert.equal(formatMessage('Hola, {name}. Tienes {count} avisos.', { name: 'Ada', count: 2 }), 'Hola, Ada. Tienes 2 avisos.');
});
