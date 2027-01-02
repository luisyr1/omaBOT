import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from './vite-server.ts';

test('los avisos de acciones retenidas siguen al canal, sobreviven al salir de Chat y no borran los globales', async t => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const [{ default: Chat }, { store }, { api }, { render }] = await Promise.all([
    vite.ssrLoadModule('/src/lib/Chat.svelte'),
    vite.ssrLoadModule('/src/lib/store.svelte.ts'),
    vite.ssrLoadModule('/src/lib/api.ts'),
    vite.ssrLoadModule('svelte/server'),
  ]);
  const originalReact = api.react;
  const originalRemoveQueued = api.removeQueued;
  const originalRetryTurn = api.retryTurn;
  const originalListQuestions = api.listQuestions;
  const originalAnswerForm = api.answerForm;
  const originalAnswerQuestion = api.answerQuestion;
  let rejectReaction!: (reason: Error) => void;
  api.react = () => new Promise((_, reject) => { rejectReaction = reject; });
  let rejectQueued!: (reason: Error) => void;
  api.removeQueued = () => new Promise((_, reject) => { rejectQueued = reject; });
  let rejectRetry!: (reason: Error) => void;
  api.retryTurn = () => new Promise((_, reject) => { rejectRetry = reject; });
  t.after(() => {
    api.react = originalReact;
    api.removeQueued = originalRemoveQueued;
    api.retryTurn = originalRetryTurn;
    api.listQuestions = originalListQuestions;
    api.answerForm = originalAnswerForm;
    api.answerQuestion = originalAnswerQuestion;
  });

  store.channels = [
    { id: 'canal-a', name: 'chat-a', created_at_ms: 0 },
    { id: 'canal-b', name: 'chat-b', created_at_ms: 0 },
    { id: 'canal-c', name: 'chat-c', created_at_ms: 0 },
  ];
  store.view = { kind: 'chat' };
  store.current = 'chat-a';
  store.notice = 'Aviso global del servicio';

  const reaction = store.toggleReaction('mensaje-a', '👍');
  store.current = 'chat-b';
  rejectReaction(new Error('rechazo simulado'));
  await reaction;

  assert.equal(store.conversationNotices['canal-b'], undefined);
  assert.match(store.conversationNotices['canal-a'], /No se pudo reaccionar: Error: rechazo simulado/);
  assert.doesNotMatch(render(Chat).body, /rechazo simulado/);
  assert.match(render(Chat).body, /Aviso global del servicio/);

  store.current = 'chat-a';
  const queued = store.removeQueued({
    id: 'cola-a', bot_id: 'principal', channel_id: 'canal-a', origin: 'human', text: 'Pendiente',
    created_at_ms: 0, delivery: 'queued',
  });
  store.current = 'chat-b';
  rejectQueued(new Error('cola rechazada'));
  await queued;
  assert.match(store.conversationNotices['canal-a'], /No se pudo quitar de la cola: Error: cola rechazada/);
  assert.equal(store.conversationNotices['canal-b'], undefined);

  store.current = 'chat-a';
  const retry = store.retryTurn('turno-a');
  store.current = 'chat-b';
  rejectRetry(new Error('reintento rechazado'));
  await retry;
  assert.match(store.conversationNotices['canal-a'], /No se pudo reintentar: Error: reintento rechazado/);
  assert.equal(store.conversationNotices['canal-b'], undefined);

  store.view = { kind: 'inbox' };
  store.view = { kind: 'chat' };
  store.current = 'chat-a';
  assert.match(render(Chat).body, /reintento rechazado/);

  store.bots = [{ id: 'bot-a', name: 'Bot A', channel_id: 'canal-a' }];
  store.connection = { state: 'connected', socket: 'simulado' };
  api.listQuestions = async () => [];
  const question = { id: 'pregunta-a', bot_id: 'bot-a', state: 'pending' };

  api.react = async () => { throw new Error('reacción de pregunta'); };
  await store.reactQuestion(question, '👍');
  assert.match(store.conversationNotices['canal-a'], /No se pudo responder: Error: reacción de pregunta/);

  api.answerForm = async () => { throw new Error('formulario'); };
  await store.answerForm(question, { respuesta: ['sí'] });
  assert.match(store.conversationNotices['canal-a'], /No se pudo responder: Error: formulario/);

  api.answerQuestion = async () => { throw new Error('respuesta'); };
  await store.answer(question, 'respuesta');
  assert.match(store.conversationNotices['canal-a'], /No se pudo responder: respuesta\./);

  api.answerForm = async () => { throw new Error('sin canal'); };
  await store.answerForm({ ...question, bot_id: 'bot-sin-canal' }, { respuesta: ['no'] });
  assert.match(store.notice, /No se pudo responder: Error: sin canal/);
  assert.match(render(Chat).body, /sin canal/);

  store.bots = [
    { id: 'bot-react', name: 'Reactor', channel_id: 'canal-a' },
    { id: 'bot-form', name: 'Formularios', channel_id: 'canal-b' },
    { id: 'bot-answer', name: 'Respuestas', channel_id: 'canal-c' },
  ];
  let rejectQuestionReaction!: (reason: Error) => void;
  let rejectForm!: (reason: Error) => void;
  let rejectAnswer!: (reason: Error) => void;
  api.react = () => new Promise((_, reject) => { rejectQuestionReaction = reject; });
  api.answerForm = () => new Promise((_, reject) => { rejectForm = reject; });
  api.answerQuestion = () => new Promise((_, reject) => { rejectAnswer = reject; });
  const pendingQuestionReaction = store.reactQuestion({ ...question, bot_id: 'bot-react' }, '👍');
  const pendingForm = store.answerForm({ ...question, bot_id: 'bot-form' }, { respuesta: ['sí'] });
  const pendingAnswer = store.answer({ ...question, bot_id: 'bot-answer' }, 'respuesta');
  store.bots = [];
  rejectQuestionReaction(new Error('respuesta tardía de reacción'));
  rejectForm(new Error('respuesta tardía de formulario'));
  rejectAnswer(new Error('respuesta tardía'));
  await Promise.all([pendingQuestionReaction, pendingForm, pendingAnswer]);
  assert.match(store.conversationNotices['canal-a'], /respuesta tardía de reacción/);
  assert.match(store.conversationNotices['canal-b'], /respuesta tardía de formulario/);
  assert.match(store.conversationNotices['canal-c'], /No se pudo responder: respuesta tardía\./);

  store.setConversationNotice('canal-b', 'Fallo independiente de B');
  store.setConversationNotice('canal-a', null);
  store.current = 'chat-b';
  assert.match(render(Chat).body, /Fallo independiente de B/);
  assert.match(render(Chat).body, /sin canal/);
});
