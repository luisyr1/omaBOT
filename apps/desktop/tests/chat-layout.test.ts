import assert from 'node:assert/strict';
import test from 'node:test';
import {
  activeDispatchId, channelWaiting, chatDispatches, chatRows, directRecipient, followsChatEnd, mentionParts, orientAction, presentSystemNotice,
  ChatReplySnapshots, missingActiveReplies, questionRoute, rememberChatDispatch, reviewNotice, shouldFollowChatEnd,
} from '../src/lib/chat-layout.ts';
import { systemNotice } from '../src/lib/chat.ts';
import { renderMarkdown } from '../src/lib/markdown.ts';
import type { Dispatch } from '../src/lib/types.ts';

test('#general distingue el directo al principal de la publicación de grupo', () => {
  const post = { bot_id: 'pixel', text: 'Consulta directa' };
  assert.equal(directRecipient({ ...post, recipient_bot_id: 'coordi' }), 'coordi');
  assert.equal(directRecipient(post), undefined);
  assert.equal(directRecipient(post, 'coordi'), 'coordi');
  assert.equal(directRecipient(post, 'pixel'), undefined);
});

test('avisos idénticos conservan la pregunta y ambos bots sin consultar las pendientes', () => {
  const text = '¿Seguimos?';
  const recipientId = crypto.randomUUID();
  for (const senderId of [crypto.randomUUID(), crypto.randomUUID()]) {
    const questionId = crypto.randomUUID();
    const notice = `[omabot:question ${questionId} ${senderId} ${recipientId}]\n${text}`;
    assert.deepEqual(questionRoute(notice), { questionId, senderId, recipientId, text });
    assert.equal(questionRoute('Otro aviso\n' + notice), undefined);
  }
  assert.equal(questionRoute(text), undefined);
});

test('la barra separa canales, ignora una conexión nueva y excluye bots borrados', () => {
  const first = { id: 'turno', channel_id: 'a', bot_id: 'bot', streaming: true };
  const stale = { ...first, streaming: false };
  const queue = [{ channel_id: 'a', bot_id: 'borrado' }, { channel_id: 'b', bot_id: 'bot' }];
  const empty = { visible: false, replies: [], queued: 0 };
  assert.deepEqual(channelWaiting(true, 'a', ['bot'], [first], queue),
    { visible: true, replies: [{ id: 'turno', botId: 'bot' }], queued: 0 });
  assert.deepEqual(channelWaiting(true, 'b', ['bot'], [first], queue),
    { visible: true, replies: [], queued: 1 });
  assert.deepEqual(channelWaiting(false, 'a', ['bot'], [first], queue), empty);
  assert.deepEqual(channelWaiting(true, 'a', ['bot'], [stale], queue), empty);
  assert.deepEqual(channelWaiting(true, 'a', [], [first], queue), empty);
});

test('Orientar enfoca sin texto y no envía dos veces ni con adjuntos', () => {
  assert.equal(orientAction(true, false, false, false), 'focus');
  assert.equal(orientAction(true, false, true, false), 'send');
  assert.equal(orientAction(true, true, true, false), null);
  assert.equal(orientAction(true, false, true, true), null);
  assert.equal(orientAction(false, false, true, false), null);
});

test('el historial de reconexión recupera una respuesta sin deltas y un final concurrente prevalece', () => {
  const tracker = new ChatReplySnapshots();
  const old = tracker.begin('a');
  tracker.clear();
  const ticket = tracker.begin('a');
  assert.equal(tracker.finish('a', old), false);
  const running = { bot_id: 'bot', turn_id: 'vivo' };
  tracker.ended('acabado');
  assert.equal(tracker.finish('a', ticket), true);
  const restored = missingActiveReplies([
    running, { bot_id: 'bot', turn_id: 'acabado' }, { bot_id: 'bot', turn_id: 'persistido' },
  ], ticket, [{ id: 'persistido' }]);
  assert.deepEqual(restored, [running]);
  const messages = restored.map((reply) => ({
    id: reply.turn_id, bot_id: reply.bot_id, channel_id: 'a', streaming: true,
  }));
  assert.deepEqual(channelWaiting(true, 'a', ['bot'], messages, []),
    { visible: true, replies: [{ id: 'vivo', botId: 'bot' }], queued: 0 });
  assert.equal(channelWaiting(true, 'b', ['bot'], messages, []).visible, false);
  // El turno acabó durante el corte: al reconectar no hay respuesta orientable.
  tracker.clear();
  const afterCut = tracker.begin('a');
  assert.equal(tracker.finish('a', afterCut), true);
  assert.deepEqual(missingActiveReplies([], afterCut, [{ id: 'vivo' }]), []);
  assert.deepEqual(channelWaiting(true, 'a', ['bot'], [], []),
    { visible: false, replies: [], queued: 0 });
});

test('una delegación conserva identidad, historial y canal pertinente al cerrarse', () => {
  const entry: Dispatch = {
    id: 'a', task_id: 'tarea', dispatched_by: 'coordi', bot_id: 'forja',
    attempt: 1, started_at_ms: 20, state: 'running',
  };
  const updated = rememberChatDispatch([entry], { ...entry, state: 'done', summary: 'PR listo' });
  assert.equal(updated.length, 1);
  assert.equal(updated[0].summary, 'PR listo');
  assert.equal(chatDispatches(updated, undefined, 'coordi', true).length, 1);
  assert.equal(chatDispatches(updated, 'forja').length, 1);
  assert.deepEqual(chatDispatches(updated, 'lupa'), []);
  assert.deepEqual(chatDispatches(updated, undefined, 'coordi'), []);
  const last = { id: 'b', created_at_ms: 25, text: 'fragmento' };
  const history = [{ id: 'a', created_at_ms: 12, text: 'primera' }, last];
  const rows = chatRows(history, updated);
  assert.deepEqual(rows.map((row) => row.key), ['a', 'dispatch:a', 'b']);
  const lastRow = rows[2];
  assert.ok('message' in lastRow && lastRow.message === last && lastRow.index === 1);
  last.text += ' final';
  assert.equal(lastRow.message.text, 'fragmento final');
});

test('solo el encargo en curso más reciente anima la mascota de cada bot', () => {
  const dispatch = (id: string, bot_id: string, started_at_ms: number, state: Dispatch['state'] = 'running'): Dispatch => ({
    id, bot_id, task_id: `tarea-${id}`, attempt: 1, started_at_ms, state,
  });
  const list = [
    dispatch('viejo', 'forja', 1),
    dispatch('nuevo', 'forja', 2),
    dispatch('otro-bot', 'lupa', 3),
    dispatch('terminado', 'cerrado', 4, 'done'),
  ];
  assert.equal(activeDispatchId(list, 'forja'), 'nuevo');
  assert.equal(activeDispatchId(list, 'lupa'), 'otro-bot');
  assert.equal(activeDispatchId(list, 'cerrado'), undefined);
  assert.equal(activeDispatchId(list, undefined), undefined);
});

test('la revisión resume sin descartar el informe ni inventar un veredicto', () => {
  const { head, body } = systemNotice('Hay revisiones nuevas en el PR #527 (https://forja.example/pulls/527)\n\n<<<DATOS\n## Revisión de Lupa (comenta)\nSin cambios pedidos.\nDATOS>>>');
  assert.deepEqual(reviewNotice(head, body), { pr: '527', reviewer: 'Lupa', verdict: 'comenta' });
  assert.match(head, /https:\/\/forja\.example/);
  assert.match(body, /Sin cambios pedidos/);
  assert.equal(reviewNotice('Informe de un bot', body), null);
});

test('un error largo y un fallo reintentable se muestran completos sin desplegar', () => {
  const head = `No se pudo completar el turno: ${'detalle '.repeat(30)}fin`;
  const body = 'La persona tiene que comprobar la conexión.';
  assert.deepEqual(presentSystemNotice(`${head}\n\n${body}`, false), { head, body, review: null });
  const review = 'Hay revisiones nuevas en el PR #2 (https://forja.example/pulls/2)\n\n## Revisión de Lupa (comenta)';
  assert.ok(presentSystemNotice(review, false).review);
  assert.equal(presentSystemNotice(review, true).review, null);
  assert.equal(presentSystemNotice(review.replace('comenta', 'pide cambios'), false).review, null);
});

test('un delta sigue el final solo cuando no se está leyendo arriba o saltando a un mensaje', () => {
  assert.equal(shouldFollowChatEnd(followsChatEnd(741, 200, 1000), false), true);
  assert.equal(shouldFollowChatEnd(followsChatEnd(720, 200, 1000), false), false);
  assert.equal(shouldFollowChatEnd(followsChatEnd(800, 200, 1000), true), false);
});

test('menciones y tablas de chat no cambian códigos, correos ni enlaces', () => {
  const text = '@Ana María y @ana, mail@Ana y @Ana-no';
  const names = ['Ana María', 'Ana'];
  assert.deepEqual(mentionParts(text, names).filter((part) => part.mention).map((part) => part.text), ['@Ana María', '@ana']);
  const output = renderMarkdown('| Quién | Valor |\n| --- | --- |\n| @Ana | `@Ana` |\n\nhttps://example.test/@Ana', { mentions: names, tables: true });
  assert.match(output, /role="region" aria-label="Tabla del mensaje" tabindex="0"/);
  assert.match(output, /<td><span class="mention-pill">@Ana<\/span><\/td><td><code>@Ana<\/code><\/td>/);
  assert.match(output, /href="https:\/\/example\.test\/@Ana"/);
  assert.equal(output.match(/class="mention-pill"/g)?.length, 1);
});
