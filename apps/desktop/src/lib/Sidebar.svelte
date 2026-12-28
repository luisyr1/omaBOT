<script lang="ts">
  import { untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { mascotThemeColor, nearestColor } from './mascotPalette';
  import ChannelCluster from './ChannelCluster.svelte';
  import { api } from './api';
  import { awakeTooltip, showCoffee } from './awake';
  import { footerLabel, footerStatus, type FooterTarget } from './footer-status';
  import { lookFor, nameOf } from './look';
  import { SETTINGS_SHORTCUT } from './palette';
  import { skinState } from './skin';
  import { store } from './store.svelte';
  import { botLabel } from './templates.svelte';
  import { snoozeLabel } from './chat';
  import { channelLabel, channelPreviewText, loadChannelPreviews, railLabel, RAIL_ORDER, turnRing, type ChannelPreview, type RailEntry } from './sidebar';
  import { glide, roll } from './motion';
  import type { Bot } from './types';

  let { naming = false, onNavigate = () => {}, onOpenPalette = () => {} }: {
    /** La bienvenida está pidiendo su nombre: hasta entonces, el principal no enseña el de serie. */
    naming?: boolean;
    onNavigate?: () => void;
    onOpenPalette?: () => void;
  } = $props();
  const coord = $derived(store.front);
  const listName = (bot: Bot | undefined) => naming && bot?.is_front ? 'Tu asistente' : nameOf(bot);
  /** Taza de café mientras omaBOT impide que el equipo se suspenda (#412). */
  const coffee = $derived(showCoffee(store.keepAwake));
  const coffeeWhy = $derived(
    store.keepAwake ? awakeTooltip(store.keepAwake, (id) => {
      const b = store.botById(id);
      return b ? nameOf(b) : undefined;
    }) : '',
  );
  const inChat = $derived(store.view.kind === 'chat');
  /** Tareas sin cerrar y resultados por revisar: el globo de «Tareas» suma ambos, como el pie. */
  const counts = $derived(store.taskCounts);
  const openTasks = $derived(counts.open + counts.results.length);
  /** Ajustes (o una de sus páginas, o el editor de un bot) ocupa la zona principal. */
  const settingsOpen = $derived(!['chat', 'inbox', 'work-inbox', 'tasks', 'minutes', 'skill', 'routines'].includes(store.view.kind));
  const settingsWarn = $derived(
    store.profileProposals.length > 0 ||
      store.attention.some((i) => i.kind === 'disk_low') ||
      Object.values(store.gateways).some((g) => g.state === 'error'),
  );
  const pagesOpen = $derived(inChat && !!store.channel && store.pagesChannel === store.channel.id);
  const icons: Record<RailEntry, string> = {
    chat: 'M4 5h16v11H8l-4 4z',
    inbox: 'M3 13l3-8h12l3 8v6H3z M3 13h5l1.5 3h5l1.5-3h5',
    tasks: 'M4 4h16v16H4z M8 8h8 M8 12h8 M8 16h5',
    routines: 'M3 12a9 9 0 1 1 2.6 6.4 M3 6v6h6 M12 7v5l3 2',
    pages: 'M6 3h8l4 4v14H6z M14 3v5h4 M9 12h6 M9 16h6',
    settings: 'M10 3h4l.7 2.8 1.8 1 2.8-.8 2 3.5-2 2.1v2.1l2 2.1-2 3.5-2.8-.8-1.8 1-.7 2.5h-4l-.7-2.5-1.8-1-2.8.8-2-3.5 2-2.1v-2.1l-2-2.1 2-3.5 2.8.8 1.8-1z M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
  };
  const rail = $derived({
    chat: { label: 'Conversaciones', current: inChat && !pagesOpen, run: () => { store.pagesChannel = null; store.view = { kind: 'chat' }; } },
    inbox: { label: railLabel('Te necesita', store.attention.length), badge: store.attention.length, current: store.view.kind === 'inbox', keys: 'Alt+N', run: () => go('inbox') },
    tasks: { label: railLabel('Tareas', openTasks) + (counts.results.length ? `, ${counts.results.length} con resultado por revisar` : ''), badge: openTasks, current: store.view.kind === 'tasks', run: () => go('tasks') },
    routines: { label: 'Rutinas', current: store.view.kind === 'routines', run: () => { store.view = { kind: 'routines' }; } },
    pages: { label: 'Páginas del canal', current: pagesOpen, disabled: !store.channel, run: () => { store.view = { kind: 'chat' }; store.pagesChannel = store.channel?.id ?? null; } },
    settings: { label: settingsWarn ? 'Ajustes (hay avisos)' : 'Ajustes', current: settingsOpen, keys: 'Control+,', run: () => { store.view = { kind: 'settings' }; } },
  } satisfies Record<RailEntry, { label: string; current?: boolean; badge?: number; disabled?: boolean; keys?: string; run: () => void }>);

  function openPalette() {
    onOpenPalette();
    store.paletteRoutines = false;
    store.paletteOpen = true;
  }

  // El principal abre #general. Solo la fila del canal marca esa conversación.
  const currentChat = $derived(inChat && !pagesOpen ? store.channel : undefined);

  /** « (Ctrl+N)» para los nueve primeros bots de la barra (#130). */
  function shortcutOf(b: Bot | undefined): string {
    const i = b ? store.botOrder.findIndex((x) => x.id === b.id) : -1;
    return i >= 0 && i < 9 ? ` (Ctrl+${i + 1})` : '';
  }

  /** Hasta diez pasos se cuentan de un vistazo, un tramo por paso; con más, un arco seguido. */
  const MAX_SEGMENTS = 10;

  /** Chats pospuestos o archivados (#381): fuera de la lista hasta que vuelven. El principal
   * se queda siempre a la vista. */
  const parked = (channelId: string | null | undefined) => !!store.snoozeOf(channelId);
  const team = $derived(store.team.filter((b) => !parked(b.channel_id)));
  const channels = $derived(store.publicChannels.filter((c) => c.name === 'general' || !parked(c.id)));
  /** Una lectura corta por canal al conectar, sin precargar historiales ni sondear. */
  let previews = $state<Record<string, ChannelPreview>>({});
  $effect(() => {
    if (!store.connected) {
      previews = {};
      return;
    }
    const ids = channels.map((c) => c.id);
    let active = true;
    void loadChannelPreviews(
      ids,
      () => active,
      (id) => untrack(() => !!(previews[id] || store.messages[id]?.length)),
      (id) => api.listMessages(id, 12),
      (id, value) => { previews[id] = value; },
    );
    return () => { active = false; };
  });

  function channelPreview(id: string): string {
    return channelPreviewText(store.messages[id] ?? [], previews[id], (botId) => store.botById(botId)?.name);
  }
  const away = $derived(
    store.snoozes
      .map((s) => {
        const bot = store.team.find((b) => b.channel_id === s.channel_id);
        const ch = store.channels.find((c) => c.id === s.channel_id);
        return { s, bot, ch };
      })
      .filter((x) => x.bot || (x.ch && x.ch.name !== 'general')),
  );
  let awayOpen = $state(false);

  /** Línea de estado del pie (#522). */
  const line = $derived(
    footerStatus({
      connection: store.connection,
      daemonVersion: store.connection.daemon_version ?? store.status?.daemon_version,
      defaultEngine: store.status?.default_engine,
      attention: store.attention.map((i) => i.kind),
      gateways: Object.values(store.gateways),
      gatewaysKnown: store.gatewaysLoaded,
      states: store.bots.map((b) => store.stateOf(b.id)),
      openTasks: counts.open,
      resultsToReview: counts.results.length,
    }),
  );

  /** `fromFooter`: si el pie anuncia un resultado por revisar, abre esa tarea con su «Resultado». */
  function go(target: FooterTarget, fromFooter = false) {
    if (target === 'inbox') store.view = { kind: 'inbox' };
    else if (target === 'tasks') store.openTasks(fromFooter && counts.results.length ? { taskId: counts.results[0] } : {});
    else if (target) store.view = { kind: target };
    if (target) onNavigate();
  }

</script>

{#snippet botItem(b: Bot | undefined)}
  {@const current = !!b && currentChat?.bot_id === b.id}
  {@const st = store.stateOf(b?.id)}
  {@const look = lookFor(b)}
  {@const ring = turnRing(store.connected, st, store.connected && b ? store.livePlanOf(b.id) : undefined)}
  {@const status = b ? store.nowFor(b.id) : 'Sin conexión'}
  {@const proposals = b ? store.botProposals.filter((p) => p.bot_id === b.id).length : 0}
  {@const unreadCh = b ? (b.is_front ? store.channels.find((c) => c.name === 'general')?.id : b.channel_id) : undefined}
  {@const unread = unreadCh ? (store.unread[unreadCh] ?? 0) : 0}
  <div class="bot-row" class:front={b?.is_front}>
    <button
      class="item bot"
      class:fresh={!!unread && unreadCh !== currentChat?.id}
      class:current
      aria-current={current ? 'page' : undefined}
      onclick={() => {
        if (!b) return;
        void store.openBot(b);
        onNavigate();
      }}
      title="Hablar con {listName(b)}{shortcutOf(b)} · {status}{b?.is_front ? ' · escribe en #general' : ''}"
    >
      <span class="ring" data-state={ring.state} class:measured={ring.state === 'active' && !!ring.progress} style:--bot-ring={mascotThemeColor(nearestColor(look.color), $skinState.mascotTheme?.tokens)} aria-hidden="true">
        <Mascot {...look} state={store.connected ? st : 'sleeping'} size={b?.is_front ? 46 : 38} pad={0} still />
        {#if ring.state === 'active' && ring.progress}
          {@const { done, total } = ring.progress}
          <svg viewBox="0 0 48 48">
            {#if total <= MAX_SEGMENTS}
              {#each { length: total }, i}
                <circle class="step" class:done={i < done} class:now={i === done} cx="24" cy="24" r="22.5" pathLength={total}
                  stroke-dasharray="{1 - total * 0.03} {total}" stroke-dashoffset={-(i + total * 0.015)} />
              {/each}
            {:else}
              <circle class="step" cx="24" cy="24" r="22.5" />
              <circle class="step done arc" cx="24" cy="24" r="22.5" pathLength={total} stroke-dasharray="{done} {total}" />
            {/if}
          </svg>
        {/if}
      </span>
      <span class="who">
        <span class="name">{listName(b)}</span>
        <span class="meta">
{#if ring.state === 'active' && ring.progress}<span class="steps">{ring.progress.done}/{ring.progress.total} pasos</span>{' · '}{/if}<span class="now">{status}</span>{#if b}{' · '}<span class="role">{botLabel(b)}</span>{/if}
        </span>
      </span>
      {#if unread && unreadCh !== currentChat?.id}
        <span class="unread" title="{unread} sin leer" aria-label="{unread} sin leer"><span use:roll={unread}>{unread}</span></span>
      {/if}
    </button>
    {#if b && proposals}
      <button
        class="count pending proposals"
        title="{proposals} {proposals === 1 ? 'cambio propuesto' : 'cambios propuestos'} para {nameOf(b)}: revísalos"
        aria-label="{proposals} cambios de configuración pendientes para {nameOf(b)}"
        onclick={(e) => {
          e.stopPropagation();
          store.view = { kind: 'agent', botId: b.id, tab: 'history' };
          onNavigate();
        }}>{proposals}</button
      >
    {/if}
  </div>
{/snippet}

<div class="navigation">
<nav class="rail" aria-label="Destinos principales">
  <span class="glide" aria-hidden="true" use:glide={'[aria-current]'}></span>
  {#each RAIL_ORDER as entry (entry)}
    {@const item = rail[entry]}
    {#if entry === 'settings'}
      <button class="rail-item" aria-current={store.view.kind === 'work-inbox' ? 'page' : undefined}
        aria-label="Bandeja de trabajo (buzón de ejemplo)" title="Bandeja de trabajo (buzón de ejemplo)"
        onclick={() => { store.view = { kind: 'work-inbox' }; onNavigate(); }}>
        <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 6h16v12H4z M4.5 6.5l7.5 6 7.5-6" /></svg>
      </button>
    {/if}
    <button
      class="rail-item"
      class:settings={entry === 'settings'}
      aria-current={'current' in item && item.current ? 'page' : undefined}
      aria-label={item.label}
      aria-keyshortcuts={'keys' in item ? item.keys : undefined}
      title={entry === 'settings' ? `${item.label} (${SETTINGS_SHORTCUT})` : item.label}
      disabled={'disabled' in item && item.disabled}
      onclick={() => { item.run(); onNavigate(); }}
    >
      <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d={icons[entry]} /></svg>
      {#if 'badge' in item && item.badge}
        <span class="rail-count" aria-hidden="true"><span use:roll={item.badge}>{item.badge > 99 ? '99+' : item.badge}</span></span>
      {:else if entry === 'settings' && settingsWarn}
        <span class="warn-dot" aria-hidden="true"></span>
      {/if}
    </button>
  {/each}
</nav>
<nav class="column" aria-label="Equipo y canales">
  <span class="glide" aria-hidden="true" use:glide={'.item[aria-current]'}></span>
  <div class="brand">
    <span class="wordmark">oma<b>BOT</b></span>
    {#if coffee}
      <span class="coffee" role="img" aria-label={coffeeWhy} title={coffeeWhy}>
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" style="stroke-width: 2; stroke-linecap: round; stroke-linejoin: round"><path d="M5 10h11v4a5 5 0 0 1-5 5H10a5 5 0 0 1-5-5z"></path><path d="M16 11h1.5a2.5 2.5 0 0 1 0 5H16"></path><path d="M8 3c-.6.8-.6 1.7 0 2.5M11 3c-.6.8-.6 1.7 0 2.5M14 3c-.6.8-.6 1.7 0 2.5"></path></svg>
      </span>
    {/if}
  </div>

  {#if store.schedulerPausedSince !== null}
    <!-- «Parar todo» (#358): nada programado sale hasta reanudar. -->
    <div class="paused" role="status">
      <span>Rutinas en pausa</span>
      <button disabled={!store.connected} onclick={() => store.resumeScheduler()} title="Las rutinas y las rondas vuelven a salir a su hora; lo que tocaba durante la pausa no se recupera">Reanudar</button>
    </div>
  {/if}

  <button class="find" onclick={() => openPalette()} title="Ir a cualquier sitio o buscar en lo hablado">
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" style="stroke-width: 2.2; stroke-linecap: round"><circle cx="11" cy="11" r="7"></circle><path d="M20 20l-3.5-3.5"></path></svg>
    <span>Buscar o ir a…</span>
    <kbd>Ctrl+K</kbd>
  </button>

  <section>
    <h3>Equipo</h3>
    {#if coord}{@render botItem(coord)}{/if}
    {#each team as b (b.id)}
      {@render botItem(b)}
    {/each}
    {#if !store.team.length}
      <p class="empty">
        {#if store.connection.state === 'disconnected'}
          Sin conexión. Espera a que se reconecte.
        {:else if !store.connected || store.teamLoad === 'loading'}
          Cargando el equipo…
        {:else if store.teamLoad === 'error'}
          No se pudo cargar el equipo.
        {:else if coord}
          Aún no hay más bots. Con compañeros, el trabajo se reparte.
        {:else}
          Revisa tu equipo en Ajustes → Bots y permisos.
        {/if}
      </p>
      {#if coord && store.connected && !['loading', 'error'].includes(store.teamLoad)}
        <button class="invite" onclick={() => { store.view = { kind: 'team' }; onNavigate(); }}>
          <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M12 5v14 M5 12h14" /></svg>Preparar el equipo</button>
      {/if}
    {/if}
  </section>

  <section>
    <h3>Canales</h3>
    {#each channels as c (c.id)}
      {@const members = store.membersOf(c)}
      {@const unread = store.unread[c.id] ?? 0}
      {@const preview = channelPreview(c.id)}
      <div class="bot-row">
        <button
          class="item channel"
          class:fresh={!!unread}
          class:current={currentChat?.id === c.id}
          aria-current={currentChat?.id === c.id ? 'page' : undefined}
          onclick={() => { void store.open(c.name); onNavigate(); }}
          title={preview || c.description || c.name}
        >
          <ChannelCluster bots={members} />
          <span class="who">
            <!-- El nombre accesible sale del contenido, para que incluya el texto que se ve. -->
            <span class="sr-only">{channelLabel(c.name, members.length, unread)}</span>
            <span class="name" aria-hidden="true">{c.name}</span>
            <span class="meta">{preview || c.description || (previews[c.id] ? 'Sin mensajes todavía' : 'Sin vista previa')}</span>
          </span>
          {#if unread}
            <span class="channel-unread" aria-hidden="true"><span use:roll={unread}>{unread}</span></span>
          {/if}
        </button>
      </div>
    {:else}
      <p class="empty">{store.connected ? 'Sin canales' : '—'}</p>
    {/each}
  </section>

  {#if away.length}
    <section>
      <button class="away-head" aria-expanded={awayOpen} onclick={() => (awayOpen = !awayOpen)}>
        <h3>Pospuestos y archivados · {away.length}</h3>
        <svg class="chevron" class:open={awayOpen} viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6-6 6" /></svg>
      </button>
      {#if awayOpen}
        {#each away as x (x.s.channel_id)}
          <div class="bot-row">
            <button
              class="item channel away"
              title={snoozeLabel(x.s, new Date())}
              onclick={() => {
                if (x.bot) void store.openBot(x.bot);
                else if (x.ch) void store.open(x.ch.name);
                else return;
                onNavigate();
              }}
            >
              <svg class="hash" viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d={x.s.kind === 'archived' ? 'M4 5h16v4H4z M6 9v10h12V9 M10 13h4' : 'M12 7v5l3 2 M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0'} /></svg>
              <span class="cname">{x.bot ? nameOf(x.bot) : `#${x.ch?.name}`}</span>
            </button>
            <button
              class="edit"
              aria-label="Devolver a la lista"
              title="Devolver a la lista"
              disabled={!store.connected}
              onclick={() => store.wake(x.s.channel_id)}><svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 7l-5 5 5 5 M4 12h10a6 6 0 0 1 6 6" /></svg></button>
          </div>
        {/each}
      {/if}
    </section>
  {/if}

  <footer class="foot">
    {#if line.target}
      <button class="conn {line.tone}" title={line.title} aria-label={footerLabel(line)} onclick={() => go(line.target, true)}>
        <span class="dot"></span><span class="line">{line.text}</span>
      </button>
    {:else}
      <span class="conn {line.tone}" role="status" title={line.title}>
        <span class="dot"></span><span class="line">{line.text}</span>
      </span>
    {/if}
  </footer>
</nav>
</div>

<style>
  .navigation {
    display: grid;
    grid-template-columns: 64px minmax(0, 1fr);
    min-height: 0;
  }
  .navigation :global(button:focus-visible) {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }

  /* ── Carril ── */
  .rail {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 14px 0;
    overflow-x: hidden;
    overflow-y: auto;
    background: var(--bg);
    border-inline-end: 1px solid var(--line);
  }
  .rail-item {
    position: relative;
    flex: none;
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border: 0;
    border-radius: 12px;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
    transition: color var(--t-1), background-color var(--t-1), opacity var(--t-1);
  }
  .rail-item > svg {
    transition: transform var(--t-2) var(--ease-spring);
  }
  .rail-item.settings { margin-top: auto; }
  .rail-item:hover:not(:disabled) {
    background: var(--neutral-wash);
    color: var(--text-strong);
  }
  .rail-item:hover:not(:disabled) > svg { transform: translateY(-1px); }
  .rail-item:active:not(:disabled) > svg { transform: scale(0.88); }
  .rail-item[aria-current='page'] {
    background: var(--surface);
    color: var(--text-strong);
  }
  .rail-item:disabled { cursor: default; opacity: 0.45; }
  .rail-count {
    position: absolute;
    top: 3px;
    right: 1px;
    min-width: 17px;
    padding: 1px 4px;
    border-radius: 999px;
    color: var(--on-accent);
    background: var(--blue);
    box-shadow: 0 0 0 2px var(--bg);
    font-size: 10px;
    font-weight: 900;
    line-height: 15px;
    text-align: center;
    font-variant-numeric: tabular-nums;
    overflow: hidden;
  }
  .rail-count > span,
  .unread > span,
  .channel-unread > span { display: inline-block; }
  .warn-dot {
    position: absolute;
    top: 8px;
    right: 8px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--yellow);
    box-shadow: 0 0 0 2px var(--bg);
  }

  /* ── La selección, en el carril y en la columna ── */
  .glide {
    border-radius: 12px;
    background: var(--surface);
    box-shadow: var(--lift-1), var(--edge);
  }
  .column > .glide { border-radius: 14px; }
  .glide::before {
    content: '';
    position: absolute;
    inset-block-start: calc(50% - 10px);
    inset-inline-start: 0;
    width: 3px;
    height: 20px;
    border-radius: 0 3px 3px 0;
    background: var(--blue);
  }
  :global(.gliding) .rail-item[aria-current='page'],
  :global(.gliding) .item.current { background: transparent; }

  /* ── Columna ── */
  .column {
    position: relative;
    background: var(--bg-dark);
    padding: 16px 12px 12px;
    display: flex;
    flex-direction: column;
    gap: 18px;
    overflow-x: hidden;
    overflow-y: auto;
    min-height: 0;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 30px;
    padding: 0 10px;
  }
  .wordmark {
    font-family: var(--heading);
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--soft);
  }
  .wordmark b {
    font-weight: 900;
    color: var(--text-strong);
  }
  .brand .coffee {
    display: inline-flex;
    align-items: center;
    margin-inline-start: auto;
    color: var(--yellow);
    cursor: help;
  }
  .paused {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    background: var(--warning-wash);
    color: var(--yellow);
    border-radius: 12px;
    padding: 6px 6px 6px 12px;
    font-size: 13px;
    font-weight: 800;
    animation: rise-in var(--t-3) var(--ease-out) backwards;
  }
  .paused button {
    min-height: 32px;
    background: var(--yellow);
    color: var(--on-accent);
    border: none;
    border-radius: 9px;
    padding: 3px 12px;
    font-weight: 900;
    cursor: pointer;
    transition: transform var(--t-2) var(--ease-spring), filter var(--t-1);
  }
  .paused button:hover:not(:disabled) { filter: brightness(1.08); }
  .paused button:active:not(:disabled) { transform: scale(0.96); }
  .find {
    display: flex;
    align-items: center;
    gap: 9px;
    margin-block-start: -4px;
    min-height: 38px;
    padding: 0 8px 0 11px;
    border: 1px solid var(--line);
    border-radius: var(--r-2);
    background: var(--bg);
    color: var(--muted);
    font-size: 14px;
    cursor: pointer;
    text-align: left;
    transition: color var(--t-1), border-color var(--t-1);
  }
  .find:hover {
    color: var(--text);
    border-color: var(--control-line);
  }
  .find svg {
    flex: none;
    transition: transform var(--t-2) var(--ease-spring);
  }
  .find:hover svg { transform: scale(1.12) rotate(-8deg); }
  .find span {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .find kbd {
    flex: none;
    font-family: var(--mono);
    font-size: 11px;
    padding: 2px 6px;
    border-radius: 6px;
    background: var(--neutral-wash);
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  h3 {
    margin: 0 0 4px;
    font-family: var(--sans);
    font-size: 12.5px;
    font-weight: 800;
    color: var(--muted);
    padding: 0 10px;
  }
  .away-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    min-height: 32px;
    padding: 0 10px 0 0;
    background: none;
    border: 0;
    border-radius: 10px;
    color: var(--muted);
    text-align: left;
    cursor: pointer;
  }
  .away-head h3 { margin: 0; }
  .away-head:hover, .away-head:hover h3 { color: var(--text-strong); }
  .chevron { transition: transform var(--t-2) var(--ease-out); }
  .chevron.open { transform: rotate(90deg); }

  /* ── Filas ── */
  .bot-row { position: relative; }
  .item {
    --cluster-halo: var(--bg-dark);
    display: flex;
    align-items: center;
    gap: 11px;
    min-height: 40px;
    padding: 0 10px;
    border-radius: 14px;
    border: 0;
    background: transparent;
    color: var(--text);
    font-weight: 700;
    text-align: left;
    cursor: pointer;
    width: 100%;
    transition: background-color var(--t-1), color var(--t-1);
  }
  .item.bot, .item.channel { min-height: 56px; }
  .item:hover:not(.current) { background: var(--neutral-wash); }
  .item.current {
    --cluster-halo: var(--surface);
    background: var(--surface);
    color: var(--text-strong);
  }
  .item :is(.ring, :global(.cluster)) { transition: transform var(--t-2) var(--ease-spring); }
  .item:hover :is(.ring, :global(.cluster)) { transform: scale(1.04); }
  .item:active :is(.ring, :global(.cluster)) { transform: scale(0.94); }

  /* El principal: más grande y en su tarjeta, con el resto del equipo debajo. */
  .front { margin-bottom: 6px; }
  .front .item {
    min-height: 74px;
    gap: 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-3);
    background: color-mix(in srgb, var(--surface) 55%, var(--bg-dark));
    box-shadow: var(--lift-1), var(--edge);
    transition: background-color var(--t-1), border-color var(--t-1);
  }
  .front .item:hover:not(.current) {
    border-color: var(--control-line);
    background: var(--surface);
  }
  .front .ring { --ring: 56px; }
  .front .name { font-size: 17.5px; font-weight: 900; color: var(--text-strong); }
  .front .meta { font-size: 13px; }

  .ring {
    --ring: 46px;
    display: grid;
    place-items: center;
    position: relative;
    flex: none;
    width: var(--ring);
    height: var(--ring);
    border: 2px solid color-mix(in srgb, var(--bot-ring) 30%, transparent);
    border-radius: 50%;
  }
  .ring[data-state='offline'] { border-color: var(--line); }
  .ring[data-state='active'] { border-color: var(--bot-ring); }
  .ring.measured { border-color: transparent; }
  .ring > svg {
    position: absolute;
    inset: -2px;
    width: var(--ring);
    height: var(--ring);
    fill: none;
    transform: rotate(-90deg);
  }
  .step {
    stroke: var(--control-line);
    stroke-width: 3px;
    opacity: 0.45;
    transition: stroke var(--t-3), opacity var(--t-3);
  }
  .step.now { stroke: var(--bot-ring); opacity: 0.55; }
  .step.done { stroke: var(--bot-ring); opacity: 1; }
  .step.arc { stroke-linecap: round; transition: stroke-dasharray var(--t-3) var(--ease-out); }
  /* Espera y fallo se leen de un vistazo por su signo, no solo por su color. */
  .ring:is([data-state='waiting'], [data-state='error'])::after {
    position: absolute;
    inset-block-end: -4px;
    inset-inline-end: -4px;
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    box-shadow: 0 0 0 2px var(--cluster-halo);
    color: var(--on-accent);
    font-size: 12px;
    font-weight: 900;
    line-height: 1;
    animation: pop-in var(--t-3) var(--ease-spring) backwards;
  }
  .ring[data-state='waiting']::after { content: '?'; background: var(--yellow); }
  .ring[data-state='error']::after { content: '!'; background: var(--red); }

  .who {
    display: flex;
    flex-direction: column;
    gap: 1px;
    flex: 1;
    min-width: 0;
  }
  .name {
    font-weight: 700;
    font-size: 15px;
    line-height: 1.3;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    font-size: 12.5px;
    font-weight: 600;
    line-height: 1.35;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .fresh .name { font-weight: 900; color: var(--text-strong); }
  .channel.fresh .meta { color: var(--text); }
  .item:is(:focus-visible, .current) .name,
  .bot:focus-visible .meta {
    white-space: normal;
    overflow-wrap: anywhere;
  }
  /* Lo que hace ahora manda; el papel acompaña. */
  .now { color: var(--soft); }
  .steps { color: var(--text-strong); font-weight: 800; font-variant-numeric: tabular-nums; }

  .unread,
  .channel-unread {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin-left: auto;
    color: var(--blue);
    font-size: 12.5px;
    font-weight: 900;
    font-variant-numeric: tabular-nums;
  }
  .unread::before,
  .channel-unread::before {
    content: '';
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--blue);
  }
  .edit {
    position: absolute;
    right: 6px;
    top: calc(50% - 16px);
    width: 32px;
    height: 32px;
    border-radius: 9px;
    border: 0;
    background: transparent;
    color: var(--muted);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    opacity: 0;
    transition: opacity var(--t-1), background-color var(--t-1), color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .bot-row:hover .edit,
  .edit:focus-visible { opacity: 1; }
  .edit:hover:not(:disabled) {
    background: var(--neutral-tint);
    color: var(--text-strong);
  }
  .edit:active:not(:disabled) { transform: scale(0.9); }
  .item.channel.away {
    min-height: 40px;
    padding-right: 40px;
    color: var(--soft);
  }
  .cname {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hash {
    flex: none;
    color: var(--muted);
  }
  .count.proposals {
    position: absolute;
    right: 8px;
    top: calc(50% - 12px);
    min-width: 24px;
    height: 24px;
    padding: 0 7px;
    border: 0;
    border-radius: 999px;
    color: var(--on-accent);
    background: var(--yellow);
    font-size: 11.5px;
    font-weight: 900;
    cursor: pointer;
    transition: transform var(--t-2) var(--ease-spring), filter var(--t-1);
  }
  .count.proposals:hover { transform: scale(1.1); filter: brightness(1.08); }
  .count.proposals:active { transform: scale(0.94); }
  .bot-row:has(.proposals) .item.bot { padding-right: 42px; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .empty {
    margin: 0;
    padding: 4px 10px;
    color: var(--muted);
    font-size: 13.5px;
    line-height: 1.45;
  }
  .invite {
    align-self: start;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-height: 34px;
    margin: 4px 10px 0;
    padding: 0 14px 0 10px;
    border: 1px solid var(--line);
    border-radius: 11px;
    background: var(--surface);
    color: var(--text-strong);
    font-size: 13.5px;
    font-weight: 800;
    cursor: pointer;
    transition: transform var(--t-2) var(--ease-spring), border-color var(--t-1);
  }
  .invite:hover { border-color: var(--control-line); }
  .invite:active { transform: scale(0.96); }

  /* ── Pie ── */
  .foot {
    position: sticky;
    inset-block-end: -12px;
    margin: auto -12px -12px;
    padding: 6px 12px 10px;
    display: flex;
    align-items: center;
    background: linear-gradient(transparent, var(--bg-dark) 12px);
  }
  .conn {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 36px;
    padding: 6px 10px;
    border: 0;
    border-radius: 12px;
    background: transparent;
    font-size: 12.5px;
    line-height: 1.35;
    color: var(--muted);
    text-align: left;
    transition: background-color var(--t-1), color var(--t-1);
  }
  button.conn { cursor: pointer; }
  button.conn:hover {
    background: var(--neutral-wash);
    color: var(--text);
  }
  /* En la barra estrecha la frase se parte en líneas en vez de cortar lo que queda por hacer. */
  .line {
    min-width: 0;
    overflow-wrap: anywhere;
    text-align: start;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--yellow);
    flex: none;
    transition: background-color var(--t-3);
  }
  .ok .dot { background: var(--green); }
  .busy .dot { background: var(--blue); }
  .bad .dot { background: var(--red); }
</style>
