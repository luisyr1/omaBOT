import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { SECRET_OFFLINE, SECRET_TOO_SHORT, secretFailure, secretTooShort } from '../src/lib/secret-entry.ts';

const VALUE = 'valor-ficticio-de-prueba';

test('el aviso de un secreto que falla nunca cita el motivo, aunque traiga el valor', () => {
  for (const reason of [
    `no se pudo escribir «${VALUE}»`,
    new Error(`el llavero rechazó ${VALUE}`),
    `sin conexión con omabotd: ${VALUE}`,
    `esa petición de secreto ya no está pendiente (${VALUE})`,
    `Coordi ya tiene 20 secretos: ${VALUE}`,
    `el secreto no puede pasar de 8 KiB: ${VALUE}`,
    { toString: () => VALUE },
  ]) {
    for (const connected of [true, false]) {
      const text = secretFailure(reason, connected);
      assert.ok(text.length > 20);
      // Ni entero ni a trozos: el texto es fijo.
      for (let i = 0; i + 8 <= VALUE.length; i++) assert.ok(!text.includes(VALUE.slice(i, i + 8)), text);
    }
  }
});

test('cada fallo dice qué ha pasado y si se puede reintentar', () => {
  assert.match(secretFailure('el llavero está bloqueado', true), /desbloqueado y vuelve a intentarlo/);
  assert.match(secretFailure('omabotd no responde', true), /no se sabe si llegó/);
  assert.match(secretFailure('cualquier otra cosa', false), /no se sabe si llegó/);
  assert.match(secretFailure('esa petición de secreto ya no está pendiente', true), /se respondió o caducó/);
  assert.match(secretFailure(new Error('Esta acción ya está en curso.'), true), /otra parte de la ventana/);
  assert.match(secretFailure('Coordi ya tiene 20 secretos: revoca alguno antes', true), /máximo de secretos/);
  assert.match(secretFailure('fallo desconocido', true), /sigue pendiente; puedes volver a intentarlo/);
  assert.match(SECRET_OFFLINE, /no se ha enviado nada/);
});

test('el mínimo cuenta caracteres Unicode sin los espacios de los extremos, como el daemon', () => {
  assert.equal(secretTooShort('  1234567  '), true);
  assert.equal(secretTooShort('12345678'), false);
  assert.equal(secretTooShort('🔑🔑🔑🔑'), true);
  assert.match(SECRET_TOO_SHORT, /8 caracteres/);
});

test('el campo del secreto y la respuesta conservan el foco y el secreto no pasa por el aviso del chat', () => {
  const read = (name: string) => readFileSync(new URL(`../src/lib/${name}`, import.meta.url), 'utf8');
  const field = read('SecretField.svelte');
  assert.match(field, /type="password"/);
  assert.match(field, /readonly=\{unavailable\}/);
  assert.doesNotMatch(field, /\sdisabled=|store\.notice|\$\{err\}/);
  for (const name of ['QuestionCard.svelte', 'InboxView.svelte']) {
    const input = /<input(?:(?!\/>)[\s\S])*?aria-label="Respuesta"[\s\S]*?\/>/.exec(read(name))?.[0] ?? '';
    assert.match(input, /readonly=/, name);
    assert.doesNotMatch(input, /\sdisabled=/, name);
  }
});
