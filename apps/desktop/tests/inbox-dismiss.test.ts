// Descarte y limpieza de avisos en «Te necesita» (#1193, corte 2): qué es informativo, el recuento
// de «Limpiar avisos (N)» y la detección de un omabotd anterior. Las acciones de la interfaz (botones,
// foco, Deshacer) están en `inbox-dismiss.browser.ts`.
// `npm run test:unit` (node --test con los tipos borrados).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  UNSUPPORTED_CLEAR,
  UNSUPPORTED_DISMISS,
  UNSUPPORTED_RESTORE,
  clearableCount,
  isInformative,
  isUnsupportedRequest,
} from '../src/lib/inbox.ts';

const item = (kind: string, key = `${kind}:x`) => ({ kind, key, title: `Aviso ${kind}` });

test('son informativos los avisos que el daemon deja descartar', () => {
  for (const kind of ['bot_error', 'task_failed', 'blocked', 'signed_out', 'routine_failing', 'disk_low', 'gateway_delivery']) {
    assert.equal(isInformative(item(kind)), true, kind);
  }
});

test('nunca son informativos preguntas, aprobaciones, PR listos, propuestas, sugerencias, borradores ni tipos desconocidos', () => {
  for (const kind of ['question', 'approval', 'pr_ready', 'proposal', 'suggestion', 'draft', 'other', 'secret_request']) {
    assert.equal(isInformative(item(kind)), false, kind);
  }
});

test('«Limpiar avisos (N)» cuenta solo los informativos de la bandeja', () => {
  const bandeja = [
    item('approval'),
    item('task_failed', 'task_failed:t:1:1'),
    item('pr_ready', 'pr_ready:t:abc1234'),
    item('question'),
    item('bot_error'),
    item('proposal'),
    item('suggestion'),
    item('draft'),
    item('disk_low'),
  ];
  assert.equal(clearableCount(bandeja), 3);
});

test('sin avisos informativos la cuenta es cero, así que el botón no aparece', () => {
  assert.equal(clearableCount([]), 0);
  assert.equal(clearableCount([item('pr_ready'), item('question'), item('approval')]), 0);
});

test('un daemon anterior que no conoce la petición se reconoce, con el texto que devuelve el motor', () => {
  for (const message of [
    'unknown request `clear_attention`',
    'unknown variant `clear_attention`, expected one of ...',
    'unsupported request: restore_attention',
    'not supported by this daemon',
    'no compatible request for dismiss_attention',
  ]) {
    assert.equal(isUnsupportedRequest(new Error(message)), true, message);
  }
});

test('otros fallos no se toman por daemon anterior: el aviso se queda y se muestra el error', () => {
  for (const message of [
    'Error: Fallo ficticio',
    'No se pudo: la clave no identifica un aviso informativo descartable',
    'ese aviso informativo ya no está en la bandeja',
    'Sin conexión con omabotd',
  ]) {
    assert.equal(isUnsupportedRequest(new Error(message)), false, message);
  }
});

test('los textos de daemon anterior dicen qué pasa con el aviso y cómo seguir', () => {
  for (const text of [UNSUPPORTED_DISMISS, UNSUPPORTED_CLEAR, UNSUPPORTED_RESTORE]) {
    assert.match(text, /omaBOT/);
    assert.match(text, /Actualiza/);
  }
  assert.match(UNSUPPORTED_DISMISS, /sigue en la bandeja/);
  assert.match(UNSUPPORTED_CLEAR, /siguen en la bandeja/);
});
