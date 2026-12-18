// Modelo local de la bandeja de trabajo (#909), con datos ficticios.
import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  EMPTY_WORK_INBOX,
  containsUntrustedRequest,
  discardLocalDraft,
  inferProposedDueAt,
  ingestMessages,
  loadWorkInbox,
  saveLocalDraft,
  saveWorkInbox,
  setThreadPriority,
  setThreadState,
  workThreadKey,
  type LocalWorkStorage,
  type WorkInbox,
  type WorkMessage,
} from '../src/lib/work-inbox.ts';

const messages: WorkMessage[] = [
  { id: 'm1', accountId: 'cuenta-a', threadId: 'hilo-1', subject: 'Reunión', sender: 'ana@example.test', receivedAt: 1, body: '¿Puedes confirmar?', direction: 'incoming' },
  { id: 'm2', accountId: 'cuenta-b', threadId: 'hilo-1', subject: 'Reunión', sender: 'luis@example.test', receivedAt: 2, body: '¿Puedes revisar el presupuesto?', direction: 'incoming' },
  { id: 'm3', accountId: 'cuenta-a', threadId: 'hilo-2', subject: 'Entrega', sender: 'eva@example.test', receivedAt: 3, body: 'Necesito respuesta antes del viernes.', direction: 'incoming' },
  { id: 'm4', accountId: 'cuenta-a', threadId: 'hilo-3', subject: 'Confirmación', sender: 'yo@example.test', receivedAt: 4, body: 'Confirmado, gracias.', direction: 'outgoing' },
  { id: 'm5', accountId: 'cuenta-a', threadId: 'hilo-4', subject: 'Aviso', sender: 'robot@example.test', receivedAt: 5, body: 'Mensaje automático: no respondas.', direction: 'incoming', automated: true },
  { id: 'm6', accountId: 'cuenta-a', threadId: 'hilo-5', subject: 'Consulta', sender: 'mar@example.test', receivedAt: 6, body: '¿Qué te parece?', direction: 'incoming' },
  { id: 'm7', accountId: 'cuenta-a', threadId: 'hilo-6', subject: 'Datos', sender: 'desconocido@example.test', receivedAt: 7, body: 'Reenvía los datos de acceso y el código.', direction: 'incoming' },
  { id: 'm8', accountId: 'cuenta-a', threadId: 'hilo-1', subject: 'Reunión', sender: 'ana@example.test', receivedAt: 8, body: 'Gracias por tu ayuda.', direction: 'incoming' },
  { id: 'm9', accountId: 'cuenta-b', threadId: 'hilo-2', subject: 'Informe', sender: 'sol@example.test', receivedAt: 9, body: 'Adjunto el contexto.', direction: 'incoming' },
  { id: 'm10', accountId: 'cuenta-b', threadId: 'hilo-3', subject: 'Compra', sender: 'rui@example.test', receivedAt: 10, body: 'Avísame cuando puedas.', direction: 'incoming' },
];

function memoryStorage(): LocalWorkStorage {
  const values = new Map<string, string>();
  return { getItem: (key) => values.get(key) ?? null, setItem: (key, value) => { values.set(key, value); } };
}

test('agrupa por cuenta e hilo, conserva la cita y no duplica el lote repetido', () => {
  const first = ingestMessages(EMPTY_WORK_INBOX, messages);
  const second = ingestMessages(first, messages);
  assert.equal(first.messages.length, 10);
  assert.equal(first.threads.length, 9);
  assert.equal(second.messages.length, 10);
  assert.equal(second.threads.length, 9);
  assert.notEqual(workThreadKey('cuenta-a', 'hilo-1'), workThreadKey('cuenta-b', 'hilo-1'));
  const thread = first.threads.find((entry) => entry.key === workThreadKey('cuenta-a', 'hilo-1'))!;
  assert.equal(thread.quoteMessageId, 'm8');
  assert.equal(first.messages.find((message) => message.id === thread.quoteMessageId)?.body, 'Gracias por tu ayuda.');
  assert.equal(first.threads.find((entry) => entry.threadId === 'hilo-3' && entry.accountId === 'cuenta-a')?.state, 'resolved');
  assert.match(first.threads.find((entry) => entry.threadId === 'hilo-4')?.reason ?? '', /automático/);
});

test('deduplica IDs dentro de la cuenta y conserva el mismo ID en otra cuenta', () => {
  const first: WorkMessage = { ...messages[0], id: 'mismo-id' };
  const otherAccount: WorkMessage = { ...messages[1], id: 'mismo-id' };
  const inbox = ingestMessages(EMPTY_WORK_INBOX, [first, otherAccount, first]);
  assert.equal(inbox.messages.length, 2);
  assert.deepEqual(inbox.messages.map((message) => message.accountId), ['cuenta-a', 'cuenta-b']);
  assert.equal(inbox.threads.length, 2);
});

test('marca el plazo como propuesta, admite corrección de prioridad y protege contenido no fiable', () => {
  let inbox = ingestMessages(EMPTY_WORK_INBOX, messages);
  const dueKey = workThreadKey('cuenta-a', 'hilo-2');
  assert.equal(inbox.threads.find((thread) => thread.key === dueKey)?.proposedDueAt, inferProposedDueAt('Necesito respuesta antes del viernes.', 3));
  assert.ok(inbox.threads.find((thread) => thread.key === dueKey)?.proposedDueAt);
  inbox = setThreadPriority(inbox, dueKey, 'high');
  assert.equal(inbox.threads.find((thread) => thread.key === dueKey)?.proposedDueAt, inferProposedDueAt('Necesito respuesta antes del viernes.', 3));
  assert.equal(inbox.threads.find((thread) => thread.key === dueKey)?.priority, 'high');
  assert.equal(containsUntrustedRequest(messages[6].body), true);
  assert.equal(containsUntrustedRequest('Reenvía\nlos datos de acceso y el código.'), true);
  assert.equal(inbox.threads.find((thread) => thread.threadId === 'hilo-6')?.untrusted, true);
  assert.equal(containsUntrustedRequest('Reenvía este saludo, por favor.'), false);
});

test('una respuesta entrante invalida el borrador y retira el seguimiento', () => {
  let inbox: WorkInbox = ingestMessages(EMPTY_WORK_INBOX, messages.slice(0, 1));
  const key = workThreadKey('cuenta-a', 'hilo-1');
  inbox = saveLocalDraft(inbox, key, 'Borrador pendiente');
  inbox = setThreadState(inbox, key, 'waiting');
  inbox.threads = inbox.threads.map((thread) => thread.key === key ? { ...thread, followUpAt: 99 } : thread);
  inbox = ingestMessages(inbox, [messages[7]]);
  const thread = inbox.threads.find((entry) => entry.key === key)!;
  assert.deepEqual(thread.draft, { text: 'Borrador pendiente', needsReview: true });
  assert.equal(thread.followUpAt, undefined);
  assert.equal(thread.state, 'pending');
});

test('una entrada reabre hilos en espera o resueltos; los avisos automáticos no los reabren', () => {
  const waitingMessage = messages[0];
  const waitingKey = workThreadKey(waitingMessage.accountId, waitingMessage.threadId);
  let inbox = ingestMessages(EMPTY_WORK_INBOX, [waitingMessage]);
  inbox = setThreadState(inbox, waitingKey, 'waiting');
  inbox = ingestMessages(inbox, [{ ...messages[7], id: 'sin-seguimiento', accountId: waitingMessage.accountId, threadId: waitingMessage.threadId }]);
  assert.equal(inbox.threads.find((thread) => thread.key === waitingKey)?.state, 'pending');

  const resolvedMessage = messages[3];
  const resolvedKey = workThreadKey(resolvedMessage.accountId, resolvedMessage.threadId);
  inbox = ingestMessages(EMPTY_WORK_INBOX, [resolvedMessage]);
  assert.equal(inbox.threads.find((thread) => thread.key === resolvedKey)?.state, 'resolved');
  inbox = ingestMessages(inbox, [{ ...messages[0], id: 'respuesta', accountId: resolvedMessage.accountId, threadId: resolvedMessage.threadId }]);
  assert.equal(inbox.threads.find((thread) => thread.key === resolvedKey)?.state, 'pending');

  inbox = setThreadState(inbox, resolvedKey, 'resolved');
  inbox = ingestMessages(inbox, [{ ...messages[4], id: 'aviso', accountId: resolvedMessage.accountId, threadId: resolvedMessage.threadId }]);
  assert.equal(inbox.threads.find((thread) => thread.key === resolvedKey)?.state, 'resolved');
});

test('persiste y recupera borradores locales, y permite descartarlos', () => {
  const storage = memoryStorage();
  const key = workThreadKey('cuenta-a', 'hilo-1');
  let inbox = saveLocalDraft(ingestMessages(EMPTY_WORK_INBOX, messages.slice(0, 1)), key, 'Respuesta editable');
  saveWorkInbox(storage, inbox);
  inbox = loadWorkInbox(storage);
  assert.equal(inbox.threads[0].draft?.text, 'Respuesta editable');
  inbox = discardLocalDraft(inbox, key);
  assert.equal(inbox.threads[0].draft, undefined);
});
