<script lang="ts">
  // Paleta de órdenes (Ctrl+K, #130): ir a un bot, canal o rutina, abrir un ajuste, hacer algo
  // y, debajo, buscar en las conversaciones, la memoria y las tareas (FTS5 en omabotd, #129).
  import { onDestroy, onMount, tick } from 'svelte';
  import { api } from './api';
  import { isWeb } from './transport';
  import Mascot from './Mascot.svelte';
  import ChannelCluster from './ChannelCluster.svelte';
  import { channelLabel } from './sidebar';
  import { lookFor, nameOf } from './look';
  import { STATE_SHORT } from './mascot';
  import { SECTION_LABELS, SETTINGS_SHORTCUT, rank, wantsFullText, type PaletteItem } from './palette';
  import { SETTINGS_PAGES } from './settings';
  import { store } from './store.svelte';
  import { botLabel } from './templates.svelte';
  import type { RoutineSummary, SearchHit } from './types';

  let query = $state('');
  let selected = $state.raw<string | SearchHit>();
  let input: HTMLInputElement | undefined = $state();
  let retryButton: HTMLButtonElement | undefined = $state();
  let list: HTMLDivElement | undefined = $state();
  let routines = $state<RoutineSummary[]>([]);
  let hits = $state<SearchHit[]>([]);
  let searching = $state(false);
  let searchError = $state<string | null>(null);
  let tookMs = $state<number | null>(null);
  let trigger: HTMLElement | null = null;

  onMount(() => {
    if (document.activeElement instanceof HTMLElement) trigger = document.activeElement;
    input?.focus();
    // Un omabotd anterior no conoce las rutinas: ninguna.
    api
      .listRoutines()
      .then((r) => (routines = r))
      .catch(() => (routines = []));
  });

  onDestroy(() => {
    void tick().then(() => {
      if (trigger?.isConnected && document.activeElement === document.body) trigger.focus();
    });
  });

  function close() {
    store.paletteOpen = false;
  }

  function go(fn: () => void) {
    close();
    fn();
  }

  const items = $derived.by((): PaletteItem[] => {
    const out: PaletteItem[] = [];
    const active = store.activeBot;
    store.botOrder.forEach((b, i) => {
      const unreadCh = b.is_front ? store.channels.find((c) => c.name === 'general')?.id : b.channel_id;
      const unread = unreadCh ? (store.unread[unreadCh] ?? 0) : 0;
      out.push({
        id: `bot:${b.id}`,
        section: 'bots',
        label: nameOf(b),
        hint: `${botLabel(b)} · ${STATE_SHORT[store.stateOf(b.id)]}${unread ? ` · ${unread} sin leer` : ''}`,
        keywords: b.template ?? '',
        shortcut: i < 9 ? `Ctrl+${i + 1}` : undefined,
        boost: unread ? 20 : 0,
        run: () => void store.openBot(b),
      });
    });
    for (const c of store.publicChannels) {
      out.push({
        id: `ch:${c.id}`,
        section: 'channels',
        label: `#${c.name}`,
        hint: c.description ?? undefined,
        boost: store.unread[c.id] ? 20 : 0,
        run: () => void store.open(c.name),
      });
    }
    const action = (id: string, label: string, run: () => void, extra: Partial<PaletteItem> = {}) =>
      out.push({ id: `act:${id}`, section: 'actions', label, run, ...extra });
    action('inbox', 'Te necesita', () => (store.view = { kind: 'inbox' }), {
      hint: !store.attention.length
        ? 'Nada pendiente'
        : `${store.attention.length} ${store.attention.length === 1 ? 'pendiente' : 'pendientes'}`,
      keywords: 'bandeja aprobar aprobaciones preguntas pendientes responder',
      shortcut: 'Alt+N',
    });
    action('tasks', 'Tareas', () => store.openTasks(), { keywords: 'tablero issues pr' });
    action('new-bot', 'Nuevo agente', () => (store.view = { kind: 'agent', botId: null }), {
      keywords: 'crear bot añadir',
    });
    action('new-channel', 'Nuevo canal', () => (store.view = { kind: 'channel', channelId: null }), {
      keywords: 'crear canal grupo',
    });
    if (active && ['thinking', 'working'].includes(store.stateOf(active.id))) {
      action('cancel', `Parar a ${nameOf(active)}`, () => void store.cancel(active.id), {
        keywords: 'cancelar turno detener stop',
        hint: 'Corta su turno y, en cascada, lo que encargó; lo tuyo en cola se queda',
      });
    }
    // Parar todo (#358): todos los turnos en marcha y las rutinas y rondas hasta reanudar.
    action('stop-all', 'Parar todo', () => void store.cancel(null), {
      keywords: 'cancelar detener stop all todos turnos rutinas pausa',
      hint: 'Para todos los turnos en marcha y deja las rutinas y rondas en pausa; lo tuyo en cola se queda',
    });
    if (store.schedulerPausedSince !== null) {
      action('resume-scheduler', 'Reanudar las rutinas', () => void store.resumeScheduler(), {
        keywords: 'reanudar rutinas rondas pausa resume',
        hint: 'Lo que tocaba durante la pausa no se recupera',
      });
    }
    if (active && !active.is_front && !isWeb()) {
      action(
        'terminal',
        `Abrir la terminal de ${nameOf(active)}`,
        () =>
          void api
            .openTerminal(active.id, store.channel?.id)
            .catch((e) => (store.notice = `No se pudo abrir la terminal: ${e}`)),
        { keywords: 'sesión motor claude codex grok' },
      );
    }
    action('help', 'Atajos de teclado', () => (store.helpOpen = true), { shortcut: 'Ctrl+/', keywords: 'ayuda teclas' });

    const setting = (id: string, label: string, run: () => void, keywords = '', hint?: string) =>
      out.push({ id: `set:${id}`, section: 'settings', label, run, keywords, hint });
    out.push({
      id: 'set:index', section: 'settings', label: 'Abrir Ajustes', keywords: 'configuración preferencias engranaje',
      shortcut: SETTINGS_SHORTCUT, run: () => (store.view = { kind: 'settings' }),
    });
    for (const page of SETTINGS_PAGES) {
      setting(page.kind, page.label, () => (store.view = { kind: page.kind }), page.keywords,
        page.kind === 'team' ? page.section : undefined);
    }
    for (const b of store.botOrder) {
      setting(`bot:${b.id}`, `Ajustes de ${nameOf(b)}`, () => (store.view = { kind: 'agent', botId: b.id }), 'editar configurar alma instrucciones permisos');
      setting(
        `mem:${b.id}`,
        `Memoria de ${nameOf(b)}`,
        () => (store.view = { kind: 'agent', botId: b.id, tab: 'memory' }),
        'MEMORY.md recuerda recuerdos',
      );
    }
    for (const c of store.publicChannels) {
      setting(`ch:${c.id}`, `Ajustes de #${c.name}`, () => (store.view = { kind: 'channel', channelId: c.id }), 'miembros instrucciones canal');
    }
    for (const r of routines) {
      const bot = store.botById(r.bot_id);
      out.push({
        id: `rt:${r.id}`,
        section: 'routines',
        label: r.name,
        hint: `${nameOf(bot)}${r.enabled ? '' : ' · desactivada'} · ${r.instruction}`,
        run: () => { store.view = { kind: 'routines', routineId: r.id }; },
      });
    }
    return out;
  });

  /** Sin consulta, pocas por sección; con consulta, algunas más. */
  const ranked = $derived(store.paletteRoutines
    ? rank(items.filter((item) => item.section === 'routines'), query, Math.max(items.length, 1))
    : rank(items, query, query.trim() ? 6 : 4));
  // Las rutinas pueden llegar después de la búsqueda y desplazar la fila elegida.
  const options = $derived([...ranked.map(item => item.id), ...hits]);
  const total = $derived(options.length);
  const cursor = $derived(selected === undefined ? 0 : Math.max(0, options.indexOf(selected)));

  $effect(() => {
    void query;
    selected = undefined;
  });

  $effect(() => {
    selected = options[cursor];
    list?.querySelector(`[data-index="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  });

  // Búsqueda de texto completo, con un respiro mientras se escribe.
  let seq = 0;
  let retries = $state(0);

  function retrySearch() {
    input?.focus();
    retries++;
  }

  $effect.pre(() => {
    if (!store.connected && store.paletteOpen && retryButton && document.activeElement === retryButton) {
      input?.focus();
    }
  });

  $effect(() => {
    void retries;
    const q = query;
    const mine = ++seq;
    // Intro y clic ya consultan la lista durante la espera al teclear.
    hits = [];
    searchError = null;
    tookMs = null;
    if (store.paletteRoutines || !wantsFullText(q) || !store.connected) {
      searching = false;
      return;
    }
    searching = true;
    const timer = setTimeout(async () => {
      try {
        const r = await api.search(q, 'all', 12);
        if (mine !== seq) return;
        hits = r.hits;
        tookMs = r.took_ms;
      } catch (e) {
        if (mine !== seq) return;
        searchError = `${e}`;
      } finally {
        if (mine === seq) searching = false;
      }
    }, 160);
    return () => clearTimeout(timer);
  });

  function openHit(h: SearchHit) {
    go(() => {
      if (h.kind === 'message' && h.channel_id && h.message_id) void store.jumpToMessage(h.channel_id, h.message_id);
      else if (h.kind === 'memory' && h.bot_id) store.view = { kind: 'agent', botId: h.bot_id, tab: 'memory' };
      else if (h.kind === 'task' && h.task_id) store.openTasks({ taskId: h.task_id });
      else if (h.kind === 'routine' && h.bot_id) {
        const bot = store.botById(h.bot_id);
        if (bot) void store.openBot(bot);
      } else if (h.kind === 'skill' && h.skill_name) store.view = { kind: 'skill', name: h.skill_name };
    });
  }

  function choose(i: number) {
    if (i < ranked.length) go(ranked[i].run);
    else if (hits[i - ranked.length]) openHit(hits[i - ranked.length]);
  }

  function move(delta: number) {
    if (!total) return;
    selected = options[(cursor + delta + total) % total];
  }

  function onKey(e: KeyboardEvent) {
    const ctrl = e.ctrlKey || e.metaKey;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === 'ArrowDown' || (ctrl && e.key.toLowerCase() === 'n')) {
      e.preventDefault();
      move(1);
    } else if (e.key === 'ArrowUp' || (ctrl && e.key.toLowerCase() === 'p')) {
      e.preventDefault();
      move(-1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      choose(cursor);
    }
  }

  function where(h: SearchHit): string {
    const bot = store.botById(h.bot_id);
    switch (h.kind) {
      case 'message': {
        const ch = store.channels.find((c) => c.id === h.channel_id);
        const place = ch ? (ch.bot_id ? `directo con ${nameOf(store.botById(ch.bot_id))}` : `#${ch.name}`) : 'canal archivado';
        const who = h.author?.kind === 'bot' ? nameOf(store.botById(h.author.bot_id)) : h.author?.kind === 'system' ? 'aviso' : 'tú';
        return `${place} · ${who}`;
      }
      case 'memory':
        return `Memoria de ${nameOf(bot)}`;
      case 'task':
        return `Tarea · ${h.title ?? ''}`;
      case 'routine':
        return `Rutina de ${nameOf(bot)} · ${h.title ?? ''}`;
      case 'skill':
        return `Skill · ${h.skill_name ?? h.title ?? ''}`;
    }
  }

  function when(ms: number): string {
    const d = new Date(ms);
    const today = new Date();
    if (d.toDateString() === today.toDateString())
      return d.toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' });
    return d.toLocaleDateString('es-ES', {
      day: 'numeric',
      month: 'short',
      year: d.getFullYear() === today.getFullYear() ? undefined : 'numeric',
    });
  }

  const KIND_ICON: Record<SearchHit['kind'], string> = {
    message: 'M4 5h16v11H8l-4 4z',
    memory: 'M12 3a6 6 0 0 1 6 6c0 2.5-1.5 4-3 5v3H9v-3c-1.5-1-3-2.5-3-5a6 6 0 0 1 6-6zM9 21h6',
    task: 'M4 5h16v14H4zM8 10l2.5 2.5L16 8',
    routine: 'M12 7v5l3 2M21 12a9 9 0 1 1-9-9',
    skill: 'M6 3h9l3 3v15H6zM9 10h6M9 14h6M9 18h3',
  };
</script>

<div class="overlay">
  <button class="backdrop" tabindex="-1" aria-label="Cerrar la paleta" onclick={close}></button>
  <div class="panel" role="dialog" aria-modal="true" aria-label={store.paletteRoutines ? 'Rutinas' : 'Paleta de órdenes'}>
    <div class="search">
      <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" style="stroke-width: 2.2; stroke-linecap: round"><circle cx="11" cy="11" r="7"></circle><path d="M20 20l-3.5-3.5"></path></svg>
      <input
        bind:this={input}
        bind:value={query}
        onkeydown={onKey}
        placeholder={store.paletteRoutines ? 'Buscar rutinas…' : 'Ve a un bot, canal o ajuste… o busca en lo que se ha hablado'}
        aria-label="Buscar"
        aria-controls="palette-list"
        aria-activedescendant={total ? `pal-${cursor}` : undefined}
        role="combobox"
        aria-expanded="true"
        spellcheck="false"
        autocomplete="off"
      />
      <kbd>Esc</kbd>
    </div>

    <div class="list" id="palette-list" role="listbox" bind:this={list} aria-label="Resultados">
      {#each ranked as it, i (it.id)}
        {@const ch = it.section === 'channels' ? store.channels.find((c) => `ch:${c.id}` === it.id) : undefined}
        {@const members = ch ? store.membersOf(ch) : []}
        {#if i === 0 || ranked[i - 1].section !== it.section}
          <div class="head" role="presentation">{SECTION_LABELS[it.section]}</div>
        {/if}
        <button
          type="button"
          class="row"
          id="pal-{i}"
          data-index={i}
          role="option"
          aria-label={ch ? channelLabel(ch.name, members.length, store.unread[ch.id] ?? 0) : undefined}
          aria-selected={cursor === i}
          class:active={cursor === i}
          onmousemove={() => (selected = it.id)}
          onclick={() => choose(i)}
        >
          {#if it.section === 'bots'}
            {@const b = store.bots.find((x) => `bot:${x.id}` === it.id)}
            <span class="ico"><Mascot {...lookFor(b)} state="idle" still size={22} pad={0} /></span>
          {:else if ch}
            <ChannelCluster bots={members} />
          {:else}
            <span class="ico glyph" aria-hidden="true">{it.section === 'routines' ? '↻' : it.section === 'settings' ? '⚙' : '›'}</span>
          {/if}
          <span class="label">{it.label}</span>
          {#if it.hint}<span class="hint">{it.hint}</span>{/if}
          {#if it.shortcut}<kbd>{it.shortcut}</kbd>{/if}
        </button>
      {/each}

      {#if store.paletteRoutines && !ranked.length}
        <p class="head" role="status">No hay rutinas que mostrar.</p>
      {/if}
      {#if !store.paletteRoutines && wantsFullText(query)}
        <div class="head" role="presentation">
          En las conversaciones, la memoria y las tareas
          {#if tookMs !== null && hits.length}<span class="muted">· {tookMs} ms</span>{/if}
        </div>
        {#each hits as h, j (`${h.kind}:${h.message_id ?? h.task_id ?? h.routine_id ?? h.memory_entry_id ?? h.skill_name}:${j}`)}
          {@const i = ranked.length + j}
          <button
            type="button"
            class="row hit"
            id="pal-{i}"
            data-index={i}
            role="option"
            aria-selected={cursor === i}
            class:active={cursor === i}
            onmousemove={() => (selected = h)}
            onclick={() => choose(i)}
          >
            <span class="ico glyph" aria-hidden="true">
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" style="stroke-width: 2; stroke-linecap: round; stroke-linejoin: round"><path d={KIND_ICON[h.kind]}></path></svg>
            </span>
            <span class="hit-body">
              <span class="where">{where(h)} <span class="muted">· {when(h.created_at_ms)}</span></span>
              <span class="snippet">
                {#each h.snippet as p, k (k)}{#if p.hit}<mark>{p.text}</mark>{:else}{p.text}{/if}{/each}
              </span>
            </span>
          </button>
        {:else}
          <p class="empty" role="status">
            {#if !store.connected}
              Sin conexión. Buscaremos cuando vuelva la conexión.
            {:else if searching}
              Estamos buscando…
            {:else if searchError !== null}
              No se pudo buscar: {searchError}
            {:else if tookMs !== null}
              Nada en las conversaciones.
            {/if}
          </p>
        {/each}
      {:else if !ranked.length}
        <p class="empty">Nada con ese nombre.</p>
      {/if}
    </div>

    <footer>
      <span><kbd>↑</kbd><kbd>↓</kbd> moverse</span>
      <span><kbd>Enter</kbd> abrir</span>
      {#if searchError !== null}
        <button bind:this={retryButton} type="button" onclick={retrySearch} onkeydown={(e) => {
          if (e.key === 'Escape') onKey(e);
        }}>Reintentar</button>
      {:else}
        <span>"frase exacta" · -excluir</span>
      {/if}
    </footer>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 11vh;
  }
  .backdrop {
    position: absolute;
    inset: 0;
    border: 0;
    padding: 0;
    background: var(--overlay);
    cursor: default;
  }
  .panel {
    --cluster-halo: var(--surface-2);
    position: relative;
    width: min(680px, 92vw);
    max-height: 72vh;
    display: flex;
    flex-direction: column;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 16px;
    box-shadow: 0 24px 60px var(--shadow-deep);
    overflow: hidden;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 14px 16px;
    border-bottom: 1px solid var(--line);
    color: var(--muted);
  }
  .search input {
    flex: 1;
    background: transparent;
    border: 0;
    outline: none;
    font-size: 17px;
    color: var(--text-strong);
  }
  .list {
    overflow-y: auto;
    padding: 6px 8px 10px;
  }
  .head {
    padding: 10px 10px 4px;
    font-size: 12px;
    font-weight: 800;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border: 0;
    border-radius: 10px;
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .row.active {
    --cluster-halo: var(--surface);
    background: var(--surface);
    box-shadow: inset 3px 0 0 var(--blue);
  }
  .ico {
    flex: none;
    width: 24px;
    display: grid;
    place-items: center;
  }
  .glyph {
    color: var(--blue);
    font-weight: 800;
  }
  .label {
    color: var(--text-strong);
    white-space: nowrap;
  }
  .hint {
    flex: 1;
    min-width: 0;
    color: var(--muted);
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .row:not(:has(.hint)) .label {
    flex: 1;
  }
  .row.hit {
    align-items: flex-start;
  }
  .hit-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .where {
    font-size: 12px;
    color: var(--soft);
  }
  .snippet {
    color: var(--text);
    font-size: 14px;
    line-height: 1.4;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    overflow-wrap: anywhere;
  }
  mark {
    background: var(--warning-tint);
    color: var(--yellow);
    border-radius: 3px;
    padding: 0 1px;
  }
  .muted {
    color: var(--muted);
    font-weight: 600;
    text-transform: none;
    letter-spacing: 0;
  }
  .empty {
    overflow-wrap: anywhere;
    margin: 6px 10px;
    color: var(--muted);
    font-size: 14px;
  }
  kbd {
    flex: none;
    font-family: var(--mono);
    font-size: 11px;
    padding: 2px 6px;
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 6px;
    color: var(--soft);
    background: var(--bg-dark);
  }
  footer {
    display: flex;
    gap: 16px;
    padding: 8px 16px;
    border-top: 1px solid var(--line);
    font-size: 12px;
    color: var(--muted);
  }
  footer kbd {
    margin-right: 3px;
  }
</style>
