<!--
  Panel de actividad: la línea de tiempo de una tarea o de un bot (`task_timeline`,
  `bot_timeline`). Mensajes, herramientas plegables con argumentos y resultado (ya redactados
  por omabotd), cambios de estado, errores y cambios de la tarea. Se pone al día en vivo con
  `timeline_entry`.

  #84: filtro por tipo, entradas plegables con su duración (y la de cada turno), lista virtual
  (solo se pintan las filas visibles; ver `timeline-view.ts`) y carga incremental de páginas
  anteriores al acercarse arriba, sin mover la vista al cargar ni al llegar entradas en vivo.
-->
<script lang="ts">
  import { untrack } from 'svelte';
  import { isCommandOutput } from './worktree-panel';
  import Mascot from './Mascot.svelte';
  import { language, t } from './i18n';
  import { api } from './api';
  import { lookFor } from './look';
  import { STATE_COLORS } from './mascot';
  import { store } from './store.svelte';
  import { panelMilestones, panelTurnLines, turnLineLabel } from './right-panel';
  import { TASK_COLORS, duration, when } from './tasks';
  import {
    CATEGORIES,
    TimelineSync,
    anchorAt,
    countByCategory,
    entriesForTarget,
    estimateHeight,
    filterEntries,
    layout,
    scrollForAnchor,
    startsTurn,
    turnDurations,
    visibleWindow,
    type Anchor,
    type TimelineCategory,
  } from './timeline-view';
  import { TURN_ORIGIN_LABELS, isUnattended, type Bot, type TimelineEntry } from './types';

  const nameOf = (bot?: Bot) => bot?.name ?? t('tasks.assistant', {}, $language);

  interface Props {
    target: { kind: 'task' | 'bot'; id: string };
    commandsOnly?: boolean;
    compactChannel?: string;
  }
  let { target, commandsOnly = false, compactChannel }: Props = $props();

  const PAGE = 100;
  /** Distancia al borde de arriba a la que se pide la página anterior. */
  const PREFETCH_PX = 600;
  /** Páginas seguidas que se cargan solas si el filtro deja la vista casi vacía. */
  const AUTO_PAGES = 5;

  // Las entradas se sustituyen enteras (sin proxy profundo): con miles, mejor así.
  let entries = $state.raw<TimelineEntry[]>([]);
  const targetKey = $derived(`${target.kind}:${target.id}`);
  let loadedKey = $state('');
  const currentEntries = $derived(entriesForTarget(entries, loadedKey, targetKey));
  // Los hitos se juntan en líneas (#760): con más hitos leídos, el turno en curso no se pierde.
  const milestones = $derived(compactChannel ? panelTurnLines(panelMilestones(currentEntries, compactChannel, 20)).slice(-3) : []);
  let active = $state<Set<TimelineCategory>>(new Set(CATEGORIES));
  const visible = $derived(filterEntries(currentEntries, active, commandsOnly ? isCommandOutput : undefined));
  const counts = $derived(countByCategory(currentEntries));
  const turns = $derived(turnDurations(currentEntries));
  let nextBefore = $state<number | undefined>(undefined);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let list = $state<HTMLElement | null>(null);

  // Lista virtual: alto medido de cada fila (por id) o una estimación hasta medirla.
  const heights = new Map<number, number>();
  let measured = $state(0);
  let scrollTop = $state(0);
  let viewport = $state(0);
  /** Pegado abajo: las entradas nuevas en vivo se siguen. */
  let stick = $state(true);
  /** Fila de arriba y su distancia al borde, para no mover la vista al cambiar la lista. */
  let anchor: Anchor | null = null;
  let autoBudget = AUTO_PAGES;
  const lay = $derived.by(() => {
    void measured;
    const rows = visible;
    return layout(rows.length, (i) => heights.get(rows[i].id) ?? estimateHeight(rows[i]));
  });
  const win = $derived(visibleWindow(lay, scrollTop, viewport));
  const rows = $derived(visible.slice(win.start, win.end));

  /** Herramientas desplegadas y mensajes largos abiertos (sobreviven a salir de la ventana). */
  let opened = $state<Record<number, boolean>>({});
  let expanded = $state<Record<number, boolean>>({});

  function toggleCategory(c: TimelineCategory) {
    const next = new Set(active);
    if (next.has(c)) next.delete(c);
    else next.add(c);
    active = next;
    autoBudget = AUTO_PAGES;
  }

  function showAll() {
    active = new Set(CATEGORIES);
    autoBudget = AUTO_PAGES;
  }

  function foldAll() {
    opened = {};
    expanded = {};
  }

  /** Mide cada fila pintada; si crece una que está por encima de la vista, el ancla compensa. */
  function measure(node: HTMLElement, id: number) {
    let current = id;
    const ro = new ResizeObserver(() => {
      const h = node.offsetHeight;
      if (h > 0 && heights.get(current) !== h) {
        heights.set(current, h);
        measured++;
      }
    });
    ro.observe(node);
    return {
      update(next: number) {
        current = next;
      },
      destroy() {
        ro.disconnect();
      },
    };
  }

  /** Mensajes cuyo texto no cabe en el recorte (según el desbordamiento real, no los caracteres). */
  let clipped = $state<Record<number, boolean>>({});

  /** Vigila si el texto plegado de un mensaje desborda (columna estrecha, líneas largas…). */
  function overflow(node: HTMLElement, id: number) {
    let current = id;
    const check = () => {
      // Desplegado no se puede saber: se conserva lo que había (el botón sigue para plegar).
      if (expanded[current]) return;
      const over = node.scrollHeight > node.clientHeight + 1;
      if ((clipped[current] ?? false) !== over) clipped[current] = over;
    };
    const ro = new ResizeObserver(check);
    ro.observe(node);
    untrack(check);
    return {
      update(next: number) {
        current = next;
        untrack(check);
      },
      destroy() {
        ro.disconnect();
      },
    };
  }

  function onScroll() {
    if (!list) return;
    scrollTop = list.scrollTop;
    stick = atBottom();
    anchor = anchorAt(visible, lay, scrollTop);
    if (scrollTop < PREFETCH_PX) {
      autoBudget = AUTO_PAGES;
      void older();
    }
  }

  // Tras cada cambio de la lista o de las medidas: seguir abajo o dejar el ancla donde estaba.
  $effect(() => {
    const l = lay;
    const rowsNow = visible;
    if (!list) return;
    const target = stick ? Math.max(0, l.total - list.clientHeight) : anchor ? scrollForAnchor(rowsNow, l, anchor) : null;
    if (target !== null && Math.abs(list.scrollTop - target) > 1) {
      list.scrollTop = target;
      scrollTop = list.scrollTop;
    }
  });

  // Si lo que pasa el filtro no llena la vista y hay más atrás, se piden unas páginas más.
  $effect(() => {
    if (compactChannel || loading || nextBefore === undefined || error) return;
    if (lay.total < viewport + PREFETCH_PX && autoBudget > 0) {
      autoBudget--;
      void older();
    }
  });

  let askNextStatus = $state<Record<number, { state: 'saving' | 'saved' } | { state: 'error'; error: string }>>({});
  async function askNext(id: number) {
    askNextStatus[id] = { state: 'saving' };
    try {
      await api.askNextAutomaticPermission(id);
      askNextStatus[id] = { state: 'saved' };
    } catch (err) {
      askNextStatus[id] = { state: 'error', error: String(err) };
    }
  }

  const page = (before?: number) =>
    target.kind === 'task' ? api.taskTimeline(target.id, PAGE, before) : api.botTimeline(target.id, compactChannel ? 24 : PAGE, before);

  const mine = (e: TimelineEntry) => (target.kind === 'task' ? e.task_id === target.id : e.bot_id === target.id);

  // Entradas en vivo: se juntan y se aplican una vez por fotograma (una copia por tanda, no
  // una por entrada), así una ráfaga no recalcula el filtro y la maqueta en cada evento. La
  // reconciliación con las páginas está en `TimelineSync` (ver `timeline-view.ts`).
  const sync = new TimelineSync();
  let flushing = 0;
  function upsert(e: TimelineEntry) {
    sync.live(e);
    if (!flushing) flushing = requestAnimationFrame(flush);
  }
  function flush() {
    flushing = 0;
    if (sync.flush()) {
      if (compactChannel) sync.entries = sync.entries.slice(-24);
      entries = sync.entries;
    }
  }
  /** Empieza una petición de página: la cola se aplica antes (ver `TimelineSync.begin`). */
  function begin(): Set<number> {
    const seen = sync.begin();
    entries = sync.entries;
    return seen;
  }

  /** Cambia cada vez que se cambia de tarea o de bot: las respuestas viejas se ignoran. */
  let generation = 0;
  /** «Reintentar» tras un error: vuelve a pedir la primera página. */
  let retries = $state(0);

  // El panel sigue montado durante un corte. Al volver, pide la página que incluye
  // lo que se perdió y reconcilia los eventos que lleguen durante esa lectura.
  $effect.pre(() => {
    void retries;
    const key = targetKey;
    const connected = store.connection.state === 'connected';
    const gen = ++generation;
    sync.reset();
    entries = [];
    loadedKey = key;
    nextBefore = undefined;
    error = null;
    loading = connected;
    heights.clear();
    opened = {};
    expanded = {};
    clipped = {};
    stick = true;
    scrollTop = 0;
    anchor = null;
    autoBudget = AUTO_PAGES;
    if (!connected) return;
    let alive = true;
    const off = store.onTimeline((e) => {
      if (alive && mine(e)) upsert(e);
    });
    const seen = begin();
    page()
      .then((p) => {
        if (!alive || gen !== generation || key !== targetKey) return;
        // Las que llegaron en vivo mientras tanto ganan a la foto de la página.
        sync.page(seen, p.entries);
        if (compactChannel) sync.entries = sync.entries.slice(-24);
        entries = sync.entries;
        nextBefore = p.next_before ?? undefined;
      })
      .catch((e) => alive && gen === generation && (error = String(e)))
      .finally(() => {
        sync.abandon(seen);
        if (alive && gen === generation) loading = false;
      });
    return () => {
      alive = false;
      off();
      if (flushing) cancelAnimationFrame(flushing);
      flushing = 0;
      sync.reset();
    };
  });

  function atBottom(): boolean {
    return !list || list.scrollHeight - list.scrollTop - list.clientHeight < 40;
  }

  async function older() {
    if (nextBefore === undefined || loading) return;
    const gen = generation;
    error = null;
    loading = true;
    // La vista no se mueve: el efecto de arriba la deja en la misma fila (o abajo del todo,
    // si estaba pegada abajo porque lo cargado aún no llenaba la vista).
    if (list && !stick) anchor = anchorAt(visible, lay, list.scrollTop);
    const seen = begin();
    try {
      const p = await page(nextBefore);
      if (gen !== generation) return;
      sync.page(seen, p.entries);
      entries = sync.entries;
      nextBefore = p.next_before ?? undefined;
    } catch (e) {
      if (gen === generation) error = String(e);
    } finally {
      sync.abandon(seen);
      if (gen === generation) loading = false;
    }
  }

  function author(e: TimelineEntry & { kind: 'message' }): string {
    if (e.author.kind === 'human') return t('activity.you', {}, $language);
    if (e.author.kind === 'system') return t('activity.system', {}, $language);
    return nameOf(store.botById(e.author.bot_id));
  }

  const oneLine = (s: string | undefined) => (s ?? '').split('\n')[0];
</script>

{#if compactChannel}
  {#if error}
    <div class="compact-error" role="alert">
      <p>{t('activity.botError', { name: nameOf(store.botById(target.id)) }, $language)}</p>
      <button type="button" class="retry" onclick={() => retries++}>{t('activity.retry', {}, $language)}</button>
    </div>
  {:else if loading && !milestones.length}<p class="quiet" role="status">{t('activity.loading', {}, $language)}</p>
  {:else if !milestones.length}<p class="quiet" role="status">{t('activity.noTurns', { name: nameOf(store.botById(target.id)) }, $language)}</p>
  {:else}
    <!-- Solo turnos (en curso, terminados juntos, errores): los mensajes ya están en el chat. -->
    <ul class="recent" aria-label={t('activity.recent', { name: nameOf(store.botById(target.id)) }, $language)}>
      {#each milestones as milestone (`${milestone.kind}:${milestone.id}`)}
        {@const label = turnLineLabel(milestone, $language)}
        <li class:bad={milestone.kind === 'error' || milestone.kind === 'cancelled'}>
          {label.text} · {label.at}<time datetime={new Date(milestone.ts_ms).toISOString()}>{when(milestone.ts_ms, $language)}</time>
        </li>
      {/each}
    </ul>
  {/if}
{:else}
<div class="panel">
  <div class="bar">
    {#if !commandsOnly}
      <div class="chips" role="group" aria-label={t('activity.filter', {}, $language)}>
        {#each CATEGORIES as c (c)}
          <button
            type="button"
            class="chip"
            class:on={active.has(c)}
            aria-pressed={active.has(c)}
            onclick={() => toggleCategory(c)}>{t(`activity.category.${c}`, {}, $language)} <span class="n">{counts[c]}</span></button
          >
        {/each}
        {#if active.size !== CATEGORIES.length}
          <button type="button" class="link" onclick={showAll}>{t('activity.all', {}, $language)}</button>
        {/if}
      </div>
    {/if}
    {#if currentEntries.length}
      <span class="status" role="status">
        {t('activity.loaded', { visible: visible.length, total: currentEntries.length }, $language)}{#if loading} · {t('activity.loadingMore', {}, $language)}{/if}
      </span>
    {/if}
    {#if nextBefore !== undefined}
      <button type="button" class="link" onclick={older} disabled={loading}>{t('activity.older', {}, $language)}</button>
    {/if}
    {#if Object.keys(opened).length || Object.keys(expanded).length}
      <button type="button" class="link" onclick={foldAll}>{t('activity.collapseAll', {}, $language)}</button>
    {/if}
  </div>

  {#if !store.connected}
    <p class="empty" role="status">{store.connection.state === 'connecting' ? t('activity.connecting', {}, $language) : t('activity.offline', {}, $language)}</p>
  {:else if error}
    <div class="compact-error" role="alert">
      <p>{nextBefore !== undefined ? t('activity.olderError', {}, $language) : t('activity.readError', {}, $language)}</p>
      <button type="button" class="retry" onclick={() => nextBefore !== undefined ? older() : retries++}>{t('activity.retry', {}, $language)}</button>
    </div>
  {:else if !visible.length}
    <p class="empty" role="status">
      {#if loading}{t('activity.loading', {}, $language)}
      {:else if commandsOnly}{t('activity.noCommands', {}, $language)}
      {:else if currentEntries.length}{nextBefore !== undefined ? t('activity.more', {}, $language) : t('activity.noMatch', {}, $language)}
      {:else}{t('activity.empty', {}, $language)}{/if}
    </p>
  {/if}

  <div class="activity" bind:this={list} bind:clientHeight={viewport} onscroll={onScroll}>
    <div class="spacer" style:height="{lay.total}px">
      <div class="win" style:transform="translateY({win.top}px)">
  {#each rows as e, k (e.id)}
    {@const i = win.start + k}
    <div class="row" use:measure={e.id}>
    {#if startsTurn(visible, i)}
      {@const span = e.turn_id ? turns.get(e.turn_id) : undefined}
      <div class="turn"><span>{t('activity.turn', {}, $language)}{#if span}&nbsp;· {duration(span, $language)}{/if}</span></div>
    {/if}
    {#if e.kind === 'message'}
      <div class="msg" class:human={e.author.kind === 'human'}>
        <div class="who">
          {#if e.author.kind === 'bot'}
            <Mascot {...lookFor(store.botById(e.author.bot_id))} state="idle" size={22} pad={0} />
          {/if}
          <span class="name">{author(e)}</span>
          {#if target.kind === 'task' && e.bot_id && e.author.kind === 'human'}
            <span class="to">→ {nameOf(store.botById(e.bot_id))}</span>
          {/if}
          {#if e.origin}
            <span
              class="origin"
              class:unattended={isUnattended(e.origin)}
              title={isUnattended(e.origin) ? t('activity.unattended', {}, $language) : t('activity.origin', {}, $language)}
              >{Object.hasOwn(TURN_ORIGIN_LABELS, e.origin) ? t(`activity.origin.${e.origin}`, {}, $language) : e.origin}</span
            >
          {/if}
          <time>{when(e.ts_ms, $language)}</time>
        </div>
        <p class="text" class:open={expanded[e.id]} use:overflow={e.id}>{e.text}{e.truncated ? '…' : ''}</p>
        {#if clipped[e.id] || expanded[e.id]}
          <button type="button" class="link" onclick={() => (expanded[e.id] = !expanded[e.id])}>
            {expanded[e.id] ? t('activity.collapse', {}, $language) : t('activity.expand', {}, $language)}
          </button>
        {/if}
      </div>
    {:else if e.kind === 'tool' && e.tool === 'approval_automatic' && e.source === 'omabot'}
      {@const status = askNextStatus[e.id]}
      <details class="tool" open={opened[e.id] ?? false} ontoggle={(ev) => (opened[e.id] = ev.currentTarget.open)}>
        <summary>
          <span class="tname">{t('activity.automatic', {}, $language)}</span>
          <span class="targs" title={e.result}>{e.result}</span>
          <time>{when(e.ts_ms, $language)}</time>
        </summary>
        <div class="body">
          <pre>{e.args}</pre>
          <button type="button" class="btn"
            disabled={status?.state === 'saving' || status?.state === 'saved'}
            onclick={() => askNext(e.id)}>{t('activity.ask', {}, $language)}</button>
          {#if status}
            <span class="hint" role="status">
              {status.state === 'error' ? t('activity.saveError', { error: status.error }, $language)
                : status.state === 'saving' ? t('activity.saving', {}, $language) : t('activity.saved', {}, $language)}
            </span>
          {/if}
        </div>
      </details>
    {:else if e.kind === 'tool'}
      <details
        class="tool"
        class:bad={e.is_error}
        class:pending={e.result === undefined && e.source === 'engine'}
        open={opened[e.id] ?? false}
        ontoggle={(ev) => (opened[e.id] = ev.currentTarget.open)}
      >
        <summary>
          <span class="tname">{e.tool === 'approval_review' ? t('activity.review', {}, $language) : e.tool}</span>
          <span class="targs" title={e.args}>{oneLine(e.args)}</span>
          {#if e.duration_ms !== undefined}<span class="dur">{duration(e.duration_ms, $language)}</span>{/if}
          {#if target.kind === 'task' && e.bot_id}<span class="by">{nameOf(store.botById(e.bot_id))}</span>{/if}
        </summary>
        <div class="body">
          {#if e.args}
            <span class="label">{t('activity.args', {}, $language)}</span>
            <pre>{e.args}</pre>
          {/if}
          {#if e.result !== undefined}
            <span class="label">{e.tool === 'approval_review' ? t('activity.decision', {}, $language) : e.is_error ? t('activity.error', {}, $language) : t('tasks.result', {}, $language)}</span>
            <pre>{e.result || t('activity.emptyResult', {}, $language)}</pre>
          {:else}
            <span class="hint">{e.source === 'engine' ? t('activity.pending', {}, $language) : ''}</span>
          {/if}
          <span class="hint">{e.source === 'omabot' ? t('activity.internal', {}, $language) : t('activity.engine', {}, $language)} · {when(e.ts_ms, $language)}</span>
        </div>
      </details>
    {:else if e.kind === 'state'}
      <div class="line" style:color={STATE_COLORS[e.state]}>
        <span class="dot"></span>
        {#if target.kind === 'task' && e.bot_id}{nameOf(store.botById(e.bot_id))} · {/if}{t(`activity.bot.${e.state}`, {}, $language)}
        <time>{when(e.ts_ms, $language)}</time>
      </div>
    {:else if e.kind === 'cancelled'}
      <div class="line warn">■ {t('activity.cancelled', {}, $language)} <time>{when(e.ts_ms, $language)}</time></div>
    {:else if e.kind === 'error'}
      <div class="err">
        <span class="label">{t('activity.error', {}, $language)}</span>
        <p>{e.message}</p>
      </div>
    {:else if e.kind === 'task'}
      <button class="task" onclick={() => e.task_id && store.openTasks({ taskId: e.task_id })}>
        <span class="kicker">{t('activity.task', {}, $language)}</span>
        <span class="ttitle">{e.title}</span>
        <span class="tstate">
          {#if e.from}<span style:color={TASK_COLORS[e.from]}>{t(`tasks.state.${e.from}`, {}, $language)}</span> → {/if}<span
            style:color={TASK_COLORS[e.state]}>{t(`tasks.state.${e.state}`, {}, $language)}</span
          >
        </span>
      </button>
    {:else if e.kind === 'dispatch'}
      <div class="dispatch" class:bad={e.state === 'failed' || e.state === 'missing'}>
        <span class="kicker">{t('activity.attempt', { count: e.attempt }, $language)}</span>
        <span class="tstate">
          {#if target.kind === 'task' && e.bot_id}{nameOf(store.botById(e.bot_id))}{' · '}{/if}{t(`activity.dispatch.${e.state}`, {}, $language)}
        </span>
        {#if e.summary}<p class="text">{e.summary}</p>{/if}
      </div>
    {:else if e.kind === 'note'}
      <div class="dispatch note">
        <span class="kicker">{t('activity.note', {}, $language)}</span>
        <span class="tstate">
          {#if e.bot_id}{nameOf(store.botById(e.bot_id))}{' · '}{/if}<time>{when(e.ts_ms, $language)}</time>
        </span>
        <p class="text">{e.text}</p>
      </div>
    {/if}
    </div>
  {/each}
      </div>
    </div>
  </div>
</div>
{/if}

<style>
  .recent {
    display: grid;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
    overflow-wrap: anywhere;
  }
  .recent li {
    position: relative;
    padding-inline-start: 18px;
  }
  .recent li::before {
    content: '';
    position: absolute;
    inset-block-start: calc(0.72em - 3.5px);
    inset-inline-start: 2px;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
    opacity: 0.6;
  }
  .quiet {
    margin: 0;
    color: var(--muted);
  }
  .recent time {
    margin-left: 0;
    color: var(--muted);
  }
  .recent .bad {
    color: var(--red);
  }
  .compact-error {
    display: grid;
    gap: 6px;
  }
  .compact-error p {
    margin: 0;
    color: var(--red);
  }
  .retry {
    justify-self: start;
    min-height: 36px;
    border: 1px solid var(--line);
    border-radius: 10px;
    font-weight: 800;
    cursor: pointer;
    color: var(--text-strong);
    background: var(--surface);
    padding: 4px 12px;
  }
  .origin {
    font-size: 11px;
    font-weight: 800;
    border-radius: 999px;
    padding: 0 8px;
    background: var(--surface);
    color: var(--soft);
  }
  .origin.unattended {
    color: var(--yellow);
  }
  .panel {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-height: 0;
    flex: 1;
  }
  /* En estrecho, la cabecera y el objetivo pueden ocupar toda la altura del
     panel de Tareas. Permite bajar a la actividad y deja sitio para sus filas. */
  :global(.tasks > aside):has(> .panel) {
    overflow-y: auto;
  }
  :global(.tasks > aside:has(> .goal)) > .panel {
    min-height: 15rem;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  /* Encendido es lo normal y no grita; apagado se ve apagado. */
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    padding: 3px 11px;
    border: 1px solid var(--line);
    border-radius: 999px;
    background: transparent;
    color: var(--muted);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background-color var(--t-1), border-color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .chip:hover {
    border-color: var(--control-line);
  }
  .chip:active {
    transform: scale(0.95);
  }
  .chip.on {
    border-color: transparent;
    background: var(--neutral-tint);
    color: var(--text-strong);
  }
  .chip .n {
    color: var(--soft);
    font-variant-numeric: tabular-nums;
  }
  .status {
    font-size: 12px;
    color: var(--muted);
    margin-left: auto;
  }
  .link {
    border: 0;
    background: transparent;
    color: var(--blue);
    font-weight: 800;
    font-size: 12.5px;
    min-height: 28px;
    padding: 2px 6px;
    border-radius: 7px;
    cursor: pointer;
  }
  .link:hover:not(:disabled) {
    background: var(--neutral-wash);
  }
  .link:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .activity {
    overflow-y: auto;
    overflow-anchor: none;
    min-height: 0;
    flex: 1;
    padding: 4px 2px 0;
  }
  .spacer {
    position: relative;
  }
  .win {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
  }
  /* La separación va dentro de la fila para que su alto medido la incluya. */
  .row {
    display: flex;
    flex-direction: column;
    padding-bottom: 8px;
  }
  .empty {
    margin: 10px 0;
    color: var(--muted);
    font-size: 14px;
  }
  .turn {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 2px 0 8px;
    font-size: 11px;
    font-weight: 800;
    color: var(--muted);
  }
  .turn::before,
  .turn::after {
    content: '';
    flex: 1;
    border-top: 1px dashed var(--line);
  }
  time {
    margin-left: auto;
    font-size: 11.5px;
    color: var(--muted);
    font-weight: 700;
    white-space: nowrap;
  }
  .msg {
    background: var(--surface);
    border-radius: 14px;
    padding: 9px 12px;
  }
  .msg.human {
    background: color-mix(in srgb, var(--user) 45%, var(--surface));
  }
  .who {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .name {
    font-weight: 900;
    color: var(--text-strong);
    font-size: 14px;
  }
  .to {
    font-size: 12.5px;
    color: var(--soft);
  }
  .text {
    margin: 4px 0 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: 14px;
    line-height: 1.4;
    max-height: 9.8em;
    overflow: hidden;
  }
  .text.open {
    max-height: none;
  }
  .tool {
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface-2);
  }
  .tool summary {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 10px;
    cursor: pointer;
    list-style: none;
    min-width: 0;
  }
  .tool summary:hover {
    background: var(--neutral-wash);
    border-radius: 11px;
  }
  .tool summary::-webkit-details-marker {
    display: none;
  }
  .tool summary::before {
    content: '▸';
    color: var(--muted);
    font-size: 11px;
    transition: transform var(--t-1) var(--ease-out);
  }
  .tool[open] summary::before {
    transform: rotate(90deg);
  }
  .tname {
    font-family: var(--mono);
    font-size: 12.5px;
    font-weight: 700;
    color: var(--cyan);
    flex: none;
  }
  .tool.bad .tname {
    color: var(--red);
  }
  .tool.pending .tname {
    color: var(--purple);
  }
  .targs {
    font-family: var(--mono);
    font-size: 12px;
    color: var(--soft);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    flex: 1;
  }
  .dur,
  .by {
    font-size: 11.5px;
    color: var(--muted);
    white-space: nowrap;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 0 10px 10px;
  }
  .label {
    font-size: 12.5px;
    font-weight: 700;
    color: var(--muted);
  }
  .hint {
    font-size: 12px;
    color: var(--muted);
  }
  pre {
    margin: 0;
    padding: 8px 10px;
    background: var(--bg-dark);
    border-radius: 8px;
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 260px;
    overflow-y: auto;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12.5px;
    font-weight: 800;
    padding: 0 4px;
  }
  .line.warn {
    color: var(--yellow);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: currentColor;
    flex: none;
  }
  .err {
    border-left: 3px solid var(--red);
    background: color-mix(in srgb, var(--red) 10%, var(--surface-2));
    border-radius: 8px;
    padding: 7px 10px;
  }
  .err .label {
    color: var(--red);
  }
  .err p {
    margin: 2px 0 0;
    font-size: 13px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .task {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    text-align: left;
    border: 1px solid var(--line);
    background: transparent;
    border-radius: 12px;
    padding: 8px 12px;
    cursor: pointer;
    transition: border-color var(--t-1), background-color var(--t-1);
  }
  .task:hover {
    border-color: var(--control-line);
  }
  .kicker {
    font-size: 11.5px;
    font-weight: 800;
    color: var(--yellow);
  }
  .ttitle {
    font-weight: 800;
    color: var(--text-strong);
  }
  .tstate {
    font-size: 13px;
    font-weight: 800;
  }
  .dispatch {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border-left: 3px solid var(--line);
    padding: 4px 10px;
  }
  .dispatch.bad {
    border-left-color: var(--red);
  }
  .dispatch .text {
    margin: 2px 0 0;
    font-size: 13px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
