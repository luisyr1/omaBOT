<!--
  Chat rápido (#94): ventana pequeña y sin bordes que abre `omabot rapido` (un `bind` de
  Hyprland) o un enlace omabot://. Habla con el Coordinador o con el último bot con el que
  hablaste en la app (lo cambia su botón; Tab solo navega), con su mascota y la respuesta en directo. Intro envía;
  Esc o perder el foco la esconden; Ctrl+O, «Abrir en la app». Con el bot ocupado, «Parar» o
  Esc dos veces lo paran en cascada (#358); un solo Esc la esconde al pasar el plazo.

  Un enlace `prompt` muestra una vista previa separada del borrador y pide confirmación.
  No usa el store de la ventana principal (ni sus avisos de escritorio): solo lo que pinta.
  Una petición de secreto (#340) solo se avisa aquí, con «Abrir en la app»: el campo del
  secreto vive en la ventana principal, para que nunca haya dos que lo puedan enviar.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { failureParts, mergeChatHistory, newClientId, openNamedFile, settledChat } from './chat';
  import { language, t } from './i18n';
  import { usageWaitOf, usageWaitTime, type UsageWait } from './usage-wait';
  import { responseAnnouncementState } from './quick-announcements';
  import { quickChatAnnouncementConnection } from './quick-chat-connection';
  import { createLiveAnnouncementQueue } from './live-announcement';
  import { invoke, listen, onWindowFocusChanged } from './transport';
  import ChatActivity from './ChatActivity.svelte';
  import QuickCapture from './QuickCapture.svelte';
  import Mascot from './Mascot.svelte';
  import { api, onConnection, onDaemonEvent, onQuickShown } from './api';
  import { setRunning } from './anim';
  import { lookFor, nameOf } from './look';
  import { filePathLinks } from './library-view';
  import { renderMarkdown } from './markdown';
  import { channelFor, LAST_BOT_KEY, messageToSend, pendingSecretAsks, promptTarget, quickTargets, updateSecretAsks, type Prefill } from './quick';
  import { DOUBLE_ESC_MS, describeStop, secondEsc } from './stop';
  import { templates } from './templates.svelte';
  import type { Bot, BotState, Channel, ConnectionInfo, DaemonEvent, Message, Question, TimelineEntry } from './types';

  function openMessagePath(line: Line, path: string) {
    const { id, bot_id: botId } = line;
    if (!botId) return;
    void openNamedFile(path, lines, {
      own: () => api.openBotLibraryFile(botId, { source: 'message_path', message_id: id, path }),
      attachment: api.openAttachment,
    }).then((why) => { if (why) notice = t(why.key, why.params, $language); });
  }

  interface Line {
    id: string;
    bot_id: string | null;
    system: boolean;
    text: string;
    streaming: boolean;
    attachments?: Message['attachments'];
    tool?: string;
  }

  /** Mensajes del canal que se ven (el resto, en la app). */
  const SHOWN = 6;

  let connection = $state<ConnectionInfo>({ state: 'connecting', socket: '' });
  let bots = $state<Bot[]>([]);
  let channels = $state<Channel[]>([]);
  let states = $state<Record<string, BotState>>({});
  let lines = $state<Line[]>([]);
  let connectionRevision = 0;
  /** Peticiones de secreto pendientes: se avisan y se abren en la app, nunca se responden aquí. */
  let secretAsks = $state<Question[]>([]);
  let lastBotId = $state<string | null>(readLastBot());
  /** Bot elegido a mano (botón del otro bot); si no, el primero de `targets`. */
  let chosen = $state<string | null>(null);
  let text = $state('');
  // Si se pierde el acuse, una recarga parcial del equipo no debe redirigir el borrador.
  let draftTarget = $state<{ bot: Bot; channelId: string } | null>(null);
  let pendingPrompt = $state<Prefill | null>(null);
  let notice = $state<string | null>(null);
  let liveAnnouncement = $state(responseAnnouncementState());
  let announcementVisible = $state(false);
  let sending = $state(false);
  let captureOpen = $state(false);
  let choosingCapture = false;
  let input: HTMLTextAreaElement | undefined = $state();
  let scroller: HTMLDivElement | undefined = $state();
  let liveRegion: HTMLParagraphElement | undefined = $state();
  const liveQueue = createLiveAnnouncementQueue(() => liveRegion);
  const announcements = quickChatAnnouncementConnection(
    () => liveAnnouncement,
    (state) => { liveAnnouncement = state; },
    (botId) => nameOf(bots.find((b) => b.id === botId)),
    (revision) => liveQueue.setContext(revision),
    (revision, responseId, text, terminal) => liveQueue.enqueue(revision, responseId, text, terminal),
  );

  $effect(() => {
    announcements.syncContext(channel?.id ?? null, announcementVisible, bot?.id ?? null);
  });

  const connected = $derived(connection.state === 'connected');
  const targets = $derived(quickTargets(bots, lastBotId));
  const currentBot = $derived(bots.find((b) => b.id === (draftTarget?.bot.id ?? chosen)));
  const bot = $derived(currentBot ?? draftTarget?.bot ?? targets[0]);
  const channel = $derived.by(() => {
    const ch = channelFor(bot, channels);
    if (draftTarget && (!currentBot || ch?.id !== draftTarget.channelId)) return undefined;
    return ch;
  });
  let captureDestination: string | undefined;
  $effect(() => {
    const destination = `${bot?.id ?? ''}:${channel?.id ?? ''}`;
    if (captureDestination !== undefined && captureDestination !== destination) {
      captureOpen = false;
      choosingCapture = false;
    }
    captureDestination = destination;
  });
  const recipient = $derived(pendingPrompt ? promptTarget(pendingPrompt, bots, channels, targets[0]) : null);
  const botState = $derived<BotState>(connected ? ((bot && states[bot.id]) || 'idle') : 'sleeping');
  const busy = $derived(['thinking', 'working', 'waiting_approval'].includes(botState));
  /** Primer Esc con el bot ocupado: el segundo lo para; si no llega, se esconde. */
  let escArmedAt = $state<number | null>(null);
  let escTimer: ReturnType<typeof setTimeout> | undefined;

  function readLastBot(): string | null {
    try {
      return localStorage.getItem(LAST_BOT_KEY);
    } catch {
      return null;
    }
  }

  function toLine(m: Message): Line {
    return {
      id: m.id,
      bot_id: m.author.kind === 'bot' ? m.author.bot_id : null,
      system: m.author.kind === 'system',
      text: m.text,
      streaming: false,
      attachments: m.attachments,
    };
  }

  async function loadAll() {
    const revision = connectionRevision;
    try {
      const [b, c, s, q] = await Promise.all([
        api.listBots(),
        api.listChannels(),
        api.botStates(),
        api.listQuestions().catch(() => [] as Question[]),
        templates.load(),
      ]);
      if (revision !== connectionRevision) return;
      secretAsks = pendingSecretAsks(q);
      bots = b;
      channels = c;
      states = Object.fromEntries(s.map((x) => [x.bot_id, x.state]));
      notice = null;
      await loadLines();
    } catch (e) {
      if (revision === connectionRevision) notice = `No se pudo cargar omaBOT: ${e}`;
    }
  }

  async function loadLines() {
    const ch = channel;
    if (!ch) {
      lines = [];
      return;
    }
    const revision = connectionRevision;
    const before = new Set(settledChat(lines).map((l) => l.id));
    const history = (await api.listMessages(ch.id, SHOWN)).map(toLine);
    if (channel?.id !== ch.id || revision !== connectionRevision) return;
    lines = mergeChatHistory(history, lines, before).slice(-SHOWN);
    const sleeper = bot;
    if (sleeper && states[sleeper.id] === 'sleeping') void recoverWait(ch.id, sleeper.id, revision).catch(() => {});
    await scrollDown();
  }

  /** Turnos que esperan a que se reinicie el límite de uso. */
  let waits = $state<Record<string, UsageWait>>({});
  function noteWait(entry: TimelineEntry) {
    const found = usageWaitOf(entry);
    if (found?.wait) waits[found.turn] = found.wait;
    else if (found) delete waits[found.turn];
  }
  /** Al abrir la ventana con un turno esperando, su actividad dice por qué. */
  async function recoverWait(channelId: string, botId: string, revision: number) {
    const [{ active_replies: active = [] }, { entries }] = await Promise.all([
      api.channelHistory(channelId, 1), api.botTimeline(botId, 50),
    ]);
    if (channel?.id !== channelId || revision !== connectionRevision || states[botId] !== 'sleeping') return;
    for (const { turn_id } of active.filter((reply) => reply.bot_id === botId)) {
      for (const entry of entries) if (entry.turn_id === turn_id) noteWait(entry);
      if (waits[turn_id]) ensure(turn_id, botId);
    }
    await scrollDown();
  }

  async function scrollDown() {
    await tick();
    scroller?.scrollTo({ top: scroller.scrollHeight });
  }

  function ensure(id: string, botId: string): Line {
    let l = lines.find((x) => x.id === id);
    if (!l) {
      lines.push({ id, bot_id: botId, system: false, text: '', streaming: true });
      if (lines.length > SHOWN * 2) lines.splice(0, lines.length - SHOWN * 2);
      l = lines[lines.length - 1];
    }
    return l;
  }

  function apply(e: DaemonEvent) {
    announcements.event(e);
    const here = (channelId: string) => channel?.id === channelId;
    switch (e.type) {
      case 'message_created':
        if (here(e.message.channel_id)) {
          const at = lines.findIndex((l) => l.id === e.message.id);
          if (at < 0) lines.push(toLine(e.message));
          // El aviso de un turno fallido trae el id de la burbuja que seguía «Pensando…».
          else if (e.message.author.kind === 'system') lines[at] = toLine(e.message);
          void scrollDown();
        }
        break;
      case 'message_delta':
        if (here(e.channel_id)) {
          const l = ensure(e.message_id, e.bot_id);
          if (l.streaming) l.text += e.delta;
          void scrollDown();
        }
        break;
      case 'message_done':
        if (here(e.channel_id)) {
          const l = ensure(e.message_id, e.bot_id);
          l.text = e.text;
          l.streaming = false;
          l.tool = undefined;
          void scrollDown();
        }
        break;
      case 'turn_cancelled':
        if (here(e.channel_id)) {
          const l = lines.find((x) => x.id === e.message_id);
          if (l) {
            l.streaming = false;
            if (e.text) l.text = e.text;
          }
        }
        break;
      case 'error': {
        // Lo cuenta el aviso con el mismo id que deja omabotd. Si no llega, que no siga «pensando».
        const { message, message_id: id } = e;
        if (!id || e.bot_id !== bot?.id) break;
        setTimeout(() => {
          const at = lines.findIndex((l) => l.id === id);
          // Sin burbuja, el turno puede ser de otra conversación: lo cuenta la app.
          if (lines[at]?.streaming) lines[at] = { ...lines[at], system: true, streaming: false, text: message };
        }, 1500);
        break;
      }
      case 'timeline_entry':
        noteWait(e.entry);
        break;
      case 'tool_activity': {
        const l = lines.find((x) => x.id === e.message_id);
        if (l) l.tool = e.detail ?? e.tool;
        break;
      }
      case 'bot_state_changed':
        states[e.bot_id] = e.state;
        break;
      case 'question_asked':
      case 'question_answered':
      case 'question_expired':
        if (e.question.secret || e.question.form || secretAsks.some((q) => q.id === e.question.id))
          secretAsks = updateSecretAsks(secretAsks, e.question);
        break;
      case 'bot_created':
      case 'bot_updated':
      case 'bot_deleted':
      case 'channel_created':
      case 'channel_updated':
        void loadAll();
        break;
    }
  }

  /** La ventana se enseña: recoge el texto de un enlace, si lo hay, y pone el foco. */
  async function shown() {
    setRunning(true);
    lastBotId = readLastBot();
    announcementVisible = true;
    const prefill = await api.quickTake().catch(() => null);
    if (prefill) {
      captureOpen = false;
      choosingCapture = false;
      pendingPrompt = prefill;
    }
    if (connected) await loadLines().catch(() => {});
    await focusComposer();
  }

  async function focusComposer() {
    await tick();
    input?.focus();
    input?.setSelectionRange(text.length, text.length);
  }

  function cancelPrompt() {
    if (sending) return;
    pendingPrompt = null;
    void focusComposer();
  }

  function hide() {
    disarmEsc();
    captureOpen = false;
    choosingCapture = false;
    announcementVisible = false;
    setRunning(false);
    void api.quickHide();
  }

  function disarmEsc() {
    escArmedAt = null;
    if (escTimer) clearTimeout(escTimer);
    escTimer = undefined;
  }

  /** Para al bot y, en cascada, lo que encargó (#358). */
  async function stopBot() {
    disarmEsc();
    if (!bot || !connected) return;
    const requestId = activeRequestId;
    announcements.stopRequested(requestId);
    try {
      const stopped = await api.stop(bot.id);
      notice = describeStop(stopped);
      if (stopped.turn_ids.length) {
        announcements.stopped(requestId, stopped.turn_ids, `${nameOf(bot)} dejó de responder.`);
      } else {
        announcements.stopFinished(requestId);
      }
    } catch (e) {
      announcements.stopFinished(requestId);
      notice = `No se pudo parar: ${e}`;
    }
    input?.focus();
  }

  function onEsc() {
    if (!busy) {
      hide();
      return;
    }
    if (secondEsc(escArmedAt, Date.now())) {
      void stopBot();
      return;
    }
    escArmedAt = Date.now();
    if (escTimer) clearTimeout(escTimer);
    escTimer = setTimeout(hide, DOUBLE_ESC_MS);
  }

  /** Id del último envío que falló (#384): si se reintenta el mismo texto, va con el mismo id
   * y omabotd no lo duplica aunque la primera vez llegara. */
  let lastTry = $state<{ text: string; channelId: string; id: string } | null>(null);
  let activeRequestId: number | null = null;

  async function send(confirmed?: Prefill) {
    if (captureOpen) return;
    const ch = confirmed ? recipient?.channel : channel;
    const to = confirmed ? recipient?.bot : bot;
    const body = messageToSend(text, pendingPrompt, confirmed);
    if (!ch || !body || sending || !connected) return;
    if (!confirmed && to) draftTarget = { bot: to, channelId: ch.id };
    sending = true;
    const revision = connectionRevision;
    const requestId = announcements.begin(ch.id, to?.id ?? '');
    activeRequestId = requestId;
    const clientId = lastTry?.text === body && lastTry.channelId === ch.id ? lastTry.id : newClientId();
    lastTry = { text: body, channelId: ch.id, id: clientId };
    try {
      const acc = await api.sendMessage(ch.id, body, [], 'queue', { clientId });
      lastTry = null;
      if (confirmed && pendingPrompt === confirmed) {
        pendingPrompt = null;
      } else if (!confirmed && text.trim() === body) {
        draftTarget = null;
        text = '';
      }
      // El envío de un enlace no cambia el destino del borrador que se estaba escribiendo.
      if (!confirmed && draftTarget && acc.delivery === 'queued') {
        notice = 'El mensaje anterior está en cola.' + (acc.note ? ` ${acc.note}` : '');
      } else {
        notice = acc.note ?? (acc.delivery === 'queued'
          ? `${nameOf(to)} está ocupado: tu mensaje espera en la cola.`
          : confirmed && channel?.id !== ch.id ? `Enlace enviado a #${ch.name}.` : null);
      }
      if (connectionRevision === revision && channel?.id === ch.id && acc.delivery === 'started') {
        const responders = acc.responders?.length ? acc.responders : [acc];
        for (const r of responders) ensure(r.reply_id, r.bot_id);
        announcements.accepted(ch.id, acc, requestId);
      } else {
        announcements.failed(requestId);
      }
      await scrollDown();
    } catch (e) {
      if (!announcements.failed(requestId)) notice = `No se pudo enviar: ${e}`;
    } finally {
      if (activeRequestId === requestId) activeRequestId = null;
      sending = false;
      await focusComposer();
    }
  }

  function cycle() {
    if (draftTarget || targets.length < 2 || !bot) return;
    captureOpen = false;
    choosingCapture = false;
    const i = targets.findIndex((b) => b.id === bot.id);
    const next = targets[(i + 1) % targets.length];
    chosen = next.id;
    lines = [];
    void loadLines().catch(() => {});
  }

  function openInApp(botId = bot?.id) {
    announcementVisible = false;
    captureOpen = false;
    choosingCapture = false;
    setRunning(false);
    void api.quickOpenInApp(botId);
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (pendingPrompt) {
      if (e.key === 'Escape') {
        e.preventDefault();
        cancelPrompt();
      }
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      onEsc();
    } else if (e.key.toLowerCase() === 'o' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      openInApp();
    }
  }

  function onInputKey(e: KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
    }
  }

  onMount(() => {
    const cleanups: (() => void)[] = [];
    let blurTimer: ReturnType<typeof setTimeout> | undefined;
    let everFocused = false;
    void (async () => {
      cleanups.push(await onDaemonEvent(apply));
      let received = false;
      cleanups.push(
        await onConnection((c) => {
          received = true;
          const was = connection.state;
          if (c.state === 'disconnected') {
            connectionRevision++;
            lines = settledChat(lines);
          }
          connection = c;
          if (c.state === 'connected' && was !== 'connected') void loadAll();
        }),
      );
      cleanups.push(await onQuickShown(() => void shown()));
      cleanups.push(await listen<string | null>('omabot:rapido-limpiar', (event) => {
        disarmEsc();
        captureOpen = false;
        choosingCapture = false;
        if (event.payload !== null) {
          const generation = event.payload;
          void tick().then(() => invoke('quick_cleaned', { generation })).catch(() => {});
        }
      }));
      // Perder el foco la esconde (con un respiro: al mapearse, Hyprland puede quitárselo y
      // devolvérselo en el mismo instante).
      cleanups.push(
        await onWindowFocusChanged((focused) => {
          if (blurTimer) clearTimeout(blurTimer);
          if (focused) {
            everFocused = true;
            return;
          }
          if (!everFocused) return;
          blurTimer = setTimeout(() => {
            if (!document.hasFocus() && !choosingCapture) hide();
          }, 150);
        }),
      );
      const initial = await api.connection();
      if (!received) {
        connection = initial;
        if (connected) await loadAll();
      }
      await shown();
    })();
    return () => {
      if (blurTimer) clearTimeout(blurTimer);
      liveQueue.destroy();
      for (const c of cleanups) c();
    };
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="quick">
  <header>
    <div class="who">
      <Mascot {...lookFor(bot)} state={botState} size={52} pad={2} />
      <div class="names">
        <strong>{bot ? nameOf(bot) : 'Tu asistente'}</strong>
        <span class="state">
          {#if !connected}
            sin conexión con omabotd
          {:else if channel}
            {bot?.is_front ? `#${channel.name}` : 'chat directo'}
          {/if}
        </span>
      </div>
    </div>
    <div class="actions">
      {#if targets.length > 1 && !draftTarget}
        <button class="ghost" onclick={cycle} title="Hablar con otro bot">
          {nameOf(targets.find((b) => b.id !== bot?.id))}
        </button>
      {/if}
      {#if busy}
        <button class="halt" onclick={stopBot} title="Para a {nameOf(bot)} y, en cascada, lo que encargó (Esc dos veces)">
          Parar <kbd>Esc Esc</kbd>
        </button>
      {/if}
      <button class="ghost" onclick={() => openInApp()} title="Abrir esta conversación en la app (Ctrl+O)">
        Abrir en la app <kbd>Ctrl O</kbd>
      </button>
    </div>
  </header>

  <div class="lines" bind:this={scroller}>
    {#each lines as l (l.id)}
      {#if l.system}
        {@const failure = failureParts(l.text)}
        <div class="system">
          {failure.what}
          {#if failure.original}
            <details><summary>{t('failure.original', {}, $language)}</summary>{failure.original}</details>
          {/if}
        </div>
      {:else if l.bot_id === null}
        <div class="user">{l.text}</div>
      {:else}
        <div class="reply" class:streaming={l.streaming}>
          {#if l.bot_id !== bot?.id}<span class="from">{nameOf(bots.find((b) => b.id === l.bot_id))}</span>{/if}
          {#if l.text}
            <div class="md" use:filePathLinks={(path) => openMessagePath(l, path)}>
              {@html renderMarkdown(l.text, { filePaths: !l.streaming, diagrams: !l.streaming, chatCode: l.streaming ? 'streaming' : 'complete' })}
            </div>
          {:else if waits[l.id]}
            <p class="wait" role="status">{t('usageWait.title', {}, $language)}
              {t('usageWait.until', { bot: nameOf(bots.find((b) => b.id === l.bot_id)), time: usageWaitTime(waits[l.id].until, $language) }, $language)}</p>
          {:else}
            <ChatActivity label={l.tool ? `${l.tool}…` : 'Pensando…'} />
          {/if}
        </div>
      {/if}
    {:else}
      <p class="empty">
        {connected ? `Pregúntale lo que quieras a ${nameOf(bot)}.` : 'Esperando a omabotd…'}
      </p>
    {/each}
  </div>
  <p bind:this={liveRegion} class="sr" role="status" aria-live="polite" aria-atomic="true"></p>

  {#each secretAsks as q (q.id)}
    <p class="secret-ask">
      {#if q.secret}
        🔑 {nameOf(bots.find((b) => b.id === q.bot_id))} te pide el secreto <code>${q.secret.name}</code>.
        Se da en la app, en un campo privado.
      {:else}
        ❓ {nameOf(bots.find((b) => b.id === q.bot_id))} te pregunta «{q.form?.prompt}» con
        {q.form?.fields.length === 1 ? 'opciones' : `${q.form?.fields.length} campos`}. Se responde en la app.
      {/if}
      <button class="ghost" onclick={() => openInApp(q.bot_id)}>Abrir en la app</button>
    </p>
  {/each}

  {#if escArmedAt !== null && busy}
    <p class="notice">Pulsa Esc otra vez para parar a {nameOf(bot)}.</p>
  {:else if notice}
    <p class="notice">
      {notice}
      {#if draftTarget && !lastTry && !sending && !pendingPrompt}
        Tu borrador sigue sin enviar.
        {#if !channel}Espera a que vuelva el canal original de {nameOf(bot)}.{/if}
      {/if}
    </p>
  {:else if connected && draftTarget && !sending && !pendingPrompt}
    <p class="notice">
      {#if !channel}
        {nameOf(bot)} no está disponible. Conservamos tu mensaje.
      {:else if lastTry?.text === text.trim() && lastTry.channelId === channel.id}
        Envío sin confirmar. Puedes reintentarlo con Intro.
      {:else}
        Tu borrador sigue dirigido a {nameOf(bot)}.
      {/if}
      Borra el texto para cambiar de bot.
    </p>
  {/if}
  {#if pendingPrompt}
    {#each [pendingPrompt] as preview (preview)}
      <section class="link-note" aria-label="Confirmación de enlace externo">
        <p>
          El texto viene de un enlace externo.
          {#if recipient?.channel}
            Se enviará a {nameOf(recipient.bot)} en #{recipient.channel.name}.
          {:else if connected}
            El destinatario del enlace no está disponible.
          {/if}
        </p>
        <pre>{preview.text}</pre>
        <button class="discard" onclick={cancelPrompt} disabled={sending}>Descartar enlace</button>
        <button
          class="send"
          onclick={() => send(preview)}
          disabled={!connected || sending || !recipient?.channel || !preview.text.trim()}
        >Confirmar y enviar</button>
      </section>
    {/each}
  {:else}
    {#if captureOpen}
      <QuickCapture ondiscard={() => { captureOpen = false; }} onpicking={(value) => { choosingCapture = value; }} />
    {/if}
    <div class="composer">
      <button class="ghost" type="button" onclick={() => { captureOpen = true; }} disabled={captureOpen}>Añadir captura</button>
      <textarea
        aria-label="Mensaje del chat rápido"
        bind:this={input}
        bind:value={text}
        oninput={(event) => { if (!event.currentTarget.value) draftTarget = null; }}
        onkeydown={onInputKey}
        rows="2"
        maxlength="20000"
        placeholder={connected ? `Escribe a ${nameOf(bot)}… (Intro envía, Mayús+Intro salto de línea)` : 'Sin conexión'}
        disabled={!connected}
      ></textarea>
      <button class="send" onclick={() => send()} disabled={captureOpen || !connected || !channel || sending || !text.trim()}>Enviar</button>
    </div>
  {/if}
  <footer>
    <kbd>Esc</kbd> {pendingPrompt ? 'descarta el enlace' : 'cierra'}
    {#if busy && !pendingPrompt} · <kbd>Esc</kbd> <kbd>Esc</kbd> para a {nameOf(bot)}{/if}
    · la conversación sigue en la app
  </footer>
</div>

<style>
  .wait { margin: 0; }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }

  .link-note p {
    margin: 0;
  }
  .link-note button {
    padding: 4px 10px;
  }
  .discard {
    background: transparent;
    border: 1px solid currentColor;
    border-radius: 8px;
    color: var(--bg);
    font-weight: 800;
    cursor: pointer;
  }
  .discard:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .link-note pre {
    max-height: 6rem;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    margin: 4px 0;
  }

  .secret-ask {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .secret-ask code {
    font-family: var(--mono);
    color: var(--text);
  }
  .secret-ask button {
    margin-left: 6px;
  }
  .quick {
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg);
    overflow: hidden;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px 6px 6px;
    border-bottom: 1px solid var(--line);
    background: var(--surface-2);
  }
  .who {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .names {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .names strong {
    color: var(--text-strong);
    font-weight: 900;
    font-size: 16px;
  }
  .state {
    color: var(--muted);
    font-size: 12px;
  }
  .actions {
    display: flex;
    gap: 6px;
    flex-shrink: 0;
  }
  .ghost {
    background: none;
    border: 1px solid var(--line);
    color: var(--soft);
    border-radius: 8px;
    min-height: 32px;
    padding: 4px 10px;
    font-size: 12px;
    cursor: pointer;
    white-space: nowrap;
    transition: border-color var(--t-1), color var(--t-1);
  }
  .halt {
    background: var(--red);
    border: 1px solid var(--red);
    color: var(--bg);
    border-radius: 8px;
    padding: 4px 8px;
    font-size: 12px;
    font-weight: 900;
    cursor: pointer;
    white-space: nowrap;
  }
  .halt kbd {
    color: var(--bg);
    border-color: var(--bg);
  }
  .ghost:hover {
    color: var(--text-strong);
    border-color: var(--blue);
  }
  kbd {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 3px;
    margin-left: 2px;
  }
  .lines {
    flex: 1;
    overflow-y: auto;
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .user {
    align-self: flex-end;
    max-width: 85%;
    background: var(--user);
    color: var(--on-user);
    border-radius: 16px 16px 5px 16px;
    padding: 8px 13px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: 14px;
  }
  .reply {
    align-self: flex-start;
    max-width: 100%;
    font-size: 14.5px;
    font-weight: 450;
    line-height: 1.55;
    overflow-wrap: anywhere;
  }
  .from {
    display: block;
    font-size: 12px;
    color: var(--soft);
    font-weight: 800;
  }
  .system {
    align-self: center;
    color: var(--muted);
    font-size: 12px;
    text-align: center;
  }
  .empty {
    margin: auto;
    color: var(--muted);
  }
  .notice,
  .link-note {
    margin: 0 14px 6px;
    font-size: 12px;
    border-radius: 8px;
    padding: 5px 8px;
  }
  .notice {
    color: var(--yellow);
    background: var(--surface-2);
  }
  .link-note {
    color: var(--bg);
    background: var(--yellow);
    font-weight: 800;
  }
  .composer {
    display: flex;
    gap: 8px;
    padding: 8px 12px;
    border-top: 1px solid var(--line);
  }
  textarea {
    flex: 1;
    resize: none;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--control-line);
    border-radius: var(--r-2);
    padding: 9px 12px;
    transition: border-color var(--t-1);
    font: inherit;
    font-size: 14px;
  }
  textarea:focus {
    outline: none;
    border-color: var(--cyan);
  }
  .send {
    background: var(--blue);
    color: var(--on-accent);
    border: none;
    border-radius: var(--r-2);
    padding: 0 16px;
    font-weight: 800;
    cursor: pointer;
    transition: opacity var(--t-2), transform var(--t-2) var(--ease-spring);
  }
  .send:active:not(:disabled) {
    transform: scale(0.95);
  }
  .send:disabled {
    opacity: 0.5;
    cursor: default;
  }
  footer {
    padding: 0 12px 6px;
    font-size: 11px;
    color: var(--muted);
  }
  .md :global(p) {
    margin: 0 0 0.5em;
  }
  .md :global(p:last-child),
  .md :global(ul:last-child),
  .md :global(ol:last-child),
  .md :global(pre:last-child) {
    margin-bottom: 0;
  }
  .md :global(strong),
  .md :global(.h) {
    font-weight: 900;
    color: var(--text-strong);
  }
  .md :global(ul),
  .md :global(ol) {
    margin: 0 0 0.5em;
    padding-left: 1.2em;
  }
  .md :global(li > :is(ul, ol)) {
    margin: 0.2em 0 0;
  }
  .md :global(blockquote) {
    margin: 0 0 0.5em;
    padding-left: 0.8em;
    border-left: 3px solid var(--line);
    color: var(--soft);
  }
  .md :global(blockquote > :last-child) {
    margin-bottom: 0;
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--line);
  }
  .md :global(.md-file) {
    background: transparent;
    border: 0;
    color: var(--blue);
    padding: 0;
    font: inherit;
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
  .md :global(code) {
    font-family: var(--mono);
    font-size: 0.86em;
    background: var(--bg-dark);
    border-radius: 5px;
    padding: 1px 4px;
  }
  .md :global(pre) {
    box-sizing: border-box;
    max-width: 100%;
    background: var(--bg-dark);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 8px 10px;
    overflow-x: auto;
    margin: 0 0 0.5em;
  }
  .md :global(pre code) {
    background: none;
    padding: 0;
  }
  .streaming .md :global(> :last-child:not(ul, ol, pre)::after),
  .streaming .md :global(> :is(ul, ol):last-child > li:last-child::after) {
    content: '' / '';
    display: inline-block;
    width: 0.45em;
    height: 1em;
    margin-left: 3px;
    border-radius: 3px;
    background: var(--cyan);
    vertical-align: -0.15em;
  }
</style>
