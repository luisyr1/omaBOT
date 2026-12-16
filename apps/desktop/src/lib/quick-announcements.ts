import type { Accepted, DaemonEvent } from './types';

type ResponsePhase = 'requested' | 'streaming';

interface ResponseCycle {
  channelId: string;
  messageId: string;
  botId: string;
  botName: string;
  phase: ResponsePhase;
  observedWorking: boolean;
}

type PendingTerminal =
  | { responseId: string; order: number; kind: 'event'; event: DaemonEvent }
  | { responseId: string; order: number; kind: 'stopped'; text: string };

interface PendingRequest {
  id: number;
  channelId: string;
  botId: string;
  contextRevision: number;
  terminals: PendingTerminal[];
  nextOrder: number;
  stopRequestedOrder?: number;
  stopResolved?: boolean;
  accepted?: Accepted;
  sendFailed?: boolean;
}

export interface ResponseAnnouncementState {
  channelId: string | null;
  botId: string | null;
  visible: boolean;
  responses: ResponseCycle[];
  currentResponseId: string | null;
  /** IDs discarded on a context change, cancel, or terminal event; late events stay ignored. */
  ignoredIds: string[];
  notice: { sequence: number; responseId: string; text: string; terminal: boolean } | null;
  nextSequence: number;
  contextRevision: number;
  nextRequestId: number;
  pendingRequest: PendingRequest | null;
}

export function responseAnnouncementState(
  channelId: string | null = null,
  visible = false,
  botId: string | null = null,
): ResponseAnnouncementState {
  return {
    channelId, botId, visible, responses: [], currentResponseId: null, ignoredIds: [], notice: null,
    nextSequence: 0, contextRevision: 0, nextRequestId: 1, pendingRequest: null,
  };
}

/** Marca el envío en curso para poder correlacionar eventos que llegan antes de su acuse. */
export function beginResponseRequest(
  state: ResponseAnnouncementState,
  channelId: string,
  botId: string,
): { state: ResponseAnnouncementState; requestId: number | null } {
  if (!state.visible || channelId !== state.channelId || botId !== state.botId) return { state, requestId: null };
  const id = state.nextRequestId;
  return { state: {
    ...state,
    nextRequestId: id + 1,
    pendingRequest: { id, channelId, botId, contextRevision: state.contextRevision, terminals: [], nextOrder: 0 },
  }, requestId: id };
}

export function requestResponseStop(
  state: ResponseAnnouncementState,
  requestId: number | null,
): ResponseAnnouncementState {
  const request = state.pendingRequest;
  if (requestId == null || request?.id !== requestId || request.stopRequestedOrder !== undefined) return state;
  return {
    ...state,
    pendingRequest: { ...request, stopRequestedOrder: request.nextOrder, nextOrder: request.nextOrder + 1 },
  };
}

export function stopResponseRequest(
  state: ResponseAnnouncementState,
  requestId: number | null,
  responseIds: string[],
  text: string,
  botName: (botId: string) => string,
): ResponseAnnouncementState {
  const request = state.pendingRequest;
  if (requestId == null) return state;
  if (!request || request.id !== requestId || request.contextRevision !== state.contextRevision) {
    // The acknowledgement may already have registered these IDs while api.stop was pending.
    // Close only still-open responses so an earlier terminal remains authoritative.
    let updated = state;
    for (const responseId of responseIds) {
      const response = updated.responses.find((item) => item.messageId === responseId
        && item.channelId === updated.channelId && item.botId === updated.botId);
      if (response) updated = closeResponse(updated, response, text);
    }
    return updated;
  }
  const stopOrder = request.stopRequestedOrder ?? request.nextOrder;
  let nextOrder = request.stopRequestedOrder === undefined ? request.nextOrder + 1 : request.nextOrder;
  const terminals = [...request.terminals];
  for (const responseId of responseIds) {
    const previous = terminals.findIndex((terminal) => terminal.responseId === responseId);
    if (previous >= 0 && terminals[previous].order < stopOrder) continue;
    const stopped: PendingTerminal = { responseId, order: stopOrder, kind: 'stopped', text };
    if (previous >= 0) terminals[previous] = stopped;
    else terminals.push(stopped);
  }
  const pendingRequest = { ...request, terminals, nextOrder, stopResolved: true };
  let updated: ResponseAnnouncementState = { ...state, pendingRequest };
  if (pendingRequest.accepted) {
    const accepted = pendingRequest.accepted;
    updated = expectResponses(updated, request.channelId, accepted, botName, request.id);
  } else if (pendingRequest.sendFailed) {
    updated = { ...updated, pendingRequest: null };
  }
  return updated;
}

export function finishResponseStop(
  state: ResponseAnnouncementState,
  requestId: number | null,
  botName: (botId: string) => string,
): ResponseAnnouncementState {
  const request = state.pendingRequest;
  if (requestId == null || request?.id !== requestId) return state;
  const pendingRequest = { ...request, stopResolved: true };
  let updated: ResponseAnnouncementState = { ...state, pendingRequest };
  if (pendingRequest.accepted) {
    updated = expectResponses(updated, request.channelId, pendingRequest.accepted, botName, request.id);
  } else if (pendingRequest.sendFailed) {
    updated = { ...updated, pendingRequest: null };
  }
  return updated;
}

export function abandonResponseRequest(
  state: ResponseAnnouncementState,
  requestId: number | null,
): ResponseAnnouncementState {
  return requestId != null && state.pendingRequest?.id === requestId
    ? { ...state, pendingRequest: null }
    : state;
}

function ignored(state: ResponseAnnouncementState, ids: string[]): string[] {
  return [...new Set([...state.ignoredIds, ...ids])];
}

function savePendingTerminal(state: ResponseAnnouncementState, event: DaemonEvent): ResponseAnnouncementState {
  const request = state.pendingRequest;
  if (!request || !pendingEventMatches(request, event)) return state;
  const messageId = event.type === 'message_created'
    ? event.message.id
    : event.type === 'message_done' || event.type === 'turn_cancelled' || event.type === 'error'
      ? event.message_id ?? null : null;
  if (!messageId) return state;
  if (request.terminals.some((terminal) => terminal.responseId === messageId)) return state;
  const terminal: PendingTerminal = { responseId: messageId, order: request.nextOrder, kind: 'event', event };
  return { ...state, pendingRequest: { ...request, terminals: [...request.terminals, terminal], nextOrder: request.nextOrder + 1 } };
}

export function responseAnnouncementContext(
  state: ResponseAnnouncementState,
  channelId: string | null,
  visible: boolean,
  botId: string | null,
): ResponseAnnouncementState {
  if (state.channelId === channelId && state.visible === visible && state.botId === botId) return state;
  return {
    ...state,
    channelId,
    botId,
    visible,
    responses: [],
    currentResponseId: null,
    ignoredIds: ignored(state, state.responses.map((response) => response.messageId)),
    notice: null,
    contextRevision: state.contextRevision + 1,
    pendingRequest: null,
  };
}

/** Registra solo respuestas que el envío confirmó que van a empezar. */
export function expectResponses(
  state: ResponseAnnouncementState,
  channelId: string,
  accepted: Accepted,
  botName: (botId: string) => string,
  requestId?: number | null,
): ResponseAnnouncementState {
  if (!state.visible || channelId !== state.channelId) return state;
  if (requestId != null && (state.pendingRequest?.id !== requestId
    || state.pendingRequest.contextRevision !== state.contextRevision)) return state;
  const pendingRequest = requestId != null && state.pendingRequest?.id === requestId
    && state.pendingRequest.contextRevision === state.contextRevision
    ? state.pendingRequest
    : null;
  const responders = accepted.responders?.length ? accepted.responders : [accepted];
  const matchingResponders = responders.filter((responder) => responder.bot_id === state.botId);
  let responses = state.responses;
  let currentResponseId = state.currentResponseId;
  for (const responder of matchingResponders) {
    if (state.ignoredIds.includes(responder.reply_id)) continue;
    const existing = responses.find((response) => response.messageId === responder.reply_id);
    if (existing) continue;
    responses = [...responses, {
      channelId,
      messageId: responder.reply_id,
      botId: responder.bot_id,
      botName: botName(responder.bot_id),
      phase: 'requested',
      observedWorking: false,
    }];
    if (currentResponseId === null) currentResponseId = responder.reply_id;
  }
  let confirmed = responses === state.responses && currentResponseId === state.currentResponseId
    ? state
    : { ...state, responses, currentResponseId };
  if (pendingRequest) {
    confirmed = { ...confirmed, pendingRequest: null };
    for (const responder of matchingResponders) {
      const terminal = pendingRequest.terminals
        .filter((item) => item.responseId === responder.reply_id)
        .sort((a, b) => a.order - b.order)[0];
      if (!terminal) continue;
      if (terminal.kind === 'stopped') {
        const response = confirmed.responses.find((item) => item.messageId === terminal.responseId);
        if (response) confirmed = closeResponse(confirmed, response, terminal.text);
      } else if (pendingEventMatches(pendingRequest, terminal.event)) {
        confirmed = announceResponseEvent(confirmed, terminal.event, botName);
      }
    }
  } else if (requestId != null && state.pendingRequest?.id === requestId) {
    confirmed = { ...confirmed, pendingRequest: null };
  }
  return confirmed;
}

function pendingEventMatches(request: PendingRequest, event: DaemonEvent): boolean {
  if (event.type === 'message_created') {
    return event.message.channel_id === request.channelId
      && event.message.author.kind === 'bot'
      && event.message.author.bot_id === request.botId;
  }
  if (event.type === 'message_done' || event.type === 'turn_cancelled') {
    return event.channel_id === request.channelId && event.bot_id === request.botId;
  }
  if (event.type === 'error') return event.bot_id === request.botId && event.message_id != null;
  return false;
}

function announce(
  state: ResponseAnnouncementState,
  responseId: string,
  text: string,
  terminal = false,
): ResponseAnnouncementState {
  return {
    ...state,
    currentResponseId: responseId,
    notice: { sequence: state.nextSequence, responseId, text, terminal },
    nextSequence: state.nextSequence + 1,
  };
}

function closeResponse(
  state: ResponseAnnouncementState,
  response: ResponseCycle,
  text: string,
): ResponseAnnouncementState {
  const closed = {
    ...state,
    responses: state.responses.filter((item) => item.messageId !== response.messageId),
    ignoredIds: ignored(state, [response.messageId]),
  };
  return state.currentResponseId === response.messageId
    ? { ...announce(closed, response.messageId, text, true), currentResponseId: null }
    : closed;
}

/** Traduce los sucesos del chat rápido a avisos; nunca expone los fragmentos de texto. */
export function announceResponseEvent(
  state: ResponseAnnouncementState,
  event: DaemonEvent,
  botName: (botId: string) => string,
): ResponseAnnouncementState {
  if (!state.visible) return state;

  if (event.type === 'error' && event.message_id && event.bot_id === state.botId) {
    const response = state.responses.find((item) => item.messageId === event.message_id
      && item.channelId === state.channelId && item.botId === state.botId);
    if (!response) return savePendingTerminal(state, event);
    const empty = event.message.startsWith('el motor terminó el turno sin texto de respuesta');
    return closeResponse(
      state,
      response,
      empty ? `${response.botName} terminó sin respuesta.` : `${response.botName} no pudo responder.`,
    );
  }

  if (event.type === 'message_delta' && event.channel_id === state.channelId) {
    if (state.ignoredIds.includes(event.message_id)) return state;
    const existing = state.responses.find((response) => response.messageId === event.message_id);
    if (!existing) return state;
    if (event.bot_id !== state.botId || existing.channelId !== state.channelId || existing.botId !== state.botId) return state;
    if (existing?.phase === 'streaming') return state;
    const response = existing ?? {
      channelId: event.channel_id,
      messageId: event.message_id,
      botId: event.bot_id,
      botName: botName(event.bot_id),
      phase: 'requested' as const,
    };
    const started = { ...response, phase: 'streaming' as const, observedWorking: true };
    const updated = {
      ...state,
      responses: [...state.responses.filter((item) => item.messageId !== event.message_id), started],
    };
    return state.currentResponseId === event.message_id
      ? announce(updated, event.message_id, `${response.botName} está respondiendo.`)
      : updated;
  }

  if (event.type === 'message_created' && event.message.channel_id === state.channelId) {
    if (event.message.author.kind !== 'bot' || event.message.author.bot_id !== state.botId) return state;
    if (!state.responses.some((response) => response.messageId === event.message.id)) {
      return savePendingTerminal(state, event);
    }
    const response = state.responses.find((item) => item.messageId === event.message.id);
    if (!response || response.channelId !== state.channelId || response.botId !== state.botId || response.phase !== 'requested') return state;
    const text = event.message.text.trim() ? 'Respuesta recibida.' : `${response.botName} terminó sin respuesta.`;
    if (state.currentResponseId !== response.messageId) {
      return { ...state, responses: state.responses.filter((item) => item.messageId !== response.messageId), ignoredIds: ignored(state, [response.messageId]) };
    }
    return closeResponse(state, response, text);
  }

  if ((event.type === 'message_done' || event.type === 'turn_cancelled') && event.channel_id === state.channelId) {
    if (event.bot_id !== state.botId) return state;
    if (!state.responses.some((response) => response.messageId === event.message_id)) {
      return savePendingTerminal(state, event);
    }
    const response = state.responses.find((item) => item.messageId === event.message_id);
    if (!response || response.channelId !== state.channelId || response.botId !== state.botId) return state;
    if (event.type === 'turn_cancelled') {
      return closeResponse(state, response, `${response.botName} dejó de responder.`);
    }
    if (response.phase === 'requested') {
      return closeResponse(
        state,
        response,
        event.text.trim() ? 'Respuesta recibida.' : `${response.botName} terminó sin respuesta.`,
      );
    }
    return closeResponse(
      state,
      response,
      event.text.trim() ? `${response.botName} terminó de responder.` : `${response.botName} terminó sin respuesta.`,
    );
  }

  return state;
}

/** Resuelve con cautela un ciclo cuando solo llegó un estado de bot sin identidad. */
export function finishResponseForIdleBotState(
  state: ResponseAnnouncementState,
  botId: string,
  botName: (botId: string) => string,
): ResponseAnnouncementState {
  const response = state.responses.find((item) => item.messageId === state.currentResponseId
    && item.channelId === state.channelId && item.botId === botId && botId === state.botId
    && item.observedWorking);
  if (!response) return state;
  return closeResponse(
    state,
    response,
    `${response.botName} ha terminado sin respuesta.`,
  );
}

/** Registra actividad posterior al acuse sin fingir que ya llegó un fragmento. */
export function observeResponseWork(
  state: ResponseAnnouncementState,
  botId: string,
): ResponseAnnouncementState {
  const response = state.responses.find((item) => item.messageId === state.currentResponseId
    && item.channelId === state.channelId && item.botId === botId && botId === state.botId);
  if (!response || response.observedWorking) return state;
  return {
    ...state,
    responses: state.responses.map((item) => item.messageId === response.messageId
      ? { ...item, observedWorking: true }
      : item),
  };
}
