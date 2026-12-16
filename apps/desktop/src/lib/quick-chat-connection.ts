import {
  abandonResponseRequest,
  announceResponseEvent,
  beginResponseRequest,
  expectResponses,
  finishResponseForIdleBotState,
  finishResponseStop,
  observeResponseWork,
  responseAnnouncementContext,
  requestResponseStop,
  stopResponseRequest,
  type ResponseAnnouncementState,
} from './quick-announcements.ts';
import type { AnnouncementClock } from './live-announcement.ts';
import type { Accepted, DaemonEvent } from './types.ts';

interface PendingStop {
  key: number;
  requestId: number | null;
  contextRevision: number;
  channelId: string;
  botId: string;
  acceptedIds: Set<string>;
  finalEvents: Map<string, DaemonEvent>;
  result?: { succeeded: boolean; responseIds: Set<string>; text: string };
  timer?: ReturnType<typeof setTimeout>;
}

interface PendingStateFallback {
  contextRevision: number;
  responseId: string;
  requestSequence: number;
  botId: string;
  timer: ReturnType<typeof setTimeout>;
}

const DEFAULT_CLOCK: AnnouncementClock = { setTimeout, clearTimeout };

function responseIds(accepted: Accepted, botId: string): string[] {
  const responders = accepted.responders?.length ? accepted.responders : [accepted];
  return responders.filter((responder) => responder.bot_id === botId).map((responder) => responder.reply_id);
}

function terminalId(event: DaemonEvent): string | null {
  if (event.type === 'message_created') return event.message.id;
  if (event.type === 'message_done' || event.type === 'turn_cancelled') return event.message_id;
  if (event.type === 'error') return event.message_id ?? null;
  return null;
}

function eventMatchesStop(stop: PendingStop, event: DaemonEvent): boolean {
  if (event.type === 'message_created') {
    return event.message.channel_id === stop.channelId && event.message.author.kind === 'bot'
      && event.message.author.bot_id === stop.botId;
  }
  if (event.type === 'message_done' || event.type === 'turn_cancelled') {
    return event.channel_id === stop.channelId && event.bot_id === stop.botId;
  }
  return event.type === 'error' && event.bot_id === stop.botId && event.message_id != null;
}

/** Cableado pequeño que comparte QuickChat con las pruebas sin montar la ventana. */
export function quickChatAnnouncementConnection(
  getState: () => ResponseAnnouncementState,
  setState: (state: ResponseAnnouncementState) => void,
  botName: (botId: string) => string,
  contextChanged: (revision: number) => void,
  noticeCreated: (revision: number, responseId: string, text: string, terminal: boolean) => void,
  clock: AnnouncementClock = DEFAULT_CLOCK,
) {
  const pendingStops = new Map<number, PendingStop>();
  const stateFallbacks = new Map<string, PendingStateFallback>();
  const retiredStopRequests = new Set<number>();
  let nextStopKey = -1;

  function clearStopTimer(stop: PendingStop) {
    if (stop.timer !== undefined) clock.clearTimeout(stop.timer);
    stop.timer = undefined;
  }

  function clearStateFallback(botId: string) {
    const fallback = stateFallbacks.get(botId);
    if (!fallback) return;
    clock.clearTimeout(fallback.timer);
    stateFallbacks.delete(botId);
  }

  function update(next: ResponseAnnouncementState) {
    const previous = getState();
    setState(next);
    if (next.contextRevision !== previous.contextRevision) {
      for (const stop of pendingStops.values()) {
        clearStopTimer(stop);
        if (stop.requestId !== null) retiredStopRequests.add(stop.requestId);
      }
      pendingStops.clear();
      for (const botId of stateFallbacks.keys()) clearStateFallback(botId);
      contextChanged(next.contextRevision);
    }
    if (next.notice && next.notice.sequence !== previous.notice?.sequence) {
      noticeCreated(next.contextRevision, next.notice.responseId, next.notice.text, next.notice.terminal);
    }
  }

  function applyFinal(stop: PendingStop, responseId: string, event: DaemonEvent) {
    const state = getState();
    if (stop.contextRevision !== state.contextRevision) return;
    if (stop.acceptedIds.has(responseId)
      || (stop.requestId !== null && state.pendingRequest?.id === stop.requestId)) {
      update(announceResponseEvent(state, event, botName));
    }
  }

  function resolveStop(stop: PendingStop) {
    clearStopTimer(stop);
    const current = getState();
    if (stop.contextRevision === current.contextRevision && stop.result?.succeeded) {
      update(stopResponseRequest(current, stop.key, [...stop.result.responseIds], stop.result.text, botName));
    }
    for (const [responseId, event] of stop.finalEvents) {
      if (stop.result?.succeeded && stop.result.responseIds.has(responseId)) continue;
      applyFinal(stop, responseId, event);
    }
    pendingStops.delete(stop.key);
    if (stop.requestId !== null) retiredStopRequests.add(stop.requestId);
  }

  function resolveAllStopsBeforeSend() {
    for (const stop of [...pendingStops.values()]) resolveStop(stop);
  }

  function stopForEvent(event: DaemonEvent, id: string): PendingStop | undefined {
    const current = getState();
    return [...pendingStops.values()].find((stop) => stop.contextRevision === current.contextRevision
      && stop.channelId === current.channelId && stop.botId === current.botId
      && (stop.acceptedIds.has(id)
        || (current.pendingRequest?.id === stop.requestId && eventMatchesStop(stop, event))));
  }

  function scheduleStopTimeout(stop: PendingStop) {
    if (stop.timer !== undefined) return;
    stop.timer = clock.setTimeout(() => resolveStop(stop), 2_000);
  }

  function handleBotState(event: Extract<DaemonEvent, { type: 'bot_state_changed' }>) {
    if (event.bot_id !== getState().botId) return;
    if (['thinking', 'working', 'waiting_approval'].includes(event.state)) {
      clearStateFallback(event.bot_id);
      update(observeResponseWork(getState(), event.bot_id));
      return;
    }
    // `error` solo identifica el bot; el evento `error` con message_id cierra el turno real.
    if (event.state === 'error') {
      clearStateFallback(event.bot_id);
      return;
    }
    if (event.state !== 'idle') return;
    const state = getState();
    const response = state.responses.find((item) => item.messageId === state.currentResponseId
      && item.botId === event.bot_id && item.channelId === state.channelId && item.observedWorking);
    if (!response) return;
    if ([...pendingStops.values()].some((stop) => stop.contextRevision === state.contextRevision
      && stop.botId === event.bot_id && (stop.acceptedIds.has(response.messageId)
        || stop.requestId === state.pendingRequest?.id))) return;
    clearStateFallback(event.bot_id);
    // Sin ID de final, el idle puede venir de trabajo simultáneo en otro canal. Aceptamos
    // el aviso neutro antes de que el daemon identifique ese final; se elimina este recurso
    // cuando el protocolo incluya message_id para NO_REPLY.
    const fallback: PendingStateFallback = {
      contextRevision: state.contextRevision,
      responseId: response.messageId,
      requestSequence: state.nextRequestId,
      botId: event.bot_id,
      timer: clock.setTimeout(() => {
        stateFallbacks.delete(event.bot_id);
        const latest = getState();
        if (latest.contextRevision !== fallback.contextRevision || latest.nextRequestId !== fallback.requestSequence
          || latest.currentResponseId !== fallback.responseId) return;
        update(finishResponseForIdleBotState(latest, fallback.botId, botName));
      }, 2_000),
    };
    stateFallbacks.set(event.bot_id, fallback);
  }

  return {
    syncContext(channelId: string | null, visible: boolean, botId: string | null) {
      update(responseAnnouncementContext(getState(), channelId, visible, botId));
    },
    begin(channelId: string, botId: string): number | null {
      resolveAllStopsBeforeSend();
      clearStateFallback(botId);
      const request = beginResponseRequest(getState(), channelId, botId);
      update(request.state);
      return request.requestId;
    },
    event(event: DaemonEvent) {
      if (event.type === 'bot_state_changed') {
        handleBotState(event);
        return;
      }
      const id = terminalId(event);
      const stop = id ? stopForEvent(event, id) : undefined;
      if (stop) {
        if (!stop.finalEvents.has(id as string)) stop.finalEvents.set(id as string, event);
        if (stop.result) resolveStop(stop);
        else scheduleStopTimeout(stop);
        return;
      }
      if (event.type === 'message_delta') clearStateFallback(event.bot_id);
      update(announceResponseEvent(getState(), event, botName));
    },
    accepted(channelId: string, accepted: Accepted, requestId: number | null) {
      if (requestId === null) return;
      update(expectResponses(getState(), channelId, accepted, botName, requestId));
      const stop = [...pendingStops.values()].find((item) => item.requestId === requestId);
      if (!stop) return;
      stop.acceptedIds = new Set(responseIds(accepted, stop.botId));
      if (stop.result) resolveStop(stop);
      else if (stop.finalEvents.size) {
        const irrelevant = [...stop.finalEvents.keys()].filter((id) => !stop.acceptedIds.has(id));
        for (const id of irrelevant) stop.finalEvents.delete(id);
        if (!stop.finalEvents.size) {
          clearStopTimer(stop);
          pendingStops.delete(stop.key);
        }
      }
    },
    failed(requestId: number | null) {
      const state = getState();
      const request = state.pendingRequest;
      const stopped = requestId != null && request?.id === requestId
        && ((request.stopRequestedOrder !== undefined && !request.stopResolved)
          || request.terminals.some((terminal) => terminal.kind === 'stopped'));
      if (stopped && request.stopResolved && !request.accepted) {
        update({ ...state, pendingRequest: null });
        return true;
      }
      if (stopped && request) {
        update({ ...state, pendingRequest: { ...request, sendFailed: true } });
        return true;
      }
      update(abandonResponseRequest(getState(), requestId));
      return false;
    },
    stopRequested(requestId: number | null) {
      update(requestResponseStop(getState(), requestId));
      const state = getState();
      const request = state.pendingRequest?.id === requestId ? state.pendingRequest : null;
      const responseId = state.currentResponseId;
      const key = requestId ?? nextStopKey--;
      const stop: PendingStop = {
        key,
        requestId,
        contextRevision: state.contextRevision,
        channelId: state.channelId ?? '',
        botId: state.botId ?? '',
        acceptedIds: new Set(request ? [] : responseId ? [responseId] : []),
        finalEvents: new Map(),
      };
      if (state.visible && state.channelId && state.botId) pendingStops.set(key, stop);
    },
    stopped(requestId: number | null, ids: string[], text: string) {
      const stop = [...pendingStops.values()].find((item) => item.requestId === requestId);
      if (!stop) {
        if (requestId === null || retiredStopRequests.has(requestId)) return;
        update(stopResponseRequest(getState(), requestId, ids, text, botName));
        return;
      }
      stop.result = { succeeded: true, responseIds: new Set(ids), text };
      if (stop.acceptedIds.size) resolveStop(stop);
    },
    stopFinished(requestId: number | null) {
      const stop = [...pendingStops.values()].find((item) => item.requestId === requestId);
      if (stop) {
        stop.result = { succeeded: false, responseIds: new Set(), text: '' };
        resolveStop(stop);
      } else {
        if (requestId === null || retiredStopRequests.has(requestId)) return;
        update(finishResponseStop(getState(), requestId, botName));
      }
    },
  };
}
