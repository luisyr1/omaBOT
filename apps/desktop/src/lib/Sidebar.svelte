<script lang="ts">
  import { untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { nearestColor } from './mascotPalette';
  import ChannelCluster from './ChannelCluster.svelte';
  import { api } from './api';
  import { awakeTooltip, showCoffee } from './awake';
  import { footerLabel, footerStatus, type FooterTarget } from './footer-status';
  import { lookFor, nameOf } from './look';
  import { SETTINGS_SHORTCUT } from './palette';
  import { store } from './store.svelte';
  import { botLabel } from './templates.svelte';
  import { snoozeLabel } from './chat';
  import { channelLabel, channelPreviewText, loadChannelPreviews, railLabel, RAIL_ORDER, turnRing, type ChannelPreview, type RailEntry } from './sidebar';
  import type { Bot } from './types';

  let { onNavigate = () => {}, onOpenPalette = () => {} }: {
    onNavigate?: () => void;
    onOpenPalette?: () => void;
  } = $props();
  const coord = $derived(store.front);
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
  <div class="bot-row">
    <button
      class="item bot"
      class:current
      aria-current={current ? 'page' : undefined}
      onclick={() => {
        if (!b) return;
        void store.openBot(b);
        onNavigate();
      }}
      title="Hablar con {nameOf(b)}{shortcutOf(b)} · {status}"
    >
      <span class="ring" data-state={ring.state} class:measured={ring.state === 'active' && !!ring.progress} style:--bot-ring={nearestColor(look.color).hex} aria-hidden="true">
        <Mascot {...look} state={store.connected ? st : 'sleeping'} size={40} pad={0} still />
        {#if ring.state === 'active' && ring.progress}
          <svg viewBox="0 0 48 48"><circle cx="24" cy="24" r="22.5" pathLength={ring.progress.total} stroke-dasharray="{ring.progress.done} {ring.progress.total}" /></svg>
        {/if}
      </span>
      <span class="who">
        <span class="name">{nameOf(b)}</span>
        <span class="meta">
          {#if b?.is_front}#general · {/if}
          {#if b}<span class="role">{botLabel(b)}</span>{' · '}{/if}{status}{ring.state === 'active' && ring.progress ? ` · ${ring.progress.done}/${ring.progress.total} pasos` : ''}
        </span>
      </span>
      {#if unread && unreadCh !== currentChat?.id}
        <span class="unread" title="{unread} sin leer" aria-label="{unread} sin leer">{unread}</span>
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
  {#each RAIL_ORDER as entry (entry)}
    {@const item = rail[entry]}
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
        <span class="rail-count" aria-hidden="true">{item.badge > 99 ? '99+' : item.badge}</span>
      {:else if entry === 'settings' && settingsWarn}
        <span class="warn-dot" aria-hidden="true"></span>
      {/if}
    </button>
  {/each}
  <button class="rail-item" aria-current={store.view.kind === 'work-inbox' ? 'page' : undefined}
    aria-label="Bandeja de trabajo (buzón de ejemplo)" title="Bandeja de trabajo (buzón de ejemplo)"
    onclick={() => { store.view = { kind: 'work-inbox' }; onNavigate(); }}>
    <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 5h16v14H4z M4 10h4l2 3h4l2-3h4" /></svg>
  </button>
</nav>
<nav class="column" aria-label="Equipo y canales">
  <div class="brand">
    <Mascot {...lookFor(coord)} state="idle" size={40} pad={8} still />
    <span>omaBOT</span>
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
      <button disabled={!store.connected} onclick={() => store.resumeScheduler()} title="Las rutinas y las rondas vuelven a salir a su hora; lo que tocaba durante la pausa no se recupera">reanudar</button>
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
          Para añadir compañeros, abre «Preparar el equipo» en Ajustes.
        {:else}
          Revisa tu equipo en Ajustes → Bots y permisos.
        {/if}
      </p>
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
            <span class="meta">{preview || c.description || 'Sin vista previa'}</span>
          </span>
          {#if unread}
            <span class="channel-unread" aria-hidden="true">{unread}</span>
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
        <span aria-hidden="true">{awayOpen ? '▾' : '▸'}</span>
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
              <span class="hash">{x.s.kind === 'archived' ? '▣' : 'z'}</span>
              <span class="cname">{x.bot ? nameOf(x.bot) : `#${x.ch?.name}`}</span>
            </button>
            <button
              class="edit"
              aria-label="Devolver a la lista"
              title="Devolver a la lista"
              disabled={!store.connected}
              onclick={() => store.wake(x.s.channel_id)}>↩</button
            >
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
  .find {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: -4px 0 -6px;
    padding: 8px 10px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 14px;
    cursor: pointer;
    text-align: left;
  }
  .find:hover {
    color: var(--text);
    border-color: var(--blue);
  }
  .find span {
    flex: 1;
  }
  .find kbd {
    font-family: var(--mono);
    font-size: 11px;
    padding: 1px 6px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg-dark);
  }
  .navigation {
    display: grid;
    grid-template-columns: 64px minmax(0, 1fr);
    min-height: 0;
  }
  .rail {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 14px 0;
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
  }
  .rail-item.settings { margin-top: auto; }
  .rail-item:hover {
    background: var(--surface-2);
    color: var(--text-strong);
  }
  .rail-item[aria-current='page'] {
    background: var(--surface);
    box-shadow: inset 3px 0 var(--blue);
    color: var(--text-strong);
  }
  .navigation :global(button:focus-visible) {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }
  .rail-item:disabled { cursor: default; }
  .rail-count {
    position: absolute;
    top: 0;
    right: 0;
    padding: 0 4px;
    border-radius: 999px;
    color: var(--on-accent);
    background: var(--blue);
    font-size: 10px;
    font-weight: 900;
  }
  .column {
    background: var(--bg-dark);
    padding: 22px 14px 14px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    overflow-y: auto;
    min-height: 0;
  }
  .paused {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    background: var(--yellow);
    color: var(--bg);
    border-radius: 10px;
    padding: 6px 10px;
    font-size: 13px;
    font-weight: 900;
  }
  .paused span::after {
    content: ' ·';
  }
  .paused button {
    background: var(--bg);
    color: var(--yellow);
    border: none;
    border-radius: 8px;
    padding: 3px 10px;
    font-weight: 900;
    cursor: pointer;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: -10px 0 -8px -2px;
  }
  .brand span {
    font-size: 24px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .brand .coffee {
    display: inline-flex;
    align-items: center;
    margin-left: 2px;
    color: var(--yellow);
    cursor: help;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .away-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    background: none;
    border: 0;
    color: var(--muted);
    padding: 0;
    cursor: pointer;
  }
  h3 {
    margin: 0 0 2px;
    font-size: 12px;
    font-weight: 800;
    color: var(--muted);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    padding: 0 10px;
  }
  .item {
    --cluster-halo: var(--bg-dark);
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 40px;
    padding: 0 10px;
    border-radius: 12px;
    border: 0;
    background: transparent;
    color: var(--text);
    font-weight: 700;
    text-align: left;
    cursor: pointer;
    width: 100%;
  }
  .item:hover {
    --cluster-halo: var(--surface-2);
    background: var(--surface-2);
  }
  .item.current {
    --cluster-halo: var(--surface);
    box-shadow: inset 4px 0 var(--blue);
    background: var(--surface);
    color: var(--text-strong);
  }
  .bot-row {
    position: relative;
  }
  .item.bot, .item.channel {
    min-height: 54px;
  }
  .ring {
    display: grid;
    place-items: center;
    position: relative;
    flex: none;
    width: 48px;
    height: 48px;
    border: 2px solid var(--control-line);
    border-radius: 50%;
  }
  .ring[data-state='waiting'] { border: 2px dashed var(--bot-ring); }
  .ring[data-state='active'] { border-color: var(--bot-ring); }
  .ring[data-state='error'] { border: 3px double var(--bot-ring); }
  .ring.measured { border-color: var(--control-line); }
  .ring > svg {
    position: absolute;
    inset: -2px;
    width: 48px;
    height: 48px;
    fill: none;
    stroke: var(--bot-ring);
    stroke-width: 3px;
    transform: rotate(-90deg);
  }
  .channel-unread {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin-left: auto;
    color: var(--blue);
    font-size: 12px;
    font-weight: 900;
  }
  .channel-unread::before {
    content: '';
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--blue);
  }
  .edit {
    position: absolute;
    right: 6px;
    top: 50%;
    transform: translateY(-50%);
    width: 28px;
    height: 28px;
    border-radius: 8px;
    border: 0;
    background: transparent;
    color: var(--muted);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    opacity: 0;
  }
  .bot-row:hover .edit,
  .edit:focus-visible {
    opacity: 1;
  }
  .edit:hover {
    background: var(--line);
    color: var(--text-strong);
  }
  .item.channel.away {
    padding-right: 34px;
  }
  .cname {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    margin-left: auto;
    font-size: 11px;
    font-weight: 800;
    color: var(--muted);
    background: var(--line);
    border-radius: 999px;
    padding: 1px 7px;
  }
  .count.pending {
    color: var(--on-accent);
    background: var(--yellow);
  }
  .count.proposals {
    position: absolute;
    right: 6px;
    top: 50%;
    transform: translateY(-50%);
    border: 0;
    cursor: pointer;
  }
  .bot-row:has(.proposals) .item.bot {
    padding-right: 34px;
  }
  .unread {
    margin-left: auto;
    min-width: 20px;
    font-size: 11px;
    font-weight: 900;
    text-align: center;
    color: var(--on-accent);
    background: var(--blue);
    border-radius: 999px;
    padding: 1px 6px;
  }
  .hash {
    font-family: var(--mono);
    color: var(--muted);
    margin-right: -4px;
  }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .name {
    font-weight: 800;
    font-size: 16px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .item:is(:focus-visible, .current) .name,
  .bot:is(:focus-visible, .current) .meta {
    white-space: normal;
    overflow-wrap: anywhere;
  }
  .role {
    color: var(--soft);
  }
  .empty {
    margin: 0;
    padding: 0 10px;
    color: var(--muted);
    font-size: 14px;
  }
  .foot {
    margin-top: auto;
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .conn {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border: 0;
    border-radius: 12px;
    background: transparent;
    font-size: 12px;
    color: var(--muted);
    font-family: var(--mono);
    text-align: left;
  }
  button.conn {
    cursor: pointer;
  }
  button.conn:hover {
    background: var(--surface-2);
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
  }
  .ok .dot {
    background: var(--green);
  }
  .busy .dot {
    background: var(--blue);
  }
  .bad .dot {
    background: var(--red);
  }
  .warn-dot {
    position: absolute;
    top: 6px;
    right: 6px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--yellow);
  }
</style>
