<script module lang="ts">
  import { SvelteMap } from 'svelte/reactivity';

  let nextChatInstanceId = 0;
  // La consulta puede seguir pendiente cuando se vuelve a montar el chat.
  const pendingAsides = new SvelteMap<string, { revision: number }>();
  const asideEditors = new Set<(channel: string, sent: string) => void>();
</script>

<script lang="ts">
  import { mount, onMount, tick, unmount, untrack } from 'svelte';
  import { innerWidth } from 'svelte/reactivity/window';
  import { api } from './api';
  import { isWeb } from './transport';
  import Attachments from './Attachments.svelte';
  import BotMention from './BotMention.svelte';
  import ChannelPages from './ChannelPages.svelte';
  import ChannelCluster from './ChannelCluster.svelte';
  import Mascot from './Mascot.svelte';
  import QuestionCard from './QuestionCard.svelte';
  import BriefCard from './BriefCard.svelte';
  import { lookFor, nameOf } from './look';
  import { accentOutline } from './pet';
  import { filePathLinks } from './library-view';
  import { linkParts, renderMarkdown } from './markdown';
  import { activeDispatchId, channelWaiting, chatDispatches, chatRows, directRecipient, followsChatEnd, isAwaitingBot, mentionParts, orientAction, presentSystemNotice, questionRoute, shouldFollowChatEnd } from './chat-layout';
  import { replaceSuggestionText, requestSuggestion } from './chat-suggestions';
  import { STATE_LABELS } from './mascot';
  import { when } from './tasks';
  import { DOUBLE_ESC_MS, secondEsc } from './stop';
  import { humanSize, store } from './store.svelte';
  import { botLabel } from './templates.svelte';
  import {
    CAP_COORDINATION,
    EFFORT_LABELS,
    EFFORT_LEVELS,
    isGroupMode,
    type Bot,
    type QueuedMessage,
    type SendMode,
  } from './types';
  import { cacheExpiry, contextMeter, countdown, fmtTokens } from './usage';
  import { QUICK_REACTIONS, compactionNotice, excerpt, insertQuote, isConversationSeparator, messageTime, messageTimeFull, segments, snoozeLabel, snoozeOptions } from './chat';
  import type { PendingSend } from './chat';
  import { retryOffered } from './turn-retry';
  import type { UiMessage } from './store.svelte';

  let { panelOpen = false, onTogglePanel }: {
    panelOpen?: boolean; onTogglePanel?: () => void;
  } = $props();
  let connectionBusy = $state(false);
  let connectionMessage = $state('');
  let commandMessage = $state('');
  const mentionListId = `chat-${++nextChatInstanceId}-mention-list`;

  // Bot con el que se habla aquí: el del canal directo o el principal.
  const coord = $derived(store.activeBot);
  const coordState = $derived(store.stateOf(coord?.id));
  const showingPages = $derived(store.pagesChannel !== null && store.pagesChannel === store.channel?.id);
  $effect(() => {
    if (store.pagesChannel !== store.channel?.id || store.focusMessage) store.pagesChannel = null;
  });
  const isDm = $derived(!!store.channel?.bot_id);
  /** Chat de grupo: un canal del equipo con un modo en el que responden varios. */
  const groupMode = $derived(!isDm && isGroupMode(store.channel?.reply_mode));
  const isCoordView = $derived(isDm || (store.current === 'general' && !groupMode));
  /** Bots del canal (en un directo, ninguno: las menciones no cambian nada). */
  const members = $derived(isDm ? [] : store.membersOf(store.channel));
  const hasTeammate = $derived(
    store.connected && store.status !== null && store.teamLoad === 'ready'
      && members.some((bot) => bot.id !== coord?.id),
  );
  const mentionNames = $derived([...new Set([...members.map((bot) => bot.name), 'todos'])].sort((a, b) => b.length - a.length));
  function mentionedBot(label: string, bots: readonly Bot[] = members) {
    const name = label.replace(/^@/, '');
    return bots.find((bot) => fold(bot.name) === fold(name));
  }
  /** Hidrata los marcadores de Markdown con la misma chapa interactiva de menciones. */
  function upgradeMentions(node: HTMLElement, initialBots: readonly Bot[]) {
    let bots = initialBots;
    const mounted = new Map<HTMLElement, ReturnType<typeof mount>>();
    const hydrate = () => {
      for (const [host, component] of mounted) {
        if (!node.contains(host)) {
          void unmount(component);
          mounted.delete(host);
        }
      }
      for (const placeholder of node.querySelectorAll<HTMLElement>('.mention-pill')) {
        const bot = mentionedBot(placeholder.textContent ?? '', bots);
        if (!bot) continue;
        const host = document.createElement('span');
        placeholder.replaceWith(host);
        mounted.set(host, mount(BotMention, {
          target: host,
          props: { bot, onOpen: () => void store.openBot(bot) },
        }));
      }
    };
    const observer = new MutationObserver(hydrate);
    observer.observe(node, { childList: true, subtree: true });
    hydrate();
    return {
      update(next: readonly Bot[]) { bots = next; hydrate(); },
      destroy() {
        observer.disconnect();
        for (const component of mounted.values()) void unmount(component);
        mounted.clear();
      },
    };
  }
  const dispatches = $derived(chatDispatches(store.chatDispatches, store.channel?.bot_id, store.front?.id, store.current === 'general'));
  const rows = $derived(chatRows(store.thread, dispatches));
  let packTrialCard = $state<HTMLElement>();
  $effect(() => {
    const trial = store.packTrial;
    if (!trial || trial.channel_id !== store.channel?.id) return;
    void tick().then(() => {
      if (store.packTrial === trial && store.channel?.id === trial.channel_id) {
        packTrialCard?.scrollIntoView({ block: 'nearest' });
        packTrialCard?.focus();
      }
    });
  });
  const dispatchStatus = {
    running: 'En curso', done: 'Terminado', blocked: 'Bloqueado', failed: 'Fallido',
    missing: 'Sin informe', cancelled: 'Cancelado',
  };
  /** Mantiene una sola mascota animada por bot aunque haya varios encargos visibles. */
  function dispatchMascot(d: (typeof dispatches)[number], botId: string | undefined) {
    if (!botId || d.state !== 'running') return { state: 'idle' as const, animated: false };
    const active = activeDispatchId(store.chatDispatches, botId) === d.id;
    const state = store.stateOf(botId);
    return {
      state: active ? state : 'idle' as const,
      animated: active && ['listening', 'thinking', 'working', 'waiting_approval'].includes(state),
    };
  }
  function botRoute(message: UiMessage) {
    const recipient = directRecipient(message, store.channel?.bot_id);
    if (!message.bot_id || !recipient) return undefined;
    const senderBot = store.botById(message.bot_id);
    const recipientBot = store.botById(recipient);
    if (!senderBot || !recipientBot) return undefined;
    // El tipo de encargo pertenece a la fila del intento, no a mensajes cercanos.
    return { senderBot, recipientBot };
  }
  function dispatchName(bot: Bot | undefined, missing: string) {
    return bot?.name || missing;
  }
  /** Quién responde sin mención, según el modo del canal. */
  const whoAnswers = $derived.by(() => {
    const c = nameOf(coord);
    switch (store.channel?.reply_mode) {
      case 'mentioned':
        return `Responden los que menciones con @nombre; si no, ${c}`;
      case 'all':
        return 'Responden todos, por turnos';
      case 'coordinator':
        return hasTeammate && store.channel.max_bot_replies !== 0
          ? `${c} responde o pasa el mensaje a otro miembro`
          : `Coordina ${c}`;
      case 'auto':
        return `Elige quién responde; si duda, ${c}`;
      default:
        return `Responde ${c}; menciona a otro con @nombre`;
    }
  });
  /** Hablamos con el principal en un canal del equipo. */
  const isFront = $derived(!!coord?.is_front && !isDm);
  const coordinates = $derived(!!coord?.capabilities?.includes(CAP_COORDINATION));

  const subtitle = $derived.by(() => {
    if (!store.connected) return 'sin conexión con omabotd';
    const what: Record<string, string> = {
      idle: 'te escucha',
      listening: 'te está escuchando',
      thinking: 'pensando…',
      working: 'trabajando…',
      waiting_approval: 'espera tu decisión',
      blocked: 'bloqueado',
      error: 'algo ha fallado',
      celebrating: '¡celebrando!',
      sleeping: 'durmiendo',
    };
    const role = isFront ? 'Interlocutor principal' : botLabel(coord);
    const extra = !isFront && coord?.model ? ` · ${coord.model}` : '';
    return `${role}${extra} · ${what[coordState] ?? STATE_LABELS[coordState]}`;
  });

  // Medidor de contexto (#38): lo que ocupa la conversación en el último turno, si el motor
  // lo informa (Claude Code, API compatibles, ACP).
  $effect(() => {
    if (isCoordView && coord && store.channel && store.connected) void store.loadLastUsage(coord.id, store.channel.id);
  });
  const context = $derived(
    isCoordView && coord && store.channel ? contextMeter(store.lastUsage[`${coord.id}:${store.channel.id}`]) : null,
  );
  // Caché del prompt (#368): cuánto le queda tras el último turno. Si se pasa, el siguiente
  // mensaje vuelve a pagar todo el contexto.
  const cacheUntil = $derived(
    isCoordView && coord && store.channel ? cacheExpiry(store.lastUsage[`${coord.id}:${store.channel.id}`]) : null,
  );
  let nowMs = $state(Date.now());
  $effect(() => {
    if (!store.visible || cacheUntil == null) return;
    const now = Date.now();
    nowMs = now;
    if (cacheUntil <= now) return;
    const t = setInterval(() => {
      nowMs = Date.now();
      if (nowMs >= cacheUntil) clearInterval(t);
    }, 1000);
    return () => clearInterval(t);
  });
  const cacheLeft = $derived(cacheUntil != null ? countdown(cacheUntil, nowMs) : null);
  // Esfuerzo solo para el próximo mensaje (#370); vacío: el del bot.
  let effort = $state('');
  const contextTitle = $derived(
    context
      ? `Contexto del último turno${context.model ? ` (${context.model})` : ''}: ${fmtTokens(context.used)} tokens` +
          (context.window ? ` de ${fmtTokens(context.window)}` : ' (el motor no dice el tamaño de su ventana)')
      : '',
  );

  function openMessagePath(message: UiMessage, path: string) {
    if (!message.bot_id) return;
    void api.openBotLibraryFile(message.bot_id, { source: 'message_path', message_id: message.id, path })
      .catch((err) => (store.notice = `No se pudo abrir el fichero: ${err}`));
  }

  /** Nueva conversación con el bot de esta vista (#378): olvida la sesión de su motor aquí;
   * el historial queda arriba del separador y conserva su memoria, ficheros y rutinas. */
  function newConversation() {
    if (!coord) return;
    void store.newConversation(coord.id, store.channel?.id);
  }

  let compactBusy = $state(false);
  let thresholdLoaded = $state(false);
  $effect(() => {
    const botId = coord?.id;
    thresholdLoaded = false;
    if (!botId || !isCoordView || !store.connected) return;
    let current = true;
    void api.compactionThreshold(botId).then(() => {
      if (current) thresholdLoaded = true;
    }).catch(() => { /* Un daemon anterior todavía no compacta. */ });
    return () => { current = false; };
  });

  async function changeCompaction(action: () => Promise<unknown>) {
    if (compactBusy) return;
    compactBusy = true;
    try {
      await action();
    } catch (err) {
      store.notice = `No se pudo cambiar la compactación: ${err}`;
    } finally {
      compactBusy = false;
    }
  }

  // Solo la última compactación de este bot, antes de que responda en la sesión nueva.
  function canUndoCompact(message: UiMessage, botId: string, index: number) {
    return !store.thread.slice(index + 1).some((next) =>
      (next.bot_id === botId && next.created_at_ms >= message.created_at_ms)
      || compactionNotice(next)?.botId === botId || isConversationSeparator(next));
  }

  /** Abre la sesión del motor del bot de esta vista en la terminal (#313). */
  function openTerminal() {
    if (!coord) return;
    api
      .openTerminal(coord.id, store.channel?.id)
      .catch((err) => (store.notice = `No se pudo abrir la terminal: ${err}`));
  }

  let text = $state('');
  /** Mensaje al que responde lo que se escribe (#382). */
  let replyTo = $state<string | undefined>(undefined);
  /** Sugerencia pendiente de elección cuando el compositor ya tiene trabajo. */
  let pendingSuggestion = $state<string | null>(null);
  /** Chat al que pertenecen `text` y `replyTo` (cada chat tiene su borrador, #384). */
  let draftChannel: string | undefined;
  let sendingMessage = $state(false);
  const sending = $derived(sendingMessage || (!!store.channel && pendingAsides.has(store.channel.id)));

  // Al cambiar de chat, su borrador al compositor.
  $effect(() => {
    const id = store.channel?.id;
    untrack(() => {
      if (id === draftChannel) return;
      draftChannel = id;
      pendingSuggestion = null;
      const d = store.draftOf(id);
      text = d?.text ?? '';
      replyTo = d?.replyTo;
      void tick().then(autosize);
    });
  });

  // Un mensaje preparado desde fuera (p. ej. «Pedírselo a Coordi» en «Te necesita», #760) para el
  // chat ya abierto: llega al compositor solo si está vacío; lo escrito por la persona no se pisa.
  $effect(() => {
    const d = store.draftOf(store.channel?.id);
    untrack(() => {
      if (!d?.text.trim() || store.channel?.id !== draftChannel || text.trim()) return;
      text = d.text;
      replyTo = d.replyTo;
      void tick().then(autosize);
    });
  });

  /** Una edición cuenta aunque se reescriba el mismo texto. La cita va aparte. */
  function persist(change: 'text' | 'reply' = 'text') {
    if (!draftChannel) return;
    const pending = pendingAsides.get(draftChannel);
    if (pending && change === 'text') pending.revision++;
    store.setDraft(draftChannel, text, replyTo);
  }

  /** Mensaje del hilo por id. */
  function msgById(id: string | undefined): UiMessage | undefined {
    return id ? store.thread.find((m) => m.id === id) : undefined;
  }

  /** Quién escribió un mensaje, para personas. */
  function authorOf(m: UiMessage | undefined): string {
    if (!m) return 'un mensaje anterior';
    if (m.system) return 'omaBOT';
    if (m.bot_id === null) return 'Tú';
    return store.botById(m.bot_id)?.name ?? 'Bot desconocido';
  }

  const replyMsg = $derived(msgById(replyTo));

  /** Responder a un mensaje: la tira sobre el compositor. */
  function replyToMsg(m: UiMessage) {
    replyTo = m.id;
    persist('reply');
    input?.focus();
  }

  function cancelReply() {
    replyTo = undefined;
    persist('reply');
    input?.focus();
  }

  /** Salta al mensaje al que responde otro (si está cargado). */
  function jumpTo(id: string) {
    if (msgById(id)) store.focusMessage = id;
  }

  // ── Citar texto seleccionado (#382) ──
  /** Selección dentro de un mensaje y dónde enseñar «Citar». */
  let quoteSel = $state<{ id: string; text: string; x: number; y: number } | null>(null);
  let mainEl: HTMLElement | undefined = $state();

  function onSelect() {
    const sel = window.getSelection();
    const passage = sel?.toString().trim() ?? '';
    if (!sel || !passage || sel.rangeCount === 0 || !mainEl) {
      quoteSel = null;
      return;
    }
    const range = sel.getRangeAt(0);
    const node = range.commonAncestorContainer;
    const el = (node instanceof Element ? node : node.parentElement)?.closest('[data-msg]');
    const id = el?.getAttribute('data-msg');
    if (!el || !id || !scroller?.contains(el)) {
      quoteSel = null;
      return;
    }
    const r = range.getBoundingClientRect();
    const box = mainEl.getBoundingClientRect();
    quoteSel = { id, text: passage, x: r.left + r.width / 2 - box.left, y: r.top - box.top };
  }

  async function quote() {
    if (!quoteSel) return;
    const m = msgById(quoteSel.id);
    text = insertQuote(text, quoteSel.text, m && !m.system ? authorOf(m) : undefined);
    if (m && !m.streaming) replyTo = m.id;
    quoteSel = null;
    window.getSelection()?.removeAllRanges();
    persist();
    await tick();
    autosize();
    input?.focus();
    input?.setSelectionRange(text.length, text.length);
  }

  // ── Reacciones (#379) ──
  /** Mensaje con el selector de reacciones abierto. */
  let picking = $state<string | null>(null);

  function react(m: UiMessage, emoji: string) {
    picking = null;
    void store.toggleReaction(m.id, emoji);
  }

  // ── Envíos sin confirmar (#384) ──
  async function editFailed(pending: PendingSend) {
    if (!store.editSend(pending)) return;
    const d = store.draftOf(draftChannel);
    text = d?.text ?? '';
    replyTo = d?.replyTo;
    await tick();
    autosize();
    input?.focus();
  }

  /** «Enviar de nuevo»: confirmado, su botón desaparece; el foco pasa al campo, no a la página. */
  async function retryFailed(pending: PendingSend) {
    const sending = store.retrySend(pending);
    // Mientras sale, la fila cambia a «Enviando…» y su botón desaparece: el foco pasa al campo,
    // no a la página, sin esperar al acuse.
    await tick();
    if (!document.activeElement || document.activeElement === document.body) input?.focus();
    if (!(await sending)) return;
    await tick();
    if (!document.activeElement || document.activeElement === document.body) input?.focus();
  }

  /**
   * «Reintentar» un turno sin respuesta: sale una vez aunque se pulse dos veces; aceptado, su
   * botón desaparece y el foco pasa al campo (con lo que hubiera escrito), no a la página.
   */
  async function retryTurn(id: string) {
    await store.retryTurn(id);
    await tick();
    if (!document.activeElement || document.activeElement === document.body) input?.focus();
  }

  /**
   * Cancela el turno de un mensaje que sigue llegando (#86): su id es el del turno. Sale una vez
   * aunque se pulse dos veces; al lograrse, el evento `turn_cancelled` remata el mensaje como
   * cancelado y el botón desaparece.
   */
  let cancelling = $state<Record<string, boolean>>({});
  async function cancelMessageTurn(m: UiMessage) {
    if (!store.connected || cancelling[m.id]) return;
    cancelling[m.id] = true;
    try {
      await api.cancelTurn({ turn_id: m.id });
    } catch (e) {
      store.notice = `No se pudo cancelar el turno: ${e}`;
    } finally {
      cancelling[m.id] = false;
    }
  }

  /** Mensaje que el bot de la tarjeta está escribiendo ahora: su id es el de su turno (#86). */
  const activeTurn = $derived(coord ? store.thread.find((m) => m.streaming && m.bot_id === coord.id) : undefined);
  /**
   * Cancela solo el turno en curso del bot de la tarjeta (#86). Los mensajes de la persona que
   * esperan en cola son otros turnos y siguen su curso.
   */
  let cancellingBot = $state(false);
  async function cancelBotTurn() {
    if (!store.connected || !activeTurn || cancellingBot) return;
    cancellingBot = true;
    try {
      await api.cancelTurn({ turn_id: activeTurn.id });
    } catch (e) {
      store.notice = `No se pudo cancelar el turno: ${e}`;
    } finally {
      cancellingBot = false;
    }
  }

  /** «Descartar»: la fila desaparece con su botón; el foco pasa al campo, no a la página. */
  async function discardFailed(pending: PendingSend) {
    store.discardSend(pending);
    await tick();
    if (!document.activeElement || document.activeElement === document.body) input?.focus();
  }

  // ── Posponer y archivar (#381) ──
  let snoozeOpen = $state(false);
  const snooze = $derived(store.snoozeOf(store.channel?.id));
  const snoozeChoices = $derived(snoozeOpen ? snoozeOptions(new Date()) : []);

  function doSnooze(until: number | null, archive = false) {
    snoozeOpen = false;
    if (store.channel) void store.snooze(store.channel.id, until, archive);
  }
  /** Bots en pleno turno que se pueden parar: el de la vista o, en un canal, sus miembros. */
  const isBusy = (b: Bot) => ['thinking', 'working', 'waiting_approval'].includes(store.stateOf(b.id));
  const busyBots = $derived(isCoordView ? (coord && isBusy(coord) ? [coord] : []) : members.filter(isBusy));
  const busy = $derived(busyBots.length > 0);
  /** Con el bot ocupado (#357) se elige qué hacer con el mensaje; en los chats de grupo, no. */
  const chooseMode = $derived(busy && !groupMode);
  const waitingBots = $derived(isDm ? (coord ? [coord] : []) : members);
  const waiting = $derived(channelWaiting(
    store.connected, store.channel?.id, waitingBots.map((b) => b.id), store.thread, store.channelQueue,
  ));
  const phaseBot = $derived(store.botById(waiting.replies[0]?.botId));
  const orientTarget = $derived(
    store.connection.capabilities?.includes('orient_turn') && !groupMode && waiting.replies.length === 1 && store.channel
      ? { channel: store.channel.id, bot: waiting.replies[0].botId, turn: waiting.replies[0].id }
      : null,
  );
  let orientHint = $state(false);
  $effect(() => {
    void store.current;
    if (!orientTarget) orientHint = false;
  });

  async function orient(target: NonNullable<typeof orientTarget>) {
    const draft = text;
    const responseTo = replyTo;
    const action = orientAction(
      store.connected && store.channel?.id === target.channel,
      sending, !!draft.trim(), store.channelDrafts.length > 0,
    );
    if (action === 'focus') {
      orientHint = true;
      input?.focus();
      return;
    }
    if (action !== 'send') return;
    sendingMessage = true;
    orientHint = false;
    try {
      await api.orientTurn(target.channel, target.bot, target.turn, draft.trim(), responseTo);
      if (draftChannel === target.channel && text === draft && replyTo === responseTo) {
        text = '';
        replyTo = undefined;
        persist();
      }
    } catch (error) {
      store.notice = `No se pudo orientar el turno: ${error}`;
    } finally {
      sendingMessage = false;
      if (draftChannel === target.channel) {
        await tick();
        autosize();
        input?.focus();
      }
    }
  }
  /** Mensaje en cola que se está editando. */
  let editing = $state<{ id: string; text: string } | null>(null);

  function queueWho(q: QueuedMessage): string {
    if (q.origin === 'human') return q.urgent ? 'Tú · el primero' : 'Tú';
    if (q.origin === 'api') return 'API local';
    return q.origin === 'bot' ? 'Otro bot' : 'Aviso';
  }

  const canSendNow = $derived(store.connected && !!store.connection.capabilities?.includes('send_queued_now'));
  let sendingNow = $state<string | null>(null);
  async function sendNow(q: QueuedMessage) {
    if (sendingNow) return;
    sendingNow = q.id;
    await store.sendQueuedNow(q);
    sendingNow = null;
  }

  async function saveEdit(q: QueuedMessage) {
    if (!editing || editing.id !== q.id) return;
    const t = editing.text.trim();
    if (!t) return;
    if (await store.editQueued(q, t)) editing = null;
  }

  /** Para a los bots ocupados de esta vista sin pasar por la cola, en cascada (#358). */
  function stopBusy() {
    escArmedAt = null;
    busyBots.forEach((b) => store.cancel(b.id));
  }
  /** Primer Esc con un bot ocupado: el segundo, dentro del plazo, lo para. */
  let escArmedAt = $state<number | null>(null);
  let escTimer: ReturnType<typeof setTimeout> | undefined;
  function onEsc() {
    const now = Date.now();
    if (secondEsc(escArmedAt, now)) {
      stopBusy();
      return;
    }
    escArmedAt = now;
    if (escTimer) clearTimeout(escTimer);
    escTimer = setTimeout(() => (escArmedAt = null), DOUBLE_ESC_MS);
  }
  let scroller: HTMLDivElement | undefined = $state();
  let input: HTMLTextAreaElement | undefined = $state();
  let stick = true;

  function onScroll() {
    if (!scroller) return;
    stick = followsChatEnd(scroller.scrollTop, scroller.clientHeight, scroller.scrollHeight);
  }

  // Seguir el final mientras llegan mensajes y deltas (si no se ha subido a leer).
  $effect(() => {
    const last = store.thread[store.thread.length - 1];
    void store.thread.length;
    void last?.text;
    void last?.tool;
    void store.channelQuestions.length;
    void rows.length;
    void waiting.visible;
    const viewport = scroller;
    if (viewport && shouldFollowChatEnd(stick, !!store.focusMessage)) {
      void tick().then(() => {
        if (viewport === scroller && shouldFollowChatEnd(stick, !!store.focusMessage)) {
          viewport.scrollTo({ top: viewport.scrollHeight });
        }
      });
    }
  });

  $effect(() => {
    void store.current;
    stick = true;
    orientHint = false;
    input?.focus();
  });

  // Saltar a un mensaje (resultado de búsqueda, #129): va después de los efectos de arriba
  // para que su desplazamiento gane al de «seguir el final».
  let flash = $state<string | null>(null);
  let flashTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const id = store.focusMessage;
    void store.thread.length;
    if (!id || !store.thread.some((m) => m.id === id)) return;
    stick = false;
    void tick().then(() =>
      requestAnimationFrame(() => {
        const el = scroller?.querySelector(`[data-msg="${CSS.escape(id)}"]`);
        if (!el) return;
        el.scrollIntoView({ block: 'center' });
        store.focusMessage = null;
        flash = id;
        clearTimeout(flashTimer);
        flashTimer = setTimeout(() => (flash = null), 2600);
      }),
    );
  });

  const SUGGESTIONS = $derived(
    isFront
      ? ['Explícame omaBOT con un ejemplo', 'Investiga una forma sencilla de organizar la semana', 'Redacta un mensaje breve para mi equipo']
      : ['Preséntate en una frase', '¿Qué sabes hacer?', '¿Cuáles son tus reglas de trabajo?'],
  );

  async function retryConnection() {
    if (connectionBusy) return;
    connectionBusy = true;
    connectionMessage = '';
    try {
      store.connection = await api.connection();
      if (store.connected) {
        await store.reload();
        connectionMessage = 'Conexión recuperada.';
      } else {
        connectionMessage = 'Aún no se ha conectado. omaBOT volverá a intentarlo automáticamente.';
      }
    } catch {
      connectionMessage = 'No se pudo consultar la conexión. omaBOT seguirá intentándolo automáticamente.';
    } finally {
      connectionBusy = false;
    }
  }

  // Ruta completa: recién instalado, la terminal puede no tener aún ~/.local/bin en PATH.
  const INSTALL_SERVICE = '"$HOME/.local/bin/omabot" service install';
  const START_SERVICE = '"$HOME/.local/bin/omabot" service enable --ahora';

  async function copyStartCommand(command: string) {
    try {
      await navigator.clipboard.writeText(command);
      commandMessage = 'Orden copiada. Pégala en una terminal.';
    } catch {
      commandMessage = 'Selecciona la orden y cópiala para pegarla en una terminal.';
    }
  }

  let suggestionConfirm = $state<HTMLElement>();
  let cancelSuggestion = $state<HTMLButtonElement>();

  // Respondida, la tarjeta de una pregunta desaparece con el foco dentro: pasa al campo del
  // mensaje, no a la página.
  $effect.pre(() => {
    const ids = store.channelQuestions.map((q) => q.id);
    const card = document.activeElement?.closest<HTMLElement>('[data-question]');
    if (card?.dataset.question && !ids.includes(card.dataset.question)) input?.focus();
  });

  $effect.pre(() => {
    if (store.connected || !pendingSuggestion) return;
    if (suggestionConfirm?.contains(document.activeElement)) input?.focus();
    pendingSuggestion = null;
  });

  function suggest(s: string, event: MouseEvent) {
    // El envío local puede terminar antes del segundo clic. El teclado usa detail 0.
    if (event.detail > 1 || !store.connected || sending || pendingSuggestion) return;
    requestSuggestion(s, {
      text,
      replyTo,
      attachments: store.channelDrafts,
      uploading: store.uploading || store.hasPendingClipboardPaste(draftChannel),
    },
    (suggestion) => {
      text = suggestion;
      void submit();
    },
    (suggestion) => {
      pendingSuggestion = suggestion;
      void tick().then(() => cancelSuggestion?.focus());
    });
  }

  async function replaceDraftWithSuggestion() {
    if (!pendingSuggestion) return;
    const updated = replaceSuggestionText({
      text,
      replyTo,
      attachments: store.channelDrafts,
      uploading: store.uploading || store.hasPendingClipboardPaste(draftChannel),
    }, pendingSuggestion);
    text = updated.text;
    replyTo = updated.replyTo;
    pendingSuggestion = null;
    persist();
    await tick();
    autosize();
    input?.focus();
  }

  /** Hay algo que enviar: texto o adjuntos ya subidos (y ninguno a medias). */
  /** Sin conexión también se puede «enviar»: queda como fallido con «Reintentar» (#384). */
  const canSend = $derived(
    !sending && !store.uploading && !store.hasPendingClipboardPaste(draftChannel)
      && (!!text.trim() || store.channelDrafts.some((d) => d.status === 'ready')),
  );

  // ── Adjuntos: pegar, arrastrar y el clip ──
  let picker: HTMLInputElement | undefined = $state();
  let dragging = $state(0);

  function filesOf(dt: DataTransfer | null): File[] {
    if (!dt) return [];
    const files = Array.from(dt.files ?? []);
    if (files.length) return files;
    // Algunos motores web solo los dan como `items`.
    return Array.from(dt.items ?? [])
      .filter((i) => i.kind === 'file')
      .map((i) => i.getAsFile())
      .filter((f): f is File => !!f);
  }

  async function onPaste(e: ClipboardEvent) {
    const files = filesOf(e.clipboardData);
    if (files.length) {
      e.preventDefault();
      store.addFiles(files);
      return;
    }
    // WebKitGTK puede no entregar la imagen del portapapeles de Wayland (una captura de grim
    // o hyprshot): si el pegado no trae texto, se le pide a omabotd por `wl-paste`.
    // En la versión web no hay `wl-paste`: el navegador ya entrega lo que tiene.
    if (isWeb()) return;
    const types = Array.from(e.clipboardData?.types ?? []);
    if (types.includes('text/plain') || types.includes('text/html')) return;
    e.preventDefault();
    const channelId = store.channel?.id;
    if (!channelId) return;
    store.beginClipboardPaste(channelId);
    try {
      const a = await store.pasteClipboardImage(channelId);
      if (!a && types.length === 0) store.notice = 'El portapapeles no tiene texto ni imagen.';
    } catch (err) {
      store.notice = `No se pudo pegar la imagen: ${err}`;
    } finally {
      store.endClipboardPaste(channelId);
    }
  }

  function onDragEnter(e: DragEvent) {
    if (!Array.from(e.dataTransfer?.types ?? []).includes('Files')) return;
    e.preventDefault();
    if (!showingPages) dragging++;
  }

  function onDragOver(e: DragEvent) {
    if (!Array.from(e.dataTransfer?.types ?? []).includes('Files')) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = showingPages ? 'none' : 'copy';
  }

  function onDragLeave() {
    dragging = Math.max(0, dragging - 1);
  }

  function onDrop(e: DragEvent) {
    const files = filesOf(e.dataTransfer);
    dragging = 0;
    if (!files.length) return;
    e.preventDefault();
    if (showingPages) return;
    store.addFiles(files);
    input?.focus();
  }

  function onPick() {
    if (picker?.files?.length) store.addFiles(Array.from(picker.files));
    if (picker) picker.value = '';
    input?.focus();
  }

  /** `/btw <pregunta>` (o `/aparte`): pregunta lateral al bot de este chat (#362). */
  const ASIDE = /^\/(btw|aparte)\s+([\s\S]+)$/i;
  const asides = $derived(store.sideQuestions.filter((q) => q.bot_id === coord?.id));

  onMount(() => {
    const clearAside = (channel: string, sent: string) => {
      if (draftChannel !== channel || text !== sent) return;
      text = '';
      void tick().then(autosize);
    };
    asideEditors.add(clearAside);
    return () => { asideEditors.delete(clearAside); };
  });

  async function submit(e?: Event, mode: SendMode = 'queue') {
    e?.preventDefault();
    if (sending) return;
    const t = text.trim();
    const aside = t.match(ASIDE);
    if (aside && coord && store.connected) {
      const channel = draftChannel;
      if (!channel) return;
      const sent = text;
      const pending = { revision: 0 };
      pendingAsides.set(channel, pending);
      try {
        const accepted = await store.askAside(coord.id, aside[2].trim());
        if (pending.revision !== 0) return;
        const draft = store.draftOf(channel);
        if (draft?.text !== sent) return;
        if (accepted) {
          store.setDraft(channel, '', draft.replyTo);
          for (const clear of asideEditors) clear(channel, sent);
        }
        if (draftChannel === channel) input?.focus();
      } finally {
        pendingAsides.delete(channel);
      }
      return;
    }
    if (!canSend) return;
    sendingMessage = true;
    stick = true;
    if (await store.send(t, mode, replyTo, effort)) {
      text = '';
      replyTo = undefined;
      effort = '';
    }
    sendingMessage = false;
    await tick();
    autosize();
    input?.focus();
  }

  // ── Autocompletado de @menciones ──
  /** `@` que se está escribiendo justo antes del cursor: dónde empieza y lo que va detrás. */
  let mention = $state<{ start: number; query: string } | null>(null);
  let mentionIndex = $state(0);
  /** Minúsculas y sin tildes, para comparar nombres. */
  const fold = (s: string) =>
    s
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase();
  const mentionOptions = $derived.by(() => {
    if (!mention || !members.length) return [];
    const q = fold(mention.query);
    const opts: { id: string; label: string; bot?: Bot; skill?: string }[] = members.map((b) => ({
      id: `${mentionListId}-bot-${encodeURIComponent(b.id)}`,
      label: b.name,
      bot: b,
    }));
    if (groupMode) opts.push({ id: `${mentionListId}-all`, label: 'todos' });
    // Skills de la biblioteca (#190): `@nombre` le pasa la skill entera al agente.
    const names = new Set(store.bots.map((b) => fold(b.name)));
    for (const k of store.skills) {
      if (!names.has(k.name)) {
        opts.push({ id: `${mentionListId}-skill-${encodeURIComponent(k.name)}`, label: k.name, skill: k.description });
      }
    }
    return opts.filter((o) => fold(o.label).startsWith(q)).slice(0, 8);
  });
  const activeMentionOption = $derived(mentionOptions[Math.min(mentionIndex, mentionOptions.length - 1)]);

  function updateMention() {
    if (!input) return;
    const caret = input.selectionStart ?? text.length;
    const m = /(^|[^\p{L}\p{N}])@([\p{L}\p{N}_-]*)$/u.exec(text.slice(0, caret));
    const next = m ? { start: caret - m[2].length - 1, query: m[2] } : null;
    if (next?.start !== mention?.start || next?.query !== mention?.query) mentionIndex = 0;
    mention = next;
  }

  async function pickMention(label: string) {
    if (!mention || !input) return;
    const caret = input.selectionStart ?? text.length;
    const insert = `@${label} `;
    text = text.slice(0, mention.start) + insert + text.slice(caret);
    persist();
    const pos = mention.start + insert.length;
    mention = null;
    await tick();
    input.focus();
    input.setSelectionRange(pos, pos);
    autosize();
  }

  function onKey(e: KeyboardEvent) {
    if (mentionOptions.length && !e.isComposing) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const n = mentionOptions.length;
        mentionIndex = (mentionIndex + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
        return;
      }
      if (e.key === 'Enter' || e.key === 'Tab') {
        e.preventDefault();
        void pickMention(mentionOptions[Math.min(mentionIndex, mentionOptions.length - 1)].label);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        mention = null;
        return;
      }
    }
    if (e.key === 'Escape' && replyTo && !busy && !e.isComposing) {
      e.preventDefault();
      cancelReply();
      return;
    }
    if (e.key === 'Escape' && busy && !e.isComposing) {
      e.preventDefault();
      onEsc();
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      // Al volver de la confirmación, Intro puede seguir pulsado.
      if (e.repeat) return;
      // Ctrl+Enter con el bot ocupado: meterlo en el turno en curso (#357).
      void submit(undefined, chooseMode && (e.ctrlKey || e.metaKey) ? 'steer' : 'queue');
    }
  }

  function autosize() {
    if (!input) return;
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 200) + 'px';
  }
</script>

{#snippet msgActions(m: UiMessage)}
  {@const rs = store.reactions[m.id] ?? []}
  <div class="msg-foot" class:open={picking === m.id}>
    {#each rs as r (r.emoji)}
      <button
        class="reaction"
        title="Quitar tu reacción {r.emoji}"
        disabled={!store.connected}
        onclick={() => react(m, r.emoji)}>{r.emoji}</button
      >
    {/each}
    <span class="actions">
      {#if m.created_at_ms}
        <time class="when" datetime={new Date(m.created_at_ms).toISOString()} title={messageTimeFull(m.created_at_ms)}
          >{messageTime(m.created_at_ms)}</time
        >
      {/if}
      <button class="act" title="Responder a este mensaje" onclick={() => replyToMsg(m)}>
        Responder
      </button>
      <button
        class="act"
        title="Reaccionar"
        aria-label="Reaccionar"
        aria-expanded={picking === m.id}
        disabled={!store.connected}
        onclick={(e) => {
          e.stopPropagation();
          picking = picking === m.id ? null : m.id;
        }}>☺+</button
      >
      {#if m.bot_id && m.completedReply && m.text.trim() && !m.error && !m.streaming}
        <button
          class="act"
          title="Preparar un borrador de skill con la conversación hasta esta respuesta"
          disabled={!store.connected || !!store.learningSkill}
          onclick={() => store.learnSkill({ kind: 'conversation', message_id: m.id })}
        >{store.learningSkill === m.id ? 'Redactando…' : 'Guardar como skill'}</button>
      {/if}
      {#if picking === m.id}
        <span class="picker" role="group" aria-label="Reacciones">
          {#each QUICK_REACTIONS as e (e)}
            <button class="pick" class:on={rs.some((r) => r.emoji === e)} onclick={() => react(m, e)}>{e}</button>
          {/each}
        </span>
      {/if}
    </span>
  </div>
{/snippet}

<!-- En vuelo no se desactiva: un botón enfocado que se desactiva pierde el foco. -->
{#snippet retryButton(id: string)}
  {@const sending = store.turnRetries[id] === 'sending'}
  <button class="retry" disabled={!store.connected} aria-disabled={sending ? 'true' : undefined}
    onclick={() => void retryTurn(id)}>{sending ? 'Reintentando…' : 'Reintentar'}</button>
{/snippet}

{#snippet tip(name: string, what: string)}
  <span class="tip" aria-hidden="true"><strong>{name}</strong>{what}</span>
{/snippet}
{#snippet icon(d: string)}
  <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path {d} /></svg>
{/snippet}

{#snippet snoozeMenu()}
  <span class="snooze-wrap">
    <button
      class="hicon"
      type="button"
      aria-label="Posponer este chat"
      aria-haspopup="menu"
      aria-expanded={snoozeOpen}
      disabled={!store.connected}
      onclick={(e) => {
        e.stopPropagation();
        snoozeOpen = !snoozeOpen;
      }}>
      {@render icon('M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2')}
      {#if !snoozeOpen}{@render tip('Posponer', 'Quita el chat de la lista un rato. Vuelve a su hora o si te necesitan.')}{/if}
    </button>
    {#if snoozeOpen}
      <span class="snooze-menu" role="menu">
        {#each snoozeChoices as o (o.label)}
          <button role="menuitem" onclick={() => doSnooze(o.until, o.archive)}>{o.label}</button>
        {/each}
      </span>
    {/if}
  </span>
{/snippet}

<svelte:window
  onclick={(e) => {
    snoozeOpen = false;
    picking = null;
    // Los menús de la cabecera se cierran al pulsar fuera, también en otro de ellos.
    for (const menu of mainEl?.querySelectorAll<HTMLDetailsElement>('.header-menu[open]') ?? []) {
      if (!menu.contains(e.target as Node)) menu.open = false;
    }
  }}
/>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<main
  bind:this={mainEl}
  class:dragging={dragging > 0}
  ondragenter={onDragEnter}
  ondragover={onDragOver}
  ondragleave={onDragLeave}
  ondrop={onDrop}
>
  {#if dragging > 0}
    <div class="dropzone" aria-hidden="true"><span>Suelta aquí para adjuntar</span></div>
  {/if}
  {#snippet botPill(bot: Bot | undefined, fallback: string)}
    <span class="bot-pill" style:--bot-accent={bot ? lookFor(bot).color : undefined}>
      {#if bot}<span aria-hidden="true"><Mascot {...lookFor(bot)} state="idle" size={18} pad={0} still /></span>{/if}
      {bot?.name ?? fallback}
    </span>
  {/snippet}
  {#snippet eventText(value: string)}
    {#each linkParts(value) as part, index (index)}
      {#if part.url}<a class="md-link" href={part.url}>{part.text}</a>{:else}{part.text}{/if}
    {/each}
  {/snippet}
  {#snippet channelMembers()}
    <details class="channel-members">
      <summary aria-label="Miembros del canal: {members.length}">
        <ChannelCluster bots={members} />
      </summary>
      <div class="member-scroll" role="region" aria-label="Estado de los miembros de {store.current}" tabindex="0">
        <ul role="list">
          {#each members as bot (bot.id)}
            <li><strong>{nameOf(bot)}</strong><span>{store.nowFor(bot.id)}</span></li>
          {:else}
            <li>Sin miembros</li>
          {/each}
        </ul>
      </div>
    </details>
  {/snippet}
  <header>
    {#if isCoordView}
      <Mascot {...lookFor(coord)} state={coordState} size={60} pad={4} />
      {#if !isDm && store.channel}
        {#key store.channel.id}{@render channelMembers()}{/key}
      {/if}
      <div class="title">
        <h1>{nameOf(coord)}</h1>
        <span title={subtitle}>{subtitle}</span>
      </div>
      {#if context || thresholdLoaded}
        <details class="header-menu">
          <summary class="context" class:full={(context?.fraction ?? 0) >= 0.8} aria-label={context ? contextTitle : 'Contexto'}>
            {#if context?.fraction != null}
              <span class="track"><span class="fill" style="width: {context.fraction * 100}%"></span></span>
              <span class="value">{Math.round(context.fraction * 100)} %</span>
            {:else if context}
              <span class="value">{fmtTokens(context.used)}</span>
            {:else}
              <span class="value">Contexto</span>
            {/if}
            {@render tip('Contexto', 'Cuánto recuerda de esta conversación. Pulsa para ver más.')}
          </summary>
          <div class="header-panel">
            {#if context}<p>{contextTitle}</p>{/if}
            {#if cacheUntil != null}
              <p>
                {cacheLeft
                  ? `Caché: ${cacheLeft}. Si escribes antes, el siguiente turno es más barato y rápido (estimado).`
                  : 'Caché caducada: el siguiente turno vuelve a leer todo el contexto (estimado).'}
              </p>
            {/if}
            {#if thresholdLoaded}
              <button class="btn" type="button" disabled={busy || compactBusy || !store.connected}
                onclick={() => {
                  const botId = coord?.id;
                  const channelId = store.channel?.id;
                  if (botId && channelId) void changeCompaction(() => api.compactContext(botId, channelId));
                }}>
                {compactBusy ? 'Compactando…' : 'Compactar ahora'}
              </button>
            {/if}
          </div>
        </details>
      {/if}
    {:else}
      {#key store.channel?.id}{@render channelMembers()}{/key}
      <div class="title channel">
        <h1>{store.current}</h1>
        <span>
          {#if store.channel?.description}{store.channel.description} · {/if}{whoAnswers}
        </span>
      </div>
    {/if}
    <div class="header-actions">
      {#if isCoordView && coord && isBusy(coord) && activeTurn}
        <!-- Cancela solo el turno en curso, sin tocar la cola de la persona (#86); «Parar» es la cascada. -->
        <button
          class="btn"
          type="button"
          disabled={!store.connected}
          aria-disabled={cancellingBot ? 'true' : undefined}
          aria-label="Cancelar el turno de {nameOf(coord)}"
          title="Cancela el turno en curso de {nameOf(coord)}; los mensajes que tenga en cola siguen."
          onclick={() => void cancelBotTurn()}
        >
          {cancellingBot ? 'Cancelando…' : 'Cancelar'}
        </button>
      {/if}
      {#if busy && showingPages}
        <!-- Con las páginas abiertas no hay compositor, que es donde está «Parar». -->
        <button class="btn halt" type="button" onclick={stopBusy}>Parar</button>
      {/if}
      {#if isCoordView && coord}
        {#key store.channel?.id}
          <details class="header-menu">
            <summary class="hicon" aria-label="Nueva conversación con {nameOf(coord)}">
              {@render icon('M12 4H5v15h15v-7M18.4 3.6a2 2 0 0 1 2.8 2.8L12 15.6l-4 1 1-4z')}
              {@render tip('Nueva conversación', 'Empieza de cero. Conserva su memoria, sus ficheros y el historial.')}
            </summary>
            <div class="header-panel">
              <p>{nameOf(coord)} olvidará lo hablado aquí. Conserva su memoria, sus ficheros y sus rutinas, y el historial sigue arriba.</p>
              <button class="btn" type="button" disabled={!store.connected}
                onclick={(e) => {
                  e.currentTarget.closest('details')?.removeAttribute('open');
                  newConversation();
                }}>Empezar de cero</button>
            </div>
          </details>
        {/key}
        <button class="hicon" type="button" aria-label="Ficheros de {nameOf(coord)}" onclick={() => (store.view = { kind: 'agent', botId: coord.id, tab: 'files' })}>
          {@render icon('M3 6h6l2 2h10v11H3z')}
          {@render tip('Ficheros', 'Lo que ha creado y lo que le has pasado.')}
        </button>
      {/if}
      {#if store.channel}
        <button class="hicon" type="button" aria-label="Páginas" aria-pressed={showingPages}
          onclick={() => (store.pagesChannel = showingPages ? null : store.channel?.id ?? null)}>
          {@render icon('M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6')}
          {@render tip('Páginas', showingPages ? 'Vuelve a la conversación.' : 'Documentos que los bots publican aquí.')}
        </button>
        {@render snoozeMenu()}
      {/if}
      {#if isCoordView && coord && !isWeb()}
        <button class="hicon" type="button" aria-label="Abrir la sesión de {nameOf(coord)} en la terminal" onclick={openTerminal}>
          {@render icon('M4 5h16v14H4zM8 9.5l3 2.5-3 2.5M13 15h3')}
          {@render tip('Abrir en la terminal', 'Sigue allí con el mismo contexto. Aquí sus mensajes esperan.')}
        </button>
      {/if}
      {#if onTogglePanel}
        <button id="right-panel-toggle" class="hicon panel-toggle" type="button"
          aria-label={panelOpen ? 'Plegar panel' : 'Panel del bot'} aria-expanded={panelOpen}
          aria-controls={panelOpen ? 'right-panel' : undefined} onclick={onTogglePanel}>
          {@render icon('M3 4h18v16H3zM15 4v16')}
          {@render tip(panelOpen ? 'Plegar panel' : 'Panel del bot', 'Información del bot, pendientes y actividad.')}
        </button>
      {/if}
    </div>
  </header>

  {#if showingPages && store.channel}
    {#key store.channel.id}
      <ChannelPages channelId={store.channel.id} />
    {/key}
  {:else}
  {#if snooze}
    <div class="snoozed" role="status">
      <span>{snoozeLabel(snooze, new Date())}</span>
      <button class="qlink" disabled={!store.connected} onclick={() => store.channel && store.wake(store.channel.id)}>Devolver a la lista</button>
    </div>
  {/if}

  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="thread"
    bind:this={scroller}
    onscroll={() => {
      onScroll();
      quoteSel = null;
    }}
    onmouseup={() => setTimeout(onSelect, 0)}
    onkeyup={(e) => e.shiftKey && onSelect()}
  >
    <div class="inner">
      {#each rows as row (row.key)}
        {#if 'dispatch' in row}
          {@const d = row.dispatch}
          {@const from = store.botById(d.dispatched_by)}
          {@const to = store.botById(d.bot_id)}
          {@const pet = dispatchMascot(d, to?.id)}
          {@const task = store.tasks.find((candidate) => candidate.id === d.task_id)}
          {@const fromName = dispatchName(from, 'Origen desconocido')}
          {@const toName = dispatchName(to, 'Bot desconocido')}
          {@const taskName = task?.title ?? 'Tarea sin título'}
          {@const stateId = `dispatch-state-${d.id}`}
          <div class="system-msg dispatch-msg">
            <button
              class="dispatch-badge"
              type="button"
              aria-describedby={stateId}
              aria-label="{fromName} encarga {d.kind === 'review' ? 'la revisión' : 'la tarea'} a {toName}: {taskName}. Abrir la actividad de la tarea."
              onclick={() => store.openTasks({ taskId: d.task_id, botId: d.bot_id })}
            >
              <span class="dispatch-kind" aria-hidden="true">{d.kind === 'review' ? 'Revisión' : 'Encargo'}</span>
              <span class="bot-pill" style:--bot-accent={lookFor(from).color}>
                {#if from}<span aria-hidden="true"><Mascot {...lookFor(from)} state="idle" size={18} pad={0} still /></span>{/if}
                {fromName}
              </span>
              <span aria-hidden="true">→</span>
              <!-- Una sola línea: quién, qué y estado («Redactor · Resumir… · Terminado · 01:06»). -->
              <span class="dispatch-state" id={stateId} aria-live="polite" aria-atomic="true"><span class="bot-pill" style:--bot-accent={lookFor(to).color}>{#if to}<span aria-hidden="true"><Mascot {...lookFor(to)} state={pet.state} size={18} pad={0} still={!pet.animated} /></span> {/if}{toName}</span> · {taskName}{task?.issue_number ? ` #${task.issue_number}` : ''} · {dispatchStatus[d.state]}{d.ended_at_ms ? ` · ${when(d.ended_at_ms)}` : ''}</span>
            </button>
            <details class="sys-more">
              <summary>Detalles del encargo <span class="sys-toggle" aria-hidden="true"></span></summary>
              <div class="sys-body">
                <strong>Intento {d.attempt}</strong>
                {#if d.summary}<p>{@render eventText(d.summary)}</p>{/if}
                {#if d.next}<p>Siguiente paso: {@render eventText(d.next)}</p>{/if}
              </div>
            </details>
          </div>
        {:else}
        {@const m = row.message}
        {@const index = row.index}
        {@const compact = compactionNotice(m)}
        {#if compact?.kind === 'compacted'}
          <div class="compact-notice" role="note" data-msg={m.id}>
            <strong>Contexto compactado</strong>
            <span>{compact.label}</span>
            <details>
              <summary>Ver resumen</summary>
              <p>{compact.summary}</p>
            </details>
            {#if canUndoCompact(m, compact.botId, index)}
              <button class="btn" disabled={!store.connected || compactBusy}
                onclick={() => changeCompaction(() => api.undoCompaction(compact.botId, m.id))}>Deshacer</button>
            {/if}
          </div>
        {:else if compact?.kind === 'undone'}
          <div class="system-msg" role="note" data-msg={m.id}>{compact.label}</div>
        {:else if m.system && store.briefs[m.id]}
          <!-- Parte diario (#356): tarjeta con secciones; el texto queda para la CLI. -->
          <div data-msg={m.id}><BriefCard brief={store.briefs[m.id]} /></div>
        {:else if isConversationSeparator(m)}
          <!-- Conversación nueva (#378): lo de arriba ya no lo recuerda el motor. -->
          <div class="new-convo" role="separator" aria-label={m.text} data-msg={m.id}>
            <span>{m.text}</span>
          </div>
        {:else if m.system}
          <!-- Aviso automático del daemon: ni la persona ni un bot, sin burbuja. -->
          {@const route = questionRoute(m.text)}
          {@const notice = presentSystemNotice(route?.text ?? m.text, !!m.retryable)}
          {@const review = notice.review}
          {@const reviewer = review?.reviewer ? store.bots.find((bot) => bot.name === review.reviewer) : undefined}
          <div class="system-msg" role="note" data-msg={m.id} class:flash={flash === m.id}>
            {#if route}
              <span class="message-route-label" data-question-id={route.questionId}>
                {store.botById(route.senderId)?.name ?? 'Bot desconocido'} pregunta a {store.botById(route.recipientId)?.name ?? 'Bot desconocido'}
              </span>
            {/if}
            {#if review}
            <details class="sys-more">
              <summary>
                {#if review?.reviewer}
                  {@render botPill(reviewer, review.reviewer)} revisó el PR #{review.pr} · {review.verdict}
                {:else}
                  Revisiones nuevas en el PR #{review.pr}
                {/if}
                <span class="sys-toggle" aria-hidden="true"></span>
              </summary>
              <div class="sys-body">
                {@render eventText(notice.head)}
                {#if notice.body}<p>{@render eventText(notice.body)}</p>{/if}
              </div>
            </details>
            {#if reviewer}
              <button class="reviewer-link" type="button" onclick={() => void store.openBot(reviewer)}>
                Abrir chat con {reviewer.name}
              </button>
            {/if}
            {:else}
              <div class="system-visible">
                {@render eventText(notice.head)}
                {#if notice.body}<p>{@render eventText(notice.body)}</p>{/if}
              </div>
            {/if}
            {#if retryOffered(m.retryable, store.turnRetries[m.id])}
              {@render retryButton(m.id)}
            {/if}
          </div>
        {:else if m.bot_id === null}
          <div class="user-msg" data-msg={m.id} class:flash={flash === m.id}>
            {#if m.in_reply_to}
              {@const to = msgById(m.in_reply_to)}
              <button class="replied" title="Ir al mensaje" onclick={() => m.in_reply_to && jumpTo(m.in_reply_to)}>
                ↪ {authorOf(to)}{to ? `: ${excerpt(to.text, 70)}` : ''}
              </button>
            {/if}
            {#if m.attachments.length}
              <Attachments items={m.attachments} mine />
            {/if}
            {#if m.text}
              <div class="bubble user">
                {#each segments(m.text) as seg, i (i)}
                  {#if seg.quote}<blockquote>{seg.text}</blockquote>{:else}<span class="seg">{#each mentionParts(seg.text, mentionNames) as part, n (n)}{#if part.mention}{@const mentioned = mentionedBot(part.text)}{#if mentioned}<BotMention bot={mentioned} onOpen={() => void store.openBot(mentioned)} />{:else}<span class="mention-pill">{part.text}</span>{/if}{:else}{part.text}{/if}{/each}</span>{/if}
                {/each}
              </div>
            {/if}
            {@render msgActions(m)}
          </div>
        {:else}
          {@const bot = store.botById(m.bot_id)}
          {@const route = botRoute(m)}
          {@const accent = lookFor(bot).color}
          <div class="bot-msg" data-msg={m.id} class:flash={flash === m.id}>
            {#if !isCoordView || (bot && bot.id !== coord?.id)}
              <span class="author">
                <!-- Quieta salvo mientras responde: en un hilo largo habría muchas animándose. -->
                <Mascot
                  {...lookFor(bot)}
                  state={m.streaming && bot ? store.stateOf(bot.id) : 'idle'}
                  still={!m.streaming}
                  size={28}
                  pad={1}
                />
                {bot ? nameOf(bot) : 'bot'}
              </span>
            {/if}
            {#if route}
              <span class="message-route-label">
                {route.senderBot.name} → {route.recipientBot.name} · mensaje
              </span>
            {/if}
            {#if m.in_reply_to}
              {@const target = msgById(m.in_reply_to)}
              {@const targetBot = target?.bot_id ? store.botById(target.bot_id) : undefined}
              {#if target}
                <button
                  class="message-route"
                  type="button"
                  aria-label="{bot?.name ?? 'Bot desconocido'} responde a {authorOf(target)}; abrir su chat"
                  onclick={() => targetBot ? void store.openBot(targetBot) : jumpTo(target.id)}
                >
                  ↪ {#if targetBot}{@render botPill(targetBot, 'Bot destinatario')}{:else}{authorOf(target)}{/if} · respuesta
                </button>
              {/if}
            {/if}
            <div
              class="bubble bot"
              class:streaming={m.streaming}
              class:failed={!!m.error}
              style:--bot-accent={accent}
              style:--bot-accent-outline={accentOutline(accent)}
            >
              {#if m.text}
                <div class="md" use:filePathLinks={(path) => openMessagePath(m, path)} use:upgradeMentions={members}>
                  {@html renderMarkdown(m.text, { filePaths: !m.streaming, diagrams: !m.streaming, mentions: mentionNames, tables: true, chatCode: m.streaming ? 'streaming' : 'complete' })}
                </div>
              {:else if m.streaming}
                <span class="typing" aria-label="pensando"><i></i><i></i><i></i></span>
              {/if}
              {#if m.error}
                <div class="err">
                  No ha podido responder: {m.error}
                  {#if retryOffered(m.retryable, store.turnRetries[m.id])}
                    {@render retryButton(m.id)}
                  {/if}
                </div>
              {/if}
            </div>
            {#if m.streaming && bot}
              <!-- Cancela el turno de este mensaje (#86): su id es el del turno. -->
              {@const inFlight = cancelling[m.id]}
              <button
                class="cancel-turn"
                type="button"
                disabled={!store.connected}
                aria-disabled={inFlight ? 'true' : undefined}
                aria-label="Cancelar el turno de {bot.name}"
                title="Cancela el turno en curso de {bot.name}; el mensaje queda marcado como cancelado."
                onclick={() => void cancelMessageTurn(m)}
              >
                {inFlight ? 'Cancelando…' : 'Cancelar'}
              </button>
            {/if}
            {#if m.attachments.length}
              <Attachments items={m.attachments} botId={m.bot_id} />
            {/if}
            {#if m.plan?.length}
              <!-- Plan vivo del turno (#363): se pliega al acabar. -->
              {@const done = m.plan.filter((p) => p.status === 'completed').length}
              <details class="plan" open={m.streaming}>
                <summary>Plan · {done} de {m.plan.length}</summary>
                <ol>
                  {#each m.plan as step, i (i)}
                    <li class={step.status}>
                      <span class="mark" aria-hidden="true"
                        >{step.status === 'completed' ? '✓' : step.status === 'in_progress' ? '▸' : '·'}</span
                      >
                      <span class="sr"
                        >{step.status === 'completed' ? 'hecho: ' : step.status === 'in_progress' ? 'en curso: ' : 'pendiente: '}</span
                      >{step.text}
                    </li>
                  {/each}
                </ol>
              </details>
            {/if}
            {#if m.streaming && m.tool}
              <span class="tool">{m.tool}</span>
            {/if}
            {#if !m.streaming}
              {@render msgActions(m)}
            {/if}
          </div>
        {/if}
        {/if}
      {:else}
        {#if store.channelQuestions.length === 0}
          <div class="welcome">
            {#if store.connected}
              {@const compactPet = (innerWidth.current ?? 1280) <= 560}
              <Mascot {...lookFor(coord)} state={sending ? 'listening' : coordState}
                size={compactPet ? 80 : 140} pad={compactPet ? 8 : 20} />
              <p class="hi">¡Hola! Soy {nameOf(coord)}.</p>
              {#if isDm}
                <p>{botLabel(coord)} del equipo. Este es nuestro chat directo: ¿en qué trabajamos?</p>
              {:else if isFront}
                <p>Escribes en #{store.current}. Prueba tu primer encargo. No necesitas un repositorio. La respuesta aparecerá aquí.{coordinates && hasTeammate ? ' Si hace falta, puedo repartir el trabajo con el equipo.' : ''}</p>
              {:else}
                <p>Escribes en #{store.current}. {whoAnswers}.</p>
              {/if}
              <div class="chips">
                {#each SUGGESTIONS as s (s)}
                  <button type="button" class="chip" disabled={sending || pendingSuggestion !== null} onclick={(event) => suggest(s, event)}>{s}</button>
                {/each}
              </div>
              {#if pendingSuggestion}
                <section bind:this={suggestionConfirm} class="suggestion-confirm" role="group" aria-labelledby="suggestion-title" aria-describedby="suggestion-description">
                  <h2 id="suggestion-title">Ya tienes un borrador preparado</h2>
                  <p id="suggestion-description">«{pendingSuggestion}» sustituirá el texto y quitará la cita. Se conservarán los adjuntos, incluso los que están subiendo. El mensaje y los adjuntos solo se enviarán cuando pulses Enviar.</p>
                  <div class="suggestion-actions">
                    <button type="button" class="btn" onclick={() => void replaceDraftWithSuggestion()}>Sustituir texto y cita</button>
                    <button type="button" class="qlink" bind:this={cancelSuggestion} onclick={() => { pendingSuggestion = null; input?.focus(); }}>Volver al borrador</button>
                  </div>
                </section>
              {/if}
            {:else}
              <Mascot {...lookFor(coord)} state="sleeping" size={120} />
              <p class="offline-title" role="status">omaBOT no puede responder todavía.</p>
              <p>Inicia el servicio de omaBOT y vuelve a comprobar. Cuando arranque, la conexión se recuperará sola.</p>
              <div class="offline-command">
                <p>Si aún no instalaste el servicio, copia esta orden y pégala en una terminal:</p>
                <code>{INSTALL_SERVICE}</code>
                <button type="button" class="qlink" aria-label="Copiar orden para instalar el servicio" onclick={() => void copyStartCommand(INSTALL_SERVICE)}>Copiar orden</button>
              </div>
              <div class="offline-command">
                <p>Después, para iniciarlo ahora:</p>
                <code>{START_SERVICE}</code>
                <button type="button" class="qlink" aria-label="Copiar orden para iniciar omaBOT ahora" onclick={() => void copyStartCommand(START_SERVICE)}>Copiar orden</button>
              </div>
              <button type="button" class="btn retry-connection" disabled={connectionBusy} onclick={() => void retryConnection()}>
                {connectionBusy ? 'Comprobando…' : 'Comprobar conexión'}
              </button>
              {#if connectionMessage}<p role="status">{connectionMessage}</p>{/if}
              {#if commandMessage}<p role="status">{commandMessage}</p>{/if}
            {/if}
          </div>
        {/if}
      {/each}
      {#each store.channelOutbox as p (p.client_id)}
        <!-- Envío que omabotd aún no ha confirmado o que falló (#384). -->
        <div class="user-msg pending" class:failed={p.status !== 'sending'}>
          <div class="bubble user">
            {#each segments(p.text) as seg, i (i)}
              {#if seg.quote}<blockquote>{seg.text}</blockquote>{:else}<span class="seg">{seg.text}</span>{/if}
            {/each}
            {#if !p.text && p.attachments.length}<span class="seg">{p.attachments.length} adjunto(s)</span>{/if}
          </div>
          {#if p.status === 'sending'}
            <span class="sendstate">Enviando…</span>
          {:else}
            <span class="sendstate err" role="alert">
              {#if p.status === 'unsent'}
                No se ha enviado. {p.error}
              {:else}
                No sabemos si llegó. Si lo envías de nuevo, podría duplicarse. {p.error}
                {#if p.attachments.length}
                  Si un adjunto ya no está disponible, edita el mensaje y adjúntalo de nuevo.
                {/if}
              {/if}
              <button class="qlink" disabled={!store.connected} onclick={() => void retryFailed(p)}>
                {p.status === 'unsent' ? 'Reintentar' : 'Enviar de nuevo'}
              </button>
              <button class="qlink" onclick={() => editFailed(p)}>Editar</button>
              <button class="qlink" onclick={() => void discardFailed(p)}>Descartar</button>
            </span>
          {/if}
        </div>
      {/each}
      {#if store.packTrial && store.packTrial.channel_id === store.channel?.id}
        <article class="pack-trial-result" aria-label="Ejemplo fijo · datos simulados" tabindex="-1" bind:this={packTrialCard}>
          <p><b>Ejemplo fijo · datos simulados</b> · {store.packTrial.pack} · {store.packTrial.bot}</p>
          <p><b>Encargo:</b> {store.packTrial.request}</p>
          <ul>{#each store.packTrial.material as item (item)}<li>{item}</li>{/each}</ul>
          <p><b>Entrega de muestra:</b> {store.packTrial.result}</p>
          <p class="hint">No se envió ningún mensaje ni se usaron el motor, la red, cuentas, rutinas o permisos.</p>
          <button type="button" class="qlink" onclick={() => (store.packTrial = null)}>Cerrar resultado</button>
        </article>
      {/if}
      {#each store.channelQuestions as q (q.id)}
        <QuestionCard question={q} />
      {/each}
    </div>
  </div>

  {#if quoteSel}
    <button
      class="quote-btn"
      style:left="{quoteSel.x}px"
      style:top="{quoteSel.y}px"
      title="Cita el texto seleccionado en tu respuesta"
      onmousedown={(e) => e.preventDefault()}
      onclick={quote}>Citar</button
    >
  {/if}

  <!-- Siempre presente: una región viva que nace con el texto no se anuncia. -->
  <div class="sr" role="status" aria-live="polite" aria-atomic="true" data-turn-failure>
    {store.turnFailure && store.turnFailure.channel_id === store.channel?.id ? store.turnFailure.text : ''}
  </div>
  {#if store.notice}
    <div class="notice" role="status">
      {store.notice}
      <button aria-label="Cerrar aviso" onclick={() => (store.notice = null)}>×</button>
    </div>
  {/if}

  {#if store.channelQueue.length}
    {@const bots = [...new Set(store.channelQueue.map((q) => q.bot_id))]}
    <div class="queue" aria-label="Mensajes en cola">
      <div class="qhead">
        <span>En cola · se atienden cuando acabe el turno en curso</span>
        {#each bots as b (b)}
          <button type="button" class="qlink" onclick={() => store.clearQueue(b)}>
            Vaciar{bots.length > 1 ? ` (${nameOf(store.botById(b))})` : ''}
          </button>
        {/each}
      </div>
      {#each store.channelQueue as q (q.id)}
        <div class="qitem" class:mine={q.editable} class:urgent={q.urgent}>
          <span class="qwho">{queueWho(q)}</span>
          {#if editing?.id === q.id}
            <!-- svelte-ignore a11y_autofocus -->
            <input
              class="qedit"
              aria-label="Texto del mensaje en cola"
              bind:value={editing.text}
              autofocus
              onkeydown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void saveEdit(q);
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  editing = null;
                }
              }}
            />
            <button type="button" class="qlink" onclick={() => saveEdit(q)}>Guardar</button>
            <button type="button" class="qlink" onclick={() => (editing = null)}>Cancelar</button>
          {:else}
            <span class="qtext" title={q.text}>{q.text}</span>
            {#if q.attachments?.length}<small class="qfiles">+{q.attachments.length} adjunto(s)</small>{/if}
            {#if q.editable}
              {#if canSendNow}
                <button type="button" class="qlink now" disabled={sendingNow === q.id}
                  title="Para el turno en curso y atiende este mensaje el primero"
                  onclick={() => sendNow(q)}>Enviar ahora</button>
              {/if}
              <button type="button" class="qlink" onclick={() => (editing = { id: q.id, text: q.text })}>Editar</button>
            {/if}
            <button type="button" class="x" aria-label="Quitar de la cola" title="Quitar de la cola" onclick={() => store.removeQueued(q)}>×</button>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  {#if store.channelDrafts.length}
    <div class="drafts" aria-label="Adjuntos del mensaje">
      {#each store.channelDrafts as d (d.key)}
        <div class="draft" class:error={d.status === 'error'} title={d.error ?? `${d.name} · ${humanSize(d.size)}`}>
          {#if d.kind === 'image' && (d.preview || (d.attachment && store.thumbs[d.attachment.id]))}
            <img src={d.preview ?? store.thumbs[d.attachment!.id]} alt={d.name} />
          {:else}
            <span class="dext">{d.name.includes('.') ? d.name.split('.').pop()?.slice(0, 4).toUpperCase() : 'FICH'}</span>
          {/if}
          <span class="dmeta">
            <span class="dname">{d.name}</span>
            <small>
              {#if d.status === 'uploading'}subiendo…{:else if d.status === 'error'}{d.error}{:else}{humanSize(d.size)}{/if}
            </small>
          </span>
          <button type="button" class="x" aria-label="Quitar {d.name}" onclick={() => store.removeDraft(d.key)}>×</button>
        </div>
      {/each}
    </div>
  {/if}

  {#if escArmedAt !== null && busy}
    <p class="esc-hint" role="status">Pulsa Esc otra vez para parar.</p>
  {/if}
  {#if replyTo}
    <div class="replying" role="status">
      <span>
        Respondiendo a <strong>{authorOf(replyMsg)}</strong>{replyMsg ? `: ${excerpt(replyMsg.text)}` : ''}
      </span>
      <button type="button" class="x" aria-label="No responder a ese mensaje" title="Quitar (Esc)" onclick={cancelReply}>×</button>
    </div>
  {/if}
  {#if asides.length}
    <div class="asides" aria-live="polite">
      {#each asides as q (q.id)}
        <div class="aside">
          <div class="aside-head">
            <span class="kicker">Aparte · no entra en la conversación</span>
            <button type="button" class="x" aria-label="Cerrar" title="Cerrar" onclick={() => store.dismissAside(q.id)}
              >×</button
            >
          </div>
          <p class="q">{q.question}</p>
          {#if q.answer}
            <div class="md">{@html renderMarkdown(q.answer)}</div>
          {:else if q.error}
            <p class="err">No ha podido responder: {q.error}</p>
          {:else}
            <span class="typing" aria-label="pensando"><i></i><i></i><i></i></span>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
  {#if waiting.visible}
    <div class="waiting-bar">
      <div role="status">
        <strong>Esperando respuestas</strong>
        {#if phaseBot}
          {@const state = store.stateOf(phaseBot.id)}
          <span class="waiting-phase">
            <span aria-hidden="true"><Mascot {...lookFor(phaseBot)} state={state} size={25} pad={0} still /></span>
            {nameOf(phaseBot)}: {isAwaitingBot(state) ? store.nowFor(phaseBot.id) : 'Esperando respuesta'}{waiting.replies.length > 1 ? ` · ${waiting.replies.length} en curso` : ''}
          </span>
        {/if}
        {#if waiting.queued}<span>{waiting.queued} en cola</span>{/if}
        {#if orientHint && orientTarget}<span>Escribe tu indicación y vuelve a pulsar Orientar.</span>{/if}
      </div>
      {#if orientTarget}
        {#key orientTarget.turn}
          {@const target = orientTarget}
          <button type="button" disabled={sending || store.channelDrafts.length > 0}
            title={store.channelDrafts.length ? 'Orientar no admite adjuntos' : 'Envía texto solo al turno indicado, sin encolarlo'}
            onclick={() => orient(target)}>Orientar</button>
        {/key}
      {/if}
    </div>
  {/if}
  <form class="composer" onsubmit={submit}>
    <input bind:this={picker} type="file" multiple hidden onchange={onPick} />
    <label for="msg" class="sr">Mensaje para {nameOf(coord)}</label>
    <textarea
      id="msg"
      rows="1"
      bind:this={input}
      bind:value={text}
      oninput={() => {
        autosize();
        updateMention();
        persist();
      }}
      onclick={updateMention}
      onkeyup={(e) => {
        if (e.key === 'ArrowLeft' || e.key === 'ArrowRight' || e.key === 'Home' || e.key === 'End') updateMention();
      }}
      onblur={() => setTimeout(() => (mention = null), 150)}
      onkeydown={onKey}
      onpaste={onPaste}
      aria-autocomplete="list"
      aria-controls={mentionOptions.length ? mentionListId : undefined}
      aria-activedescendant={mentionOptions.length ? activeMentionOption?.id : undefined}
      placeholder={store.connected
        ? `Escribe a ${nameOf(coord)}… (/btw para preguntarle aparte)`
        : 'Sin conexión con omabotd: lo que escribas se guarda como borrador'}
    ></textarea>
    {#if mentionOptions.length}
      <ul class="mentions" id={mentionListId} role="listbox" aria-label="Mencionar a">
        {#each mentionOptions as o, i (o.id)}
          <li id={o.id} role="option" aria-selected={o.id === activeMentionOption?.id}>
            <button
              type="button"
              class:sel={i === mentionIndex}
              onmousedown={(e) => {
                e.preventDefault();
                void pickMention(o.label);
              }}
            >
              {#if o.bot}
                <Mascot {...lookFor(o.bot)} state="idle" still size={26} pad={1} />
                <span>{nameOf(o.bot)}</span>
              {:else if o.skill !== undefined}
                <span class="all">✦</span>
                <span>{o.label} <small>· skill: {o.skill.length > 60 ? `${o.skill.slice(0, 59)}…` : o.skill}</small></span>
              {:else}
                <span class="all">@</span>
                <span>todos <small>· responden todos los miembros</small></span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    <div class="tools">
      <button
        type="button"
        class="clip"
        aria-label="Adjuntar ficheros"
        title="Adjuntar ficheros (también puedes pegar una captura o arrastrarlos)"
        disabled={!store.connected}
        onclick={() => picker?.click()}
      >
        <svg width="22" height="22" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" style="stroke-width: 2.2; stroke-linecap: round; stroke-linejoin: round"><path d="M21 11.5l-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l8.9-8.9a3.7 3.7 0 0 1 5.2 5.2l-8.9 8.9a1.8 1.8 0 0 1-2.6-2.6l8.2-8.2"></path></svg>
      </button>
      <label for="effort" class="sr">Esfuerzo de razonamiento para este mensaje</label>
      <select
        id="effort"
        class="effort"
        bind:value={effort}
        title={effort
          ? `Este mensaje va con esfuerzo «${EFFORT_LABELS[effort as keyof typeof EFFORT_LABELS]}»`
          : `Esfuerzo de razonamiento: el de ${nameOf(coord)}${coord?.effort ? ` (${coord.effort})` : ''}. Elige otro solo para este mensaje.`}
      >
        <option value="">Esfuerzo</option>
        {#each EFFORT_LEVELS as level (level)}
          <option value={level}>{EFFORT_LABELS[level]}</option>
        {/each}
      </select>
      <span class="gap"></span>
      {#if busy}
        {@const who = busyBots.map((b) => nameOf(b)).join(', ')}
        <button
          type="button"
          class="stop"
          aria-label="Parar a {who}"
          title="Parar a {who} y lo que encargó (Esc dos veces)"
          onclick={stopBusy}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="3" fill="var(--on-accent)"></rect></svg>
        </button>
      {/if}
      <button type="submit" aria-label={chooseMode ? 'Encolar' : 'Enviar'}
        title={chooseMode ? 'Espera a que acabe el turno (Enter). En la cola puedes enviarlo ahora.' : 'Enviar (Enter)'}
        disabled={!canSend}>
        <svg width="22" height="22" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="var(--on-accent)" style="stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round"><path d="M5 12h13"></path><path d="M13 6l6 6-6 6"></path></svg>
      </button>
    </div>
  </form>
  {/if}
</main>

<style>
  main {
    --chat-width: 640px;
    --chat-gutter: clamp(10px, 3%, 24px);
    position: relative;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }
  header {
    --cluster-halo: var(--bg);
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 16px 4px 8px;
    min-height: 72px;
    border-bottom: 1px solid var(--line);
    flex: none;
  }
  .channel-members {
    position: relative;
    flex: none;
  }
  .channel-members summary {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 4px;
    border-radius: 8px;
    cursor: pointer;
    color: var(--text-strong);
  }
  .channel-members summary::after {
    content: '▾' / '';
  }
  .channel-members summary::-webkit-details-marker {
    display: none;
  }
  .channel-members summary:hover,
  .channel-members[open] summary {
    --cluster-halo: var(--surface);
    background: var(--surface);
  }
  .channel-members summary:focus-visible,
  .member-scroll:focus-visible {
    outline: 2px solid var(--blue);
  }
  .member-scroll {
    position: absolute;
    z-index: 20;
    top: 100%;
    left: 0;
    min-width: 180px;
    max-width: 240px;
    max-height: 45vh;
    overflow: auto;
    margin: 4px 0 0;
    padding: 8px;
    background: var(--surface);
    border: 1px solid var(--control-line);
    border-radius: 8px;
    color: var(--text);
  }
  .member-scroll ul {
    list-style: none;
    padding: 0;
    margin: 0;
  }
  .channel-members li {
    display: flex;
    flex-direction: column;
    padding: 4px;
    overflow-wrap: anywhere;
  }
  .channel-members li span {
    color: var(--muted);
  }
  header button[aria-pressed="true"] {
    color: var(--cyan);
  }
  .header-actions {
    display: flex;
    align-items: center;
    flex: none;
    margin-left: auto;
    gap: 2px;
  }
  .hicon {
    position: relative;
    display: grid;
    place-items: center;
    width: 38px;
    height: 38px;
    border: 0;
    border-radius: 10px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  .panel-toggle {
    min-width: 44px;
    min-height: 44px;
  }
  .hicon:hover:not(:disabled),
  .hicon[aria-expanded='true'],
  .hicon[aria-pressed='true'] {
    background: var(--surface-2);
    color: var(--text-strong);
  }
  summary.hicon {
    list-style: none;
  }
  summary.hicon::-webkit-details-marker {
    display: none;
  }
  .hicon:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .hicon:focus-visible,
  .context:focus-visible {
    outline: 2px solid var(--blue);
  }
  /* Qué hace cada icono, al pasar el ratón o llegar con el teclado. */
  .tip {
    position: absolute;
    z-index: 25;
    top: calc(100% + 8px);
    right: 0;
    width: max-content;
    max-width: 230px;
    padding: 8px 10px;
    border: 1px solid var(--control-line);
    border-radius: 10px;
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 6px 20px var(--shadow);
    font-size: 12.5px;
    font-weight: 500;
    line-height: 1.35;
    text-align: left;
    white-space: normal;
    pointer-events: none;
    visibility: hidden;
    opacity: 0;
  }
  .tip strong {
    display: block;
    color: var(--text-strong);
  }
  :is(.hicon, .context):is(:hover, :focus-visible) > .tip {
    visibility: visible;
    opacity: 1;
    transition: opacity 0.12s 0.25s, visibility 0s 0.25s;
  }
  .header-menu[open] .tip {
    display: none;
  }
  .title {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  .title h1,
  .title span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .halt {
    background: var(--red);
    color: var(--bg);
    font-weight: 900;
  }
  .esc-hint {
    margin: 0 24px 6px;
    font-size: 12px;
    color: var(--yellow);
  }
  .title.channel {
    padding-left: 20px;
  }
  /* En estrecho, el nombre de quien habla manda: los iconos bajan a otra fila antes de cortarlo. */
  @media (max-width: 560px) {
    header { flex-wrap: wrap; }
    .title { flex-basis: calc(100% - 80px); }
  }
  .header-menu {
    position: relative;
    flex: none;
  }
  .header-panel {
    position: absolute;
    z-index: 20;
    top: calc(100% + 4px);
    right: 0;
    width: 280px;
    padding: 12px;
    border: 1px solid var(--control-line);
    border-radius: 12px;
    background: var(--surface);
    box-shadow: 0 6px 20px var(--shadow);
    font-size: 13px;
    line-height: 1.4;
  }
  .header-panel p {
    margin: 0 0 10px;
  }
  .context {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 38px;
    padding: 0 10px;
    border-radius: 10px;
    list-style: none;
    cursor: pointer;
    font-size: 12.5px;
    color: var(--muted);
    white-space: nowrap;
  }
  .context::-webkit-details-marker {
    display: none;
  }
  .context:hover {
    background: var(--surface-2);
  }
  .context .track {
    position: relative;
    width: 72px;
    height: 6px;
    border-radius: 999px;
    background: var(--bg-dark);
    overflow: hidden;
  }
  .context .fill {
    position: absolute;
    inset: 0 auto 0 0;
    background: var(--cyan);
  }
  .context.full .fill {
    background: var(--yellow);
  }
  .context .value {
    font-family: var(--mono);
  }
  select.effort {
    height: 36px;
    max-width: 130px;
    padding: 0 8px;
    border-radius: 10px;
    border: 1px solid transparent;
    background: var(--bg-dark);
    color: var(--soft);
    font-size: 13px;
    flex: none;
    cursor: pointer;
  }
  select.effort:hover {
    border-color: var(--control-line);
  }
  h1 {
    margin: 0;
    font-size: 22px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .title span {
    font-size: 14px;
    color: var(--muted);
  }
  .thread {
    flex: 1;
    overflow-y: auto;
    scrollbar-gutter: stable both-edges;
    overflow-x: hidden;
    min-height: 0;
  }
  .inner {
    padding: 24px var(--chat-gutter);
    display: flex;
    flex-direction: column;
    gap: 22px;
    max-width: calc(var(--chat-width) + 2 * var(--chat-gutter));
    margin: 0 auto;
  }

  .pack-trial-result {
    align-self: center;
    width: calc(100% - 2 * var(--chat-gutter));
    max-width: var(--chat-width);
    margin: 12px auto;
    padding: 14px 16px;
    border: 1px solid var(--line);
    border-radius: 14px;
    background: var(--surface);
    overflow-wrap: anywhere;
  }
  .pack-trial-result p { margin: 0 0 8px; }
  .pack-trial-result ul { margin: 0 0 8px; padding-inline-start: 20px; }
  .pack-trial-result .hint { color: var(--muted); font-size: 13px; }
  .bubble {
    min-width: 0;
    max-width: 100%;
    padding: 14px 18px;
    font-size: 16px;
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .user {
    align-self: flex-end;
    max-width: 80%;
    background: var(--user);
    color: var(--on-user);
    border-radius: 20px 20px 6px 20px;
    white-space: pre-wrap;
  }
  .compact-notice {
    align-self: stretch;
    display: grid;
    grid-template-columns: auto 1fr auto;
    align-items: center;
    gap: 4px 14px;
    padding: 10px 12px;
    border: 1px dashed var(--line);
    border-radius: 12px;
    color: var(--muted);
    font-size: 13px;
  }
  .compact-notice details { grid-column: 1 / -1; grid-row: 2; }
  .compact-notice button { grid-column: 3; grid-row: 1; }
  .compact-notice p {
    margin: 6px 0 2px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .new-convo {
    align-self: stretch;
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 8px 0;
    font-size: 13px;
    font-weight: 700;
    color: var(--muted);
    text-align: center;
  }
  .new-convo::before,
  .new-convo::after {
    content: '';
    flex: 1;
    border-top: 2px dashed var(--line);
  }
  .new-convo span {
    max-width: 70%;
  }
  .system-msg {
    align-self: center;
    min-width: 0;
    max-width: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 6px;
    font-size: 13px;
    line-height: 1.4;
    color: var(--muted);
    text-align: center;
    overflow-wrap: anywhere;
  }
  .sys-more summary {
    border-radius: 6px;
    padding: 3px 6px;
    cursor: pointer;
    list-style: none;
  }
  .sys-more summary::-webkit-details-marker {
    display: none;
  }
  .sys-toggle {
    color: var(--muted);
    font-weight: 700;
    white-space: nowrap;
  }
  .sys-toggle::after {
    content: '⌄';
  }
  .sys-more[open] .sys-toggle::after {
    content: '⌃';
  }
  .sys-body {
    margin-top: 8px;
    padding: 10px 12px;
    border-left: 2px solid var(--line);
    text-align: left;
    white-space: pre-wrap;
  }
  .sys-body p, .system-visible p {
    margin: 6px 0;
  }
  .system-visible {
    white-space: pre-wrap;
  }
  .bot-pill, .mention-pill, .md :global(.mention-pill) {
    display: inline;
    padding: 1px 5px;
    border-radius: 999px;
    background: var(--surface);
    color: var(--bot-accent, var(--text-strong));
    font-weight: 800;
    box-decoration-break: clone;
  }
  .bot-pill > span {
    display: inline-block;
    vertical-align: middle;
  }
  .dispatch-msg {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
  }
  .dispatch-badge {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    border: 0;
    padding: 0;
    background: transparent;
    color: var(--text-strong);
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
  .dispatch-badge:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 3px;
    border-radius: 4px;
  }
  /* La línea de quién, qué y estado se parte en estrecho en vez de salirse. */
  .dispatch-state {
    flex: 1 1 auto;
    min-width: 0;
    color: var(--text-strong);
    overflow-wrap: anywhere;
  }
  .dispatch-kind {
    font-size: 0.72rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }
  .dispatch-msg .sys-more {
    flex-basis: 100%;
  }
  .dispatch-msg .sys-more > summary {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .message-route,
  .reviewer-link {
    align-self: flex-start;
    border: 0;
    padding: 2px 6px;
    border-radius: 999px;
    background: var(--surface);
    color: var(--text-strong);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .message-route-label {
    display: inline-flex;
    align-self: flex-start;
    padding: 2px 6px;
    border-radius: 999px;
    background: var(--surface);
    color: var(--text-strong);
    font-size: 12px;
  }
  .message-route:focus-visible,
  .reviewer-link:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .waiting-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 12px;
    width: calc(100% - 2 * var(--chat-gutter));
    max-width: var(--chat-width);
    margin: 8px auto 0;
    padding: 6px 10px;
    border-radius: 10px;
    border: 1px solid var(--control-line);
    background: var(--surface);
    color: var(--muted);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .waiting-bar > div, .waiting-phase {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
    min-width: 0;
  }
  .waiting-bar strong {
    color: var(--text-strong);
  }
  .waiting-bar button {
    font: inherit;
    font-weight: 800;
    padding: 3px 9px;
    border: 1px solid var(--control-line);
    border-radius: 8px;
    background: var(--bg-dark);
    color: var(--blue);
    cursor: pointer;
  }
  .waiting-bar button:disabled {
    color: var(--muted);
    cursor: default;
  }
  main :global(:is(button, summary, a, [tabindex]):focus-visible) {
    outline: 2px solid var(--cyan);
    outline-offset: -2px;
  }
  .user-msg {
    align-self: flex-end;
    max-width: 80%;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 8px;
  }
  .user-msg .user {
    max-width: 100%;
  }
  /* Citas (#382): el pasaje citado, aparte, y a qué responde el mensaje. */
  .bubble blockquote {
    margin: 0 0 8px;
    padding: 2px 0 2px 10px;
    border-left: 3px solid var(--quote-line);
    opacity: 0.85;
    font-size: 14px;
    white-space: pre-wrap;
  }
  .bubble blockquote:last-child {
    margin-bottom: 0;
  }
  .replied {
    max-width: 100%;
    background: none;
    border: 0;
    color: var(--muted);
    font-size: 12px;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    padding: 0 4px;
  }
  .replied:hover {
    color: var(--text);
  }
  .replying {
    margin: 0 auto 6px;
    width: calc(100% - 2 * var(--chat-gutter));
    max-width: var(--chat-width);
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 10px;
    border-left: 3px solid var(--blue);
    border-radius: 8px;
    background: var(--surface-2);
    font-size: 13px;
    color: var(--muted);
  }
  .replying span {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .quote-btn {
    position: absolute;
    transform: translate(-50%, -115%);
    z-index: 5;
    padding: 4px 12px;
    border-radius: 999px;
    border: 0;
    background: var(--blue);
    color: var(--bg);
    font-weight: 800;
    font-size: 13px;
    cursor: pointer;
    box-shadow: 0 4px 14px var(--shadow);
  }
  /* Reacciones y acciones bajo cada mensaje (#379). */
  .msg-foot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    min-height: 22px;
  }
  .user-msg .msg-foot {
    justify-content: flex-end;
  }
  .reaction {
    border: 1px solid var(--line);
    background: var(--surface-2);
    border-radius: 999px;
    padding: 1px 8px;
    font-size: 14px;
    cursor: pointer;
  }
  .reaction:hover:not(:disabled) {
    border-color: var(--blue);
  }
  .actions {
    position: relative;
    display: inline-flex;
    gap: 2px;
    opacity: 0;
    transition: opacity 0.12s;
  }
  .user-msg:hover .actions,
  .bot-msg:hover .actions,
  .msg-foot.open .actions,
  .actions:focus-within {
    opacity: 1;
  }
  .when {
    align-self: center;
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
    padding: 2px 6px;
    font-variant-numeric: tabular-nums;
  }
  .act {
    background: none;
    border: 0;
    color: var(--muted);
    font-size: 12px;
    font-weight: 700;
    padding: 2px 6px;
    border-radius: 8px;
    cursor: pointer;
  }
  .act:hover:not(:disabled) {
    color: var(--text);
    background: var(--surface-2);
  }
  .picker {
    position: absolute;
    bottom: 100%;
    left: 0;
    z-index: 4;
    display: flex;
    gap: 2px;
    padding: 4px;
    border-radius: 999px;
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: 0 4px 14px var(--shadow-light);
  }
  .user-msg .picker {
    left: auto;
    right: 0;
  }
  .pick {
    background: none;
    border: 0;
    font-size: 18px;
    padding: 2px 4px;
    border-radius: 8px;
    cursor: pointer;
  }
  .pick:hover,
  .pick.on {
    background: var(--surface-2);
  }
  /* Envíos sin confirmar o fallidos (#384). */
  .user-msg.pending .user {
    opacity: 0.6;
  }
  .user-msg.failed .user {
    opacity: 1;
    box-shadow: 0 0 0 2px var(--red);
  }
  .sendstate {
    font-size: 12px;
    color: var(--muted);
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    justify-content: flex-end;
  }
  .sendstate.err {
    color: var(--red);
  }
  /* Posponer y archivar (#381). */
  .snooze-wrap {
    position: relative;
  }
  .snooze-menu {
    position: absolute;
    right: 0;
    top: 100%;
    z-index: 6;
    margin-top: 4px;
    display: flex;
    flex-direction: column;
    min-width: 200px;
    padding: 4px;
    border-radius: 12px;
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: 0 6px 20px var(--shadow);
  }
  .snooze-menu button {
    text-align: left;
    background: none;
    border: 0;
    color: var(--text);
    padding: 8px 10px;
    border-radius: 8px;
    font-size: 14px;
    cursor: pointer;
  }
  .snooze-menu button:hover {
    background: var(--surface-2);
  }
  .snoozed {
    display: flex;
    gap: 10px;
    align-items: center;
    padding: 6px 28px;
    font-size: 13px;
    color: var(--yellow);
    border-bottom: 1px solid var(--line);
  }
  /* El mensaje al que se ha saltado desde la búsqueda. */
  .flash {
    border-radius: 14px;
    animation: flash 2.6s ease-out;
  }
  @keyframes flash {
    0%,
    35% {
      box-shadow: 0 0 0 3px var(--yellow);
      background: var(--warning-wash);
    }
    100% {
      box-shadow: 0 0 0 3px transparent;
      background: transparent;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .flash {
      animation: none;
      box-shadow: 0 0 0 3px var(--yellow);
    }
    .typing i, .streaming .md :global(> :last-child)::after {
      animation: none;
    }
    .actions, .chip {
      transition: none;
    }
  }
  .bot-msg {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-width: 88%;
    min-width: 0;
    align-items: flex-start;
  }
  .author {
    font-size: 13px;
    font-weight: 800;
    color: var(--muted);
    padding-left: 2px;
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .mentions {
    position: absolute;
    inset-inline-start: 0;
    bottom: calc(100% + 6px);
    z-index: 30;
    list-style: none;
    margin: 0;
    padding: 6px;
    width: min(360px, 100%);
    background: var(--surface-2);
    border: 2px solid var(--line);
    border-radius: 14px;
    box-shadow: 0 10px 30px var(--shadow);
  }
  form .mentions button {
    width: 100%;
    height: auto;
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: 8px;
    padding: 4px 10px 4px 4px;
    border-radius: 10px;
    background: none;
    color: var(--text);
    font-weight: 800;
    font-size: 15px;
    text-align: left;
  }
  form .mentions button.sel,
  form .mentions button:hover {
    background: var(--surface);
    color: var(--text-strong);
  }
  .mentions small {
    font-weight: 600;
    color: var(--muted);
  }
  .mentions .all {
    width: 30px;
    text-align: center;
    font-family: var(--mono);
    color: var(--cyan);
  }
  .bot {
    position: relative;
    background: var(--surface);
    border-radius: 20px 20px 20px 6px;
    color: var(--text);
  }
  /* El acento no tiñe el fondo del texto. El contorno separa incluso un relleno del
     mismo color que la superficie en un tema claro u oscuro. */
  .bot::before {
    content: '';
    position: absolute;
    inset-block: 9px;
    inset-inline-start: 5px;
    width: 5px;
    border-radius: 999px;
    background: var(--bot-accent);
    box-shadow: 0 0 0 1px var(--bot-accent-outline);
    pointer-events: none;
  }
  .bot.failed {
    border: 1px solid var(--error-line);
  }
  .err {
    color: var(--red);
    font-size: 14px;
    margin-top: 6px;
  }
  /* Reintentar un turno que terminó sin respuesta (#360). */
  .retry {
    flex: none;
    margin-left: 8px;
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text);
    border-radius: 999px;
    padding: 2px 10px;
    font-size: 12px;
    font-weight: 700;
    cursor: pointer;
  }
  .retry:hover:not(:disabled) {
    border-color: var(--blue);
  }
  .retry:disabled,
  .retry[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  /* Cancela el turno de un mensaje que sigue llegando (#86). */
  .cancel-turn {
    flex: none;
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text);
    border-radius: 999px;
    padding: 2px 10px;
    font-size: 12px;
    font-weight: 700;
    cursor: pointer;
  }
  .cancel-turn:hover:not(:disabled) {
    border-color: var(--blue);
  }
  .cancel-turn:disabled,
  .cancel-turn[aria-disabled='true'] {
    opacity: 0.5;
    cursor: default;
  }
  /* Plan vivo del turno (#363). */
  .plan {
    margin: 4px 0 0 6px;
    font-size: 13px;
    color: var(--soft);
    max-width: 100%;
  }
  .plan summary {
    cursor: pointer;
    font-weight: 700;
    color: var(--muted);
  }
  .plan ol {
    list-style: none;
    margin: 4px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .plan li {
    display: flex;
    gap: 6px;
    overflow-wrap: anywhere;
  }
  .plan li .mark {
    width: 1em;
    flex: none;
    text-align: center;
  }
  .plan li.completed {
    color: var(--muted);
    text-decoration: line-through;
  }
  .plan li.completed .mark {
    color: var(--green);
  }
  .plan li.in_progress {
    color: var(--text);
    font-weight: 700;
  }
  /* Preguntas laterales (#362): fuera del hilo, sobre el compositor. */
  .asides {
    display: flex;
    flex-direction: column;
    gap: 6px;
    width: calc(100% - 2 * var(--chat-gutter));
    max-width: var(--chat-width);
    margin: 0 auto;
    padding: 0 0 6px;
    max-height: 40vh;
    overflow-y: auto;
  }
  .aside {
    border: 1px dashed var(--line);
    border-radius: 10px;
    background: var(--surface-2);
    padding: 6px 10px;
    font-size: 14px;
  }
  .aside-head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .aside-head .kicker {
    font-size: 11px;
    font-weight: 800;
    color: var(--muted);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .aside-head .x {
    margin-left: auto;
    border: 0;
    background: none;
    color: var(--muted);
    cursor: pointer;
    font-size: 16px;
  }
  .aside .q {
    margin: 2px 0 4px;
    color: var(--soft);
    font-style: italic;
    overflow-wrap: anywhere;
  }
  .aside .err {
    margin: 0;
    color: var(--red);
  }
  .tool {
    font-family: var(--mono);
    font-size: 12px;
    color: var(--muted);
    padding-left: 6px;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .md :global(p) {
    margin: 0 0 0.6em;
  }
  .md :global(p:last-child),
  .md :global(ul:last-child),
  .md :global(ol:last-child),
  .md :global(pre:last-child) {
    margin-bottom: 0;
  }
  .md :global(.h) {
    font-weight: 900;
    color: var(--text-strong);
  }
  .md :global(strong) {
    font-weight: 900;
    color: var(--text-strong);
  }
  .md :global(ul),
  .md :global(ol) {
    margin: 0 0 0.6em;
    padding-left: 1.3em;
  }
  .md :global(.md-file) {
    display: inline;
    padding: 0 4px;
    background: var(--bg-dark);
    border: 0;
    border-radius: 4px;
    color: var(--blue);
    font: inherit;
    font-family: var(--mono);
    text-align: left;
    text-decoration: underline;
    overflow-wrap: anywhere;
    cursor: pointer;
  }
  .md :global(.md-diagram) {
    overflow: auto;
  }
  .md :global(.md-code-block) {
    display: flow-root;
    max-width: 100%;
  }
  .md :global(.md-table) {
    max-width: 100%;
    overflow-x: auto;
    margin: 0 0 0.6em;
  }
  .md :global(table) {
    border-collapse: collapse;
  }
  .md :global(th), .md :global(td) {
    border: 1px solid var(--line);
    padding: 5px 8px;
    text-align: start;
  }
  .md :global(code) {
    font-family: var(--mono);
    font-size: 0.86em;
    background: var(--bg-dark);
    border-radius: 6px;
    padding: 1px 5px;
  }
  .md :global(pre) {
    box-sizing: border-box;
    max-width: 100%;
    background: var(--bg-dark);
    border: 1px solid var(--line);
    border-radius: 12px;
    padding: 12px 14px;
    overflow-x: auto;
    margin: 0 0 0.6em;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
    font-size: 13px;
  }
  .streaming .md :global(> :last-child)::after {
    content: '▍';
    color: var(--cyan);
    animation: blink 1s steps(2) infinite;
    margin-left: 1px;
  }
  .typing {
    display: inline-flex;
    gap: 5px;
    padding: 4px 0;
  }
  .typing i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--muted);
    animation: pulse 1.2s infinite;
  }
  .typing i:nth-child(2) {
    animation-delay: 0.2s;
  }
  .typing i:nth-child(3) {
    animation-delay: 0.4s;
  }
  @keyframes pulse {
    0%,
    100% {
      opacity: 0.25;
    }
    50% {
      opacity: 1;
    }
  }
  @keyframes blink {
    to {
      visibility: hidden;
    }
  }
  .welcome {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    color: var(--soft);
    margin-top: 8vh;
    gap: 4px;
  }
  .welcome p {
    margin: 0;
    font-size: 17px;
    max-width: 460px;
    overflow-wrap: anywhere;
    line-height: 1.5;
  }
  .welcome .hi {
    font-size: 24px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 10px;
    margin-top: 22px;
  }
  .chip {
    border: 2px solid var(--line);
    background: var(--surface-2);
    color: var(--text);
    border-radius: 999px;
    padding: 10px 18px;
    font-weight: 800;
    font-size: 15px;
    cursor: pointer;
    transition: border-color 0.15s, background 0.15s;
  }
  .chip:hover:not(:disabled) {
    border-color: var(--blue);
    background: var(--surface);
  }
  .suggestion-confirm {
    display: grid;
    gap: 8px;
    width: min(100%, 520px);
    margin-top: 12px;
    padding: 14px 16px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    text-align: left;
  }
  .suggestion-confirm h2 {
    margin: 0;
    color: var(--text-strong);
    font-size: 16px;
  }
  .suggestion-confirm p {
    max-width: none;
    font-size: 14px;
  }
  .suggestion-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    margin-top: 4px;
  }
  .welcome code {
    font-family: var(--mono);
    font-size: 12px;
    color: var(--muted);
  }
  .offline-title { color: var(--text-strong); font-weight: 800; }
  .offline-command { display: grid; justify-items: center; gap: 4px; margin-top: 8px; }
  .offline-command code { padding: 8px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); }
  .retry-connection { min-height: 44px; margin-top: 12px; }
  .notice {
    margin: 0 auto;
    width: calc(100% - 2 * var(--chat-gutter));
    max-width: var(--chat-width);
    padding: 10px 14px;
    border-radius: 12px;
    background: var(--error-bg);
    color: var(--error-text);
    font-size: 14px;
    display: flex;
    gap: 10px;
    align-items: center;
    overflow-wrap: anywhere;
  }
  .notice button {
    margin-left: auto;
    background: none;
    border: 0;
    color: inherit;
    font-size: 18px;
    cursor: pointer;
  }
  .composer {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-width: var(--chat-width);
    width: calc(100% - 2 * var(--chat-gutter));
    margin: 10px auto 18px;
    padding: 6px 8px 8px;
    border-radius: 18px;
    border: 2px solid var(--control-line);
    background: var(--bg-dark);
    flex: none;
  }
  .composer:focus-within {
    border-color: var(--cyan);
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .tools .gap {
    flex: 1;
  }
  textarea {
    width: 100%;
    min-height: 40px;
    max-height: 200px;
    padding: 9px 10px;
    border: 0;
    background: none;
    color: var(--text);
    font-size: 16px;
    line-height: 1.35;
    resize: none;
    outline: none;
  }
  textarea::placeholder {
    color: var(--muted);
  }
  .composer button {
    width: 40px;
    height: 40px;
    border-radius: 12px;
    border: 0;
    background: var(--blue);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .composer button.clip {
    width: 36px;
    height: 36px;
    background: none;
    color: var(--soft);
  }
  .composer button.clip:hover:not(:disabled) {
    color: var(--text-strong);
    background: var(--surface-2);
  }
  main {
    position: relative;
  }
  .dropzone {
    position: absolute;
    inset: 10px;
    z-index: 20;
    border: 3px dashed var(--blue);
    border-radius: 20px;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
  }
  .dropzone span {
    font-size: 20px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .drafts {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    max-width: var(--chat-width);
    margin: 0 auto;
    width: calc(100% - 2 * var(--chat-gutter));
    padding: 12px 0 0;
  }
  .draft {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 6px 6px 6px;
    border-radius: 14px;
    background: var(--surface-2);
    border: 2px solid var(--line);
    max-width: 260px;
  }
  .draft.error {
    border-color: var(--error-line);
  }
  .draft img,
  .dext {
    flex: none;
    width: 44px;
    height: 44px;
    border-radius: 10px;
    object-fit: cover;
  }
  .dext {
    background: var(--bg-dark);
    color: var(--cyan);
    font-family: var(--mono);
    font-size: 11px;
    font-weight: 800;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .dmeta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .dname {
    font-weight: 800;
    font-size: 14px;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .dmeta small {
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .draft.error small {
    color: var(--red);
  }
  .x {
    flex: none;
    width: 26px;
    height: 26px;
    border-radius: 50%;
    border: 0;
    background: var(--bg-dark);
    color: var(--soft);
    font-size: 17px;
    line-height: 1;
    cursor: pointer;
  }
  .x:hover {
    color: var(--red);
  }
  .composer button.stop {
    background: var(--red);
  }
  .queue {
    max-width: var(--chat-width);
    width: calc(100% - 2 * var(--chat-gutter));
    margin: 0 auto;
    padding: 10px 0 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .qhead {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    font-size: 12px;
    color: var(--muted);
  }
  .qhead span {
    margin-right: auto;
  }
  .qitem {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    padding: 6px 8px 6px 12px;
    border-radius: 12px;
    border: 2px dashed var(--line);
    background: var(--bg-dark);
    opacity: 0.8;
  }
  .qitem.mine {
    opacity: 1;
    border-style: solid;
  }
  .qitem.urgent {
    border-color: var(--red);
  }
  .qwho {
    flex: none;
    font-size: 12px;
    font-weight: 800;
    color: var(--cyan);
  }
  .qtext {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text);
  }
  .qfiles {
    flex: none;
    color: var(--muted);
  }
  .qedit {
    flex: 1;
    min-width: 0;
    padding: 4px 8px;
    border-radius: 8px;
    border: 2px solid var(--control-line);
    background: var(--bg);
    color: var(--text);
    font-size: 14px;
  }
  .qlink {
    flex: none;
    background: none;
    border: 0;
    color: var(--blue);
    font-size: 12px;
    font-weight: 700;
    cursor: pointer;
  }
  .qlink.now {
    padding: 4px 10px;
    border-radius: 8px;
    border: 1px solid var(--control-line);
  }
  .qlink:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .composer button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
