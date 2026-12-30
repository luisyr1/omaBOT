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
  import { SECTION_LABELS, SETTINGS_SHORTCUT, matchesLiterally, rank, wantsFullText, type PaletteItem } from './palette';
  import { SETTINGS_PAGES, pageTarget } from './settings';
  import { glide } from './motion';
  import { language, t } from './i18n';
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
      keywords: 'avisos notificaciones bandeja aprobar aprobaciones preguntas pendientes responder',
      shortcut: 'Alt+N',
    });
    action('tasks', 'Tareas', () => store.openTasks(), { keywords: 'tablero issues pr' });
    action('routines', 'Rutinas', () => (store.view = { kind: 'routines' }), { keywords: 'programadas rondas horario' });
    action('new-bot', 'Nuevo agente', () => (store.view = { kind: 'agent', botId: null }), {
      keywords: 'nuevo bot crear bot añadir bot',
    });
    action('new-channel', 'Nuevo canal', () => (store.view = { kind: 'channel', channelId: null }), {
      keywords: 'crear canal grupo',
    });
    if (active && ['thinking', 'working'].includes(store.stateOf(active.id))) {
      action('cancel', `Parar a ${nameOf(active)}`, () => void store.cancel(active.id), {
        keywords: 'cancelar turno detener stop',
        hint: 'Corta su turno y, en cascada, lo que encargó; lo tuyo en cola se queda',
        confirm: {
          title: t('palette.stopOne.title', { bot: nameOf(active) }, $language),
          detail: t('palette.stopOne.detail', {}, $language),
          accept: t('palette.stopOne.accept', { bot: nameOf(active) }, $language),
        },
      });
    }
    // Parar todo (#358): todos los turnos en marcha y las rutinas y rondas hasta reanudar.
    action('stop-all', 'Parar todo', () => void store.cancel(null), {
      // Sin «rutinas»: quien las busca quiere verlas, no pararlas.
      keywords: 'cancelar detener stop all todos turnos pausa',
      hint: 'Para todos los turnos en marcha y pausa lo programado; lo tuyo en cola se queda',
      confirm: {
        title: t('palette.stopAll.title', {}, $language),
        detail: t('palette.stopAll.detail', {}, $language),
        accept: t('palette.stopAll.accept', {}, $language),
      },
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
      setting(page.kind, page.label, () => (store.view = pageTarget(page.kind)), `${page.keywords} ${'aliases' in page ? page.aliases : ''}`,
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
  const matching = $derived(store.paletteRoutines
    ? rank(items.filter((item) => item.section === 'routines'), query, Math.max(items.length, 1))
    : rank(items, query, query.trim() ? 6 : 4));
  /** Con resultados que contienen la palabra, lo que solo se parece por letras sueltas sobra. */
  const ranked = $derived(hits.length ? matching.filter((item) => matchesLiterally(query, item)) : matching);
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

  /** Lo que para cosas, a la espera de un sí. */
  let asking = $state.raw<PaletteItem>();

  const focusNow = (node: HTMLElement) => node.focus();

  async function backToSearch() {
    asking = undefined;
    await tick();
    input?.focus();
  }

  function onAskKey(e: KeyboardEvent) {
    // Intro mantenido: la misma pulsación no puede elegir y confirmar.
    if (e.key === 'Enter' && e.repeat) e.preventDefault();
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    void backToSearch();
  }

  function choose(i: number) {
    if (i < ranked.length) {
      if (ranked[i].confirm) asking = ranked[i];
      else go(ranked[i].run);
    }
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

  const ROUTINE_ICON = 'M3 12a9 9 0 1 1 2.6 6.4 M3 6v6h6 M12 7v5l3 2';
  const SETTINGS_ICON = 'M4 7h9 M17 7h3 M4 17h3 M11 17h9 M15 7m-2 0a2 2 0 1 0 4 0a2 2 0 1 0-4 0 M9 17m-2 0a2 2 0 1 0 4 0a2 2 0 1 0-4 0';
  /** Los mismos dibujos que el carril para los mismos sitios. */
  const ACTION_ICON: Record<string, string> = {
    'act:inbox': 'M3 13l3-8h12l3 8v6H3z M3 13h5l1.5 3h5l1.5-3h5',
    'act:tasks': 'M4 4h16v16H4z M8 8h8 M8 12h8 M8 16h5',
    'act:new-bot': 'M12 5v14 M5 12h14',
    'act:new-channel': 'M12 5v14 M5 12h14',
    'act:cancel': 'M7 7h10v10H7z',
    'act:stop-all': 'M7 7h10v10H7z',
    'act:resume-scheduler': 'M8 5l11 7-11 7z',
    'act:terminal': 'M4 5h16v14H4z M8 10l2.5 2L8 14 M13 15h3',
    'act:help': 'M3 7h18v10H3z M7 11h.01 M11 11h.01 M15 11h.01 M8 14h8',
  };
  const iconFor = (it: PaletteItem) =>
    it.section === 'routines' ? ROUTINE_ICON : it.section === 'settings' ? SETTINGS_ICON : (ACTION_ICON[it.id] ?? 'M9 6l6 6-6 6');

  const KIND_ICON: Record<SearchHit['kind'], string> = {
    message: 'M4 5h16v11H8l-4 4z',
    memory: 'M12 3a6 6 0 0 1 6 6c0 2.5-1.5 4-3 5v3H9v-3c-1.5-1-3-2.5-3-5a6 6 0 0 1 6-6zM9 21h6',
    task: 'M4 5h16v14H4zM8 10l2.5 2.5L16 8',
    routine: 'M12 7v5l3 2M21 12a9 9 0 1 1-9-9',
    skill: 'M6 3h9l3 3v15H6zM9 10h6M9 14h6M9 18h3',
  };
</script>

<div class="overlay palette">
  <button class="backdrop" tabindex="-1" aria-label="Cerrar la paleta" onclick={close}></button>
  <div class="panel" role="dialog" aria-modal="true" aria-label={store.paletteRoutines ? 'Rutinas' : 'Paleta de órdenes'}>
    {#if asking?.confirm}
      {@const { run, confirm } = asking}
      <!-- svelte-ignore a11y_interactive_supports_focus -->
      <div class="ask" role="alertdialog" aria-labelledby="palette-ask-title" aria-describedby="palette-ask-detail" onkeydown={onAskKey}>
        <h2 id="palette-ask-title">{confirm.title}</h2>
        <p id="palette-ask-detail">{confirm.detail}</p>
        <div class="choices">
          <button class="btn danger" type="button" onclick={() => go(run)}>{confirm.accept}</button>
          <!-- El foco, en lo que no para nada: dos Intros seguidos no pueden parar todo. -->
          <button class="btn" type="button" use:focusNow onclick={() => void backToSearch()}>{t('palette.keepGoing', {}, $language)}</button>
        </div>
      </div>
    {:else}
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
      <span class="glide" role="presentation" use:glide={'[aria-selected="true"]'}></span>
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
            <span class="ico"><Mascot {...lookFor(b)} state="idle" still size={26} pad={0} /></span>
          {:else if ch}
            <ChannelCluster bots={members} size={30} />
          {:else}
            <span class="ico glyph" aria-hidden="true">
              <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" style="stroke-width: 2; stroke-linecap: round; stroke-linejoin: round"><path d={iconFor(it)}></path></svg>
            </span>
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
    {/if}
  </div>
</div>

<style>
  .ask { padding: 22px 24px; }
  .ask h2 { margin: 0 0 8px; color: var(--text-strong); font-size: 20px; }
  .ask p { margin: 0; font-size: 15px; line-height: 1.5; }
  .ask .choices { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 18px; }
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
    animation: fade-in var(--t-2) backwards;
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
    border-radius: 22px;
    /* Sin sombra: sobre el fondo oscurecido no se ve, y WebKitGTK pasaba de 20 a 7 fotogramas al abrir. */
    overflow: hidden;
    transform-origin: 50% 0;
    animation: dialog-in var(--t-3) var(--ease-spring) backwards;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 18px;
    min-height: 60px;
    border-bottom: 1px solid var(--line);
    color: var(--muted);
  }
  .search svg { flex: none; }
  .search input {
    flex: 1;
    min-width: 0;
    background: transparent;
    border: 0;
    outline: none;
    font-size: 17px;
    color: var(--text-strong);
    text-overflow: ellipsis;
  }
  .search input::placeholder { color: var(--muted); font-weight: 600; opacity: 1; }
  .list {
    position: relative;
    overflow-y: auto;
    overflow-x: hidden;
    padding: 6px 10px 12px;
  }
  .list > .glide {
    border-radius: 12px;
    background: color-mix(in srgb, var(--blue) 13%, var(--surface-2));
    transition-duration: var(--t-1);
  }
  .head {
    padding: 14px 12px 6px;
    font-size: 12.5px;
    font-weight: 800;
    color: var(--muted);
  }
  .row {
    position: relative;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 42px;
    padding: 5px 12px;
    border: 0;
    border-radius: 12px;
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .row.active {
    --cluster-halo: transparent;
    background: color-mix(in srgb, var(--blue) 13%, var(--surface-2));
  }
  :global(.gliding) .row.active { background: transparent; }
  .row:active :is(.ico, .label) { transform: scale(0.97); }
  .ico {
    flex: none;
    width: 30px;
    height: 30px;
    display: grid;
    place-items: center;
  }
  .glyph {
    border-radius: 9px;
    background: var(--neutral-wash);
    color: var(--soft);
  }
  .active .glyph { color: var(--text-strong); }
  .label {
    color: var(--text-strong);
    font-weight: 700;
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
  .active :is(.hint, .where, .muted) { color: var(--text-strong); }
  .row:not(:has(.hint)) .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .row.hit {
    align-items: flex-start;
    padding-block: 9px;
  }
  .hit-body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .where {
    font-size: 12.5px;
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
  .active .snippet { color: var(--text-strong); }
  mark {
    background: var(--warning-wash);
    color: var(--yellow);
    border-radius: 4px;
    padding: 0 2px;
  }
  .muted {
    color: var(--muted);
    font-weight: 600;
  }
  .empty {
    overflow-wrap: anywhere;
    margin: 14px 12px;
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
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 18px;
    padding: 10px 18px;
    border-top: 1px solid var(--line);
    font-size: 12.5px;
    color: var(--muted);
  }
  footer kbd {
    margin-right: 3px;
  }
  footer button {
    min-height: 32px;
    padding: 0 12px;
    border: 0;
    border-radius: 9px;
    background: var(--blue);
    color: var(--on-accent);
    font-weight: 800;
    cursor: pointer;
  }
</style>
