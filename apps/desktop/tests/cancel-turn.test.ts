// Cancelar el turno de un bot (#86): botón en el mensaje que sigue llegando y en la tarjeta
// del bot; el mensaje acaba marcado como cancelado. `npm run test:unit`.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const chat = readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
const api = readFileSync(new URL('../src/lib/api.ts', import.meta.url), 'utf8');
const store = readFileSync(new URL('../src/lib/store.svelte.ts', import.meta.url), 'utf8');

test('la API manda cancel_turn con las dos formas del protocolo', () => {
  assert.match(api, /cancelTurn: async \(target: \{ bot_id\?: string; turn_id\?: string \}\)/);
  assert.match(api, /type: 'cancel_turn', \.\.\.target/);
});

test('el mensaje que sigue llegando cancela su turno por id', () => {
  // El botón solo aparece mientras el mensaje llega: al cancelarse, desaparece.
  const block = /\{#if m\.streaming && bot\}([\s\S]*?)\{\/if\}/.exec(chat)?.[1] ?? '';
  assert.ok(block, 'falta el botón de cancelar en el mensaje');
  assert.match(block, /onclick=\{\(\) => void cancelMessageTurn\(m\)\}/);
  // El id del mensaje es el del turno (su `reply_id`): se cancela ese turno, no todos.
  const handler = /async function cancelMessageTurn\(m: UiMessage\) \{([\s\S]*?)\n  \}/.exec(chat)?.[1] ?? '';
  assert.match(handler, /api\.cancelTurn\(\{ turn_id: m\.id \}\)/);
  // Sale una vez aunque se pulse dos veces, y sin conexión no sale.
  assert.match(handler, /if \(!store\.connected \|\| cancelling\[m\.id\]\) return;/);
});

test('la cabecera cancela solo el turno en curso, no la cola', () => {
  // Solo en la vista del bot (cabecera-tarjeta), mientras está ocupado y con un turno que escribe.
  const block = /\{#if isCoordView && coord && isBusy\(coord\) && activeTurn\}([\s\S]*?)\{\/if\}/.exec(chat)?.[1] ?? '';
  assert.ok(block, 'falta el botón de cancelar en la tarjeta del bot');
  assert.match(block, /onclick=\{\(\) => void cancelBotTurn\(\)\}/);
  // Cancela por id de turno: `bot_id` cancelaría también los mensajes en cola de la persona.
  const handler = /async function cancelBotTurn\(\) \{([\s\S]*?)\n  \}/.exec(chat)?.[1] ?? '';
  assert.match(handler, /api\.cancelTurn\(\{ turn_id: activeTurn\.id \}\)/);
  assert.doesNotMatch(handler, /bot_id/);
  assert.match(handler, /if \(!store\.connected \|\| !activeTurn \|\| cancellingBot\) return;/);
});

test('el turno cancelado deja el mensaje marcado como cancelado', () => {
  // Criterio de aceptación: al cancelarse, la burbuja se queda «cancelada».
  const caseBlock = /case 'turn_cancelled': \{([\s\S]*?)break;/.exec(store)?.[1] ?? '';
  assert.ok(caseBlock, 'falta el caso turn_cancelled en la tienda');
  assert.match(caseBlock, /m\.streaming = false;/);
  assert.match(caseBlock, /m\.error = 'cancelado';/);
});