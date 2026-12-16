import assert from 'node:assert/strict';
import test from 'node:test';
import {
  announceResponseEvent,
  expectResponses,
  responseAnnouncementContext,
  responseAnnouncementState,
} from '../src/lib/quick-announcements.ts';
import { quickChatAnnouncementConnection } from '../src/lib/quick-chat-connection.ts';
import type { DaemonEvent } from '../src/lib/types.ts';
import { createLiveAnnouncementQueue } from '../src/lib/live-announcement.ts';
import type { AnnouncementClock } from '../src/lib/live-announcement.ts';

const BOT = 'bot-lupe';
const OTHER = 'bot-pena';
const CHANNEL = 'channel-general';
const OTHER_CHANNEL = 'channel-direct';
const botName = (id: string) => id === BOT ? 'Lupe' : 'Peña';

function delta(messageId: string, channelId = CHANNEL, botId = BOT, value = 'trozo'): DaemonEvent {
  return { type: 'message_delta', message_id: messageId, channel_id: channelId, bot_id: botId, delta: value };
}

function done(messageId: string, text = 'Respuesta', channelId = CHANNEL, botId = BOT): DaemonEvent {
  return { type: 'message_done', message_id: messageId, channel_id: channelId, bot_id: botId, text };
}

function cancelled(messageId: string, channelId = CHANNEL, botId = BOT): DaemonEvent {
  return { type: 'turn_cancelled', message_id: messageId, channel_id: channelId, bot_id: botId };
}

function connectionFor(
  getState: () => ReturnType<typeof responseAnnouncementState>,
  setState: (state: ReturnType<typeof responseAnnouncementState>) => void,
  contextChanged: (revision: number) => void = () => {},
  noticeCreated: (revision: number, responseId: string, text: string, terminal: boolean) => void = () => {},
  clock?: AnnouncementClock,
) {
  return quickChatAnnouncementConnection(getState, setState, botName, contextChanged, noticeCreated, clock);
}

function fakeClock(): AnnouncementClock & { advance(ms: number): void } {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  return {
    setTimeout(callback, delayMs) {
      const id = nextId++;
      timers.set(id, { at: now + delayMs, callback });
      return id as ReturnType<typeof setTimeout>;
    },
    clearTimeout(timer) {
      timers.delete(timer as number);
    },
    advance(ms) {
      const end = now + ms;
      while (true) {
        const due = [...timers.entries()].filter(([, timer]) => timer.at <= end)
          .sort((a, b) => a[1].at - b[1].at)[0];
        if (!due) break;
        const [id, timer] = due;
        timers.delete(id);
        now = timer.at;
        timer.callback();
      }
      now = end;
    },
  };
}

function accepted(replyId: string, botId = BOT) {
  return {
    message_id: 'request', channel_id: CHANNEL, bot_id: botId, reply_id: replyId, delivery: 'started' as const,
  };
}

function created(messageId: string, text: string, botId = BOT): DaemonEvent {
  return {
    type: 'message_created',
    message: {
      id: messageId, channel_id: CHANNEL, author: { kind: 'bot', bot_id: botId }, text, created_at_ms: 0,
    },
  };
}

function play(events: DaemonEvent[]) {
  let state = responseAnnouncementState(CHANNEL, true, BOT);
  const ids = [...new Set(events.flatMap((event) =>
    event.type === 'message_delta' || event.type === 'message_done' || event.type === 'turn_cancelled'
      ? [event.message_id]
      : event.type === 'message_created' ? [event.message.id] : [],
  ))];
  for (const id of ids) {
    const event = events.find((item) => item.type === 'message_delta' && item.message_id === id);
    const botId = event?.type === 'message_delta' ? event.bot_id : BOT;
    state = expectResponses(state, CHANNEL, accepted(id, botId), botName);
  }
  return events.reduce((current, event) => announceResponseEvent(current, event, botName), state);
}

test('una respuesta que empieza en directo anuncia el inicio una sola vez entre muchos deltas', () => {
  const state = play([delta('reply-1', CHANNEL, BOT, 'a'), delta('reply-1', CHANNEL, BOT, 'b')]);
  assert.equal(state.notice?.text, 'Lupe está respondiendo.');
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['reply-1']);
});

test('el historial asentado no se anuncia y una respuesta recién solicitada sin fragmentos se recibe', () => {
  const initial = responseAnnouncementState(CHANNEL, true, BOT);
  const history = announceResponseEvent(initial, created('old', 'Anterior'), botName);
  assert.equal(history.notice, null);
  const requested = expectResponses(history, CHANNEL, accepted('reply-fast'), botName);
  const received = announceResponseEvent(requested, created('reply-fast', 'Lista'), botName);
  assert.equal(received.notice?.text, 'Respuesta recibida.');
  assert.deepEqual(received.responses, []);
});

test('un terminal sin id solicitado ni inicio local no fabrica avisos', () => {
  const state = announceResponseEvent(responseAnnouncementState(CHANNEL, true, BOT), done('missed'), botName);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses, []);
});

test('message_done de una respuesta solicitada sin fragmentos anuncia recepción, no inicio ni fin', () => {
  const requested = expectResponses(responseAnnouncementState(CHANNEL, true, BOT), CHANNEL, accepted('reply-fast'), botName);
  const received = announceResponseEvent(requested, done('reply-fast'), botName);
  assert.equal(received.notice?.text, 'Respuesta recibida.');
  assert.deepEqual(received.responses, []);
});

test('una respuesta en streaming termina con fin o sin respuesta según su contenido', () => {
  const completed = play([delta('complete'), done('complete', 'Contenido')]);
  assert.equal(completed.notice?.text, 'Lupe terminó de responder.');
  assert.deepEqual(completed.responses, []);

  const empty = play([delta('empty'), done('empty', '  ')]);
  assert.equal(empty.notice?.text, 'Lupe terminó sin respuesta.');
  assert.deepEqual(empty.responses, []);
});

test('dos respuestas se cierran por canal e id sin cerrar la otra', () => {
  const first = play([delta('reply-1'), delta('reply-2')]);
  assert.equal(first.notice?.text, 'Lupe está respondiendo.');
  assert.equal(first.notice?.responseId, 'reply-1');
  assert.deepEqual(first.responses.map(({ messageId }) => messageId), ['reply-1', 'reply-2']);
  const secondDone = announceResponseEvent(first, done('reply-2'), botName);
  assert.equal(secondDone.notice, first.notice);
  assert.deepEqual(secondDone.responses.map(({ messageId }) => messageId), ['reply-1']);
  const currentDone = announceResponseEvent(secondDone, done('reply-1'), botName);
  assert.equal(currentDone.notice?.text, 'Lupe terminó de responder.');
  assert.deepEqual(currentDone.responses, []);
});

test('dos respuestas seguidas con el mismo aviso tienen secuencias distintas', () => {
  const first = play([delta('reply-1')]);
  const afterFirst = announceResponseEvent(first, done('reply-1'), botName);
  const expectedSecond = expectResponses(afterFirst, CHANNEL, accepted('reply-2'), botName);
  const second = announceResponseEvent(expectedSecond, delta('reply-2'), botName);
  assert.equal(second.notice?.text, first.notice?.text);
  assert.notEqual(second.notice?.sequence, first.notice?.sequence);
});

test('los estados de error no sustituyen al terminal identificado y los vacíos se anuncian', () => {
  const errored = play([
    delta('error'),
    { type: 'bot_state_changed', bot_id: BOT, state: 'error' },
  ]);
  assert.equal(errored.notice?.text, 'Lupe está respondiendo.');
  assert.deepEqual(errored.responses.map(({ messageId }) => messageId), ['error']);
  const completed = announceResponseEvent(errored, done('error', 'texto tardío'), botName);
  assert.equal(completed.notice?.text, 'Lupe terminó de responder.');
  assert.deepEqual(completed.responses, []);
});

test('cancelación cierra su ciclo y reposo sin identidad no termina el turno actual', () => {
  const cancelled = play([delta('cancelled'), {
    type: 'turn_cancelled', message_id: 'cancelled', channel_id: CHANNEL, bot_id: BOT,
  }]);
  assert.equal(cancelled.notice?.text, 'Lupe dejó de responder.');
  assert.deepEqual(cancelled.responses, []);
  const late = announceResponseEvent(cancelled, done('cancelled'), botName);
  assert.equal(late.notice, cancelled.notice);
  assert.deepEqual(late.responses, []);

  const silent = play([delta('silent'), { type: 'bot_state_changed', bot_id: BOT, state: 'idle' }]);
  assert.equal(silent.notice?.text, 'Lupe está respondiendo.');
  assert.deepEqual(silent.responses.map(({ messageId }) => messageId), ['silent']);
});

test('cambiar de canal u ocultar limpia el ciclo; terminales tardíos no contaminan el nuevo contexto', () => {
  const streaming = play([delta('reply-1')]);
  const switched = responseAnnouncementContext(streaming, OTHER_CHANNEL, true, OTHER);
  const late = announceResponseEvent(switched, done('reply-1'), botName);
  const lateStart = announceResponseEvent(switched, delta('reply-1', OTHER_CHANNEL), botName);
  assert.equal(late.notice, null);
  assert.deepEqual(late.responses, []);
  assert.equal(lateStart.notice, null);
  assert.deepEqual(lateStart.responses, []);

  const switchedBot = responseAnnouncementContext(streaming, CHANNEL, true, OTHER);
  const lateFromPreviousBot = announceResponseEvent(switchedBot, delta('reply-1', CHANNEL, BOT), botName);
  assert.equal(lateFromPreviousBot.notice, null);
  assert.deepEqual(lateFromPreviousBot.responses, []);

  const hidden = responseAnnouncementContext(streaming, CHANNEL, false, BOT);
  assert.equal(hidden.notice, null);
  assert.deepEqual(hidden.responses, []);
  const reopened = responseAnnouncementContext(hidden, CHANNEL, true, BOT);
  assert.equal(announceResponseEvent(reopened, delta('reply-1'), botName).notice, null);
});

test('eventos que llegan antes del acuse solo se anuncian al correlacionar el id aceptado', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.event(done('other-reply'));
  connection.event(done('fast', 'Lista'));
  connection.event(done('fast', 'Lista', CHANNEL, OTHER));
  assert.equal(state.notice, null);
  connection.accepted(CHANNEL, accepted('fast'), requestId);
  assert.equal(state.notice?.text, 'Respuesta recibida.');
  assert.equal(state.notice?.responseId, 'fast');
  assert.deepEqual(state.responses, []);
});

test('una cancelación anterior al acuse conserva prioridad sobre un message_done tardío', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.stopRequested(requestId);
  connection.event(done('cancelled-before-ack', 'texto tardío'));
  connection.stopped(requestId, ['cancelled-before-ack'], 'Lupe dejó de responder.');
  connection.accepted(CHANNEL, accepted('cancelled-before-ack'), requestId);
  assert.equal(state.notice?.text, 'Lupe dejó de responder.');
  assert.deepEqual(state.responses, []);
});

test('un terminal anterior a la parada gana también antes del acuse', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.event(done('finished-before-stop'));
  connection.stopRequested(requestId);
  connection.stopped(requestId, ['finished-before-stop'], 'Lupe dejó de responder.');
  connection.accepted(CHANNEL, accepted('finished-before-stop'), requestId);
  assert.equal(state.notice?.text, 'Respuesta recibida.');
  assert.equal(state.notice?.responseId, 'finished-before-stop');
});

test('el acuse libera el siguiente envío mientras la parada sigue pendiente', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const firstRequest = connection.begin(CHANNEL, BOT);
  connection.stopRequested(firstRequest);
  connection.accepted(CHANNEL, accepted('stopped-turn'), firstRequest);
  connection.event(done('stopped-turn'));

  const nextRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('next-turn'), nextRequest);
  connection.stopped(firstRequest, ['stopped-turn'], 'Lupe dejó de responder.');
  connection.event(delta('next-turn'));

  assert.equal(state.notice?.responseId, 'next-turn');
  assert.equal(state.notice?.text, 'Lupe está respondiendo.');
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['next-turn']);
});

test('los errores de turno identificados cierran errores y respuestas vacías', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('empty-turn'), requestId);
  connection.event({
    type: 'error', bot_id: BOT, message_id: 'empty-turn',
    message: 'el motor terminó el turno sin texto de respuesta',
  });
  assert.equal(state.notice?.text, 'Lupe terminó sin respuesta.');
  assert.deepEqual(state.responses, []);

  const failedRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('failed-turn'), failedRequest);
  connection.event({ type: 'error', bot_id: BOT, message_id: 'failed-turn', message: 'detalle interno' });
  assert.equal(state.notice?.text, 'Lupe no pudo responder.');
  assert.deepEqual(state.responses, []);
});

test('el error anterior al acuse se aplica solo al identificador aceptado', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.event({ type: 'error', bot_id: BOT, message_id: 'failed-before-ack', message: 'fallo' });
  connection.accepted(CHANNEL, accepted('failed-before-ack'), requestId);
  assert.equal(state.notice?.responseId, 'failed-before-ack');
  assert.equal(state.notice?.text, 'Lupe no pudo responder.');
  assert.deepEqual(state.responses, []);
});

test('parada confirmada anuncia parada y descarta el final guardado', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('stop-confirmed'), requestId);
  connection.stopRequested(requestId);
  connection.event(done('stop-confirmed'));
  assert.equal(state.notice, null);
  connection.stopped(requestId, ['stop-confirmed'], 'Lupe dejó de responder.');
  assert.equal(state.notice?.text, 'Lupe dejó de responder.');
  clock.advance(2_000);
  assert.equal(state.notice?.text, 'Lupe dejó de responder.');
});

test('si falla la parada se anuncia el final retenido', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('stop-failed'), requestId);
  connection.stopRequested(requestId);
  connection.event(done('stop-failed'));
  connection.stopFinished(requestId);
  assert.equal(state.notice?.text, 'Respuesta recibida.');
  assert.equal(state.notice?.responseId, 'stop-failed');
});

test('una parada sin confirmar conserva el primer terminal recibido por respuesta', () => {
  for (const resolution of ['failed', 'excluded', 'timeout'] as const) {
    let state = responseAnnouncementState();
    const clock = fakeClock();
    const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
    connection.syncContext(CHANNEL, true, BOT);
    const requestId = connection.begin(CHANNEL, BOT);
    connection.accepted(CHANNEL, accepted(`first-terminal-${resolution}`), requestId);
    connection.stopRequested(requestId);
    connection.event(done(`first-terminal-${resolution}`));
    connection.event(cancelled(`first-terminal-${resolution}`));
    if (resolution === 'failed') connection.stopFinished(requestId);
    if (resolution === 'excluded') connection.stopped(requestId, [], 'Lupe dejó de responder.');
    if (resolution === 'timeout') clock.advance(2_000);
    assert.equal(state.notice?.text, 'Respuesta recibida.', resolution);
  }
});

test('una parada posterior al plazo no cambia un final ya anunciado', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('stop-late'), requestId);
  connection.stopRequested(requestId);
  connection.event(done('stop-late'));
  clock.advance(2_000);
  const finalNotice = state.notice;
  assert.equal(finalNotice?.text, 'Respuesta recibida.');
  connection.stopped(requestId, ['stop-late'], 'Lupe dejó de responder.');
  assert.equal(state.notice, finalNotice);
});

test('un envío nuevo resuelve el final pendiente y la parada antigua no afecta al nuevo', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const firstRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('previous-stop'), firstRequest);
  connection.stopRequested(firstRequest);
  connection.event(done('previous-stop'));

  const nextRequest = connection.begin(CHANNEL, BOT);
  assert.equal(state.notice?.responseId, 'previous-stop');
  connection.accepted(CHANNEL, accepted('next-after-stop'), nextRequest);
  connection.stopped(firstRequest, ['next-after-stop'], 'Lupe dejó de responder.');
  connection.event(delta('next-after-stop'));
  assert.equal(state.notice?.responseId, 'next-after-stop');
  assert.equal(state.notice?.text, 'Lupe está respondiendo.');
});

test('un estado de error sin identidad no cierra una respuesta', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('state-error'), requestId);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'error' });
  clock.advance(2_000);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['state-error']);
});

test('un estado idle sin message_done termina como respuesta vacía tras dos segundos', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('silent-turn'), requestId);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'working' });
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  clock.advance(2_000);
  assert.equal(state.notice?.text, 'Lupe ha terminado sin respuesta.');
});

test('idle sin actividad posterior al acuse no infiere un NO_REPLY', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('idle-before-work'), requestId);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  clock.advance(2_000);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['idle-before-work']);
});

test('un final identificado dentro del plazo cancela el aviso de estado genérico', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('early-final'), requestId);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'working' });
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  clock.advance(1_000);
  connection.event(done('early-final', 'Una respuesta'));
  const finalNotice = state.notice;
  clock.advance(1_000);
  assert.equal(state.notice, finalNotice);
  assert.equal(state.notice?.text, 'Respuesta recibida.');
});

test('un bot que vuelve a trabajar durante la espera conserva el ciclo', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('resumed'), requestId);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'working' });
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  clock.advance(1_000);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'working' });
  clock.advance(1_000);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['resumed']);
});

test('un envío posterior o un cambio de contexto invalida el cierre sin identidad', () => {
  let state = responseAnnouncementState();
  const clock = fakeClock();
  const connection = connectionFor(() => state, (next) => { state = next; }, () => {}, () => {}, clock);
  connection.syncContext(CHANNEL, true, BOT);
  const firstRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('old-idle'), firstRequest);
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  const nextRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('new-send'), nextRequest);
  clock.advance(2_000);
  assert.equal(state.notice, null);
  connection.syncContext(OTHER_CHANNEL, true, OTHER);
  clock.advance(2_000);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses, []);
});

test('un estado tardío de un turno anterior no termina el turno nuevo del mismo bot', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const firstRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('turn-1'), firstRequest);
  connection.event(delta('turn-1'));
  connection.event(done('turn-1'));
  const secondRequest = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('turn-2'), secondRequest);
  const beforeLateState = state.notice;
  connection.event({ type: 'bot_state_changed', bot_id: BOT, state: 'idle' });
  assert.equal(state.notice, beforeLateState);
  assert.deepEqual(state.responses.map(({ messageId }) => messageId), ['turn-2']);
  connection.event(delta('turn-2'));
  assert.equal(state.notice?.responseId, 'turn-2');
  assert.equal(state.notice?.text, 'Lupe está respondiendo.');
});

test('acuse pendiente de un contexto anterior no reactiva respuestas, aunque vuelva el mismo canal', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.syncContext(OTHER_CHANNEL, true, OTHER);
  connection.syncContext(CHANNEL, true, BOT);
  connection.accepted(CHANNEL, accepted('stale'), requestId);
  assert.deepEqual(state.responses, []);
  assert.equal(state.notice, null);
});

test('ocultar el contexto descarta el final pendiente, como al abrir la conversación en la app', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.event(done('before-open'));
  connection.syncContext(CHANNEL, false, BOT);
  connection.accepted(CHANNEL, accepted('before-open'), requestId);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses, []);
  assert.equal(state.pendingRequest, null);
});

test('un delta tardío desconocido de otro bot no inicia un ciclo', () => {
  const switched = responseAnnouncementContext(responseAnnouncementState(CHANNEL, true, BOT), CHANNEL, true, OTHER);
  const late = announceResponseEvent(switched, delta('old-bot', CHANNEL, BOT), botName);
  assert.deepEqual(late.responses, []);
  assert.equal(late.notice, null);
});

test('el rechazo del envío descarta terminales recibidos antes del acuse', () => {
  let state = responseAnnouncementState();
  const connection = connectionFor(() => state, (next) => { state = next; });
  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.event(done('failed-before-ack'));
  connection.failed(requestId);
  connection.accepted(CHANNEL, accepted('failed-before-ack'), requestId);
  assert.equal(state.notice, null);
  assert.deepEqual(state.responses, []);
});

test('la cola escribe avisos de una ráfaga en orden y cancela los del contexto anterior', () => {
  const mutations: string[] = [];
  let value = '';
  const region = Object.defineProperty({}, 'textContent', {
    get: () => value,
    set: (next: string) => { value = next; mutations.push(next); },
  }) as Pick<HTMLElement, 'textContent'>;
  const scheduled = new Map<number, () => void>();
  let nextTimer = 1;
  const schedule = ((callback: TimerHandler) => {
    const id = nextTimer++;
    scheduled.set(id, callback as () => void);
    return id;
  }) as typeof setTimeout;
  const cancel = ((timer: ReturnType<typeof setTimeout>) => { scheduled.delete(timer as number); }) as typeof clearTimeout;
  const queue = createLiveAnnouncementQueue(() => region, { setTimeout: schedule, clearTimeout: cancel });
  let state = responseAnnouncementState();
  const connection = connectionFor(
    () => state,
    (next) => { state = next; },
    (revision) => queue.setContext(revision),
    (revision, responseId, text, terminal) => queue.enqueue(revision, responseId, text, terminal),
  );
  const runNext = () => {
    const [id, callback] = scheduled.entries().next().value as [number, () => void];
    scheduled.delete(id);
    callback();
  };

  connection.syncContext(CHANNEL, true, BOT);
  const requestId = connection.begin(CHANNEL, BOT);
  connection.accepted(CHANNEL, accepted('burst'), requestId);
  connection.event(delta('burst'));
  connection.event(done('burst'));
  runNext();
  assert.equal(value, 'Lupe terminó de responder.');

  queue.enqueue(state.contextRevision, 'same-response-1', 'Respuesta recibida.', true);
  queue.enqueue(state.contextRevision, 'same-response-2', 'Respuesta recibida.', true);
  runNext();
  connection.syncContext(CHANNEL, true, BOT);
  runNext();
  runNext();
  runNext();
  assert.equal(value, 'Respuesta recibida.');
  assert.equal(mutations.filter((text) => text === 'Respuesta recibida.').length, 2);

  queue.enqueue(state.contextRevision, 'old-response', 'Aviso antiguo pendiente.', false);
  connection.syncContext(CHANNEL, true, OTHER);
  const nextRequest = connection.begin(CHANNEL, OTHER);
  connection.accepted(CHANNEL, accepted('new-context', OTHER), nextRequest);
  connection.event(delta('new-context', CHANNEL, OTHER));
  runNext();
  assert.equal(value, 'Peña está respondiendo.');
  queue.destroy();

  assert.equal(mutations.includes('Aviso antiguo pendiente.'), false);
  assert.equal(mutations.at(-1), 'Peña está respondiendo.');
});
