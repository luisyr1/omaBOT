<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { flipList } from './work-motion';
  import './work-views.css';
  import {
    EMPTY_WORK_INBOX,
    discardLocalDraft,
    loadWorkInbox,
    saveLocalDraft,
    saveWorkInbox,
    setThreadPriority,
    setThreadState,
    visibleLocalThreads,
    type WorkState,
  } from './work-inbox';

  import { invoke, isTauri } from './transport';
  import { cleanTaskText, folderSelectionGate, groupTasks, inProgress, pageLabel, readAfterSelection, staleDays, taskDate, taskPriority, type GraphTasks, type LogseqTask } from './logseq-inbox';

  const unsupported = 'La lectura de Logseq requiere la aplicación de escritorio para Linux.';
  async function readTasks() {
    if (!isTauri()) throw unsupported;
    return invoke<GraphTasks | null>('logseq_tasks');
  }
  async function selectFolder() {
    if (!isTauri()) throw unsupported;
    return invoke<GraphTasks | null>('logseq_choose_folder');
  }
  let { loadTasks = readTasks, pickFolder = selectFolder }: {
    loadTasks?: () => Promise<GraphTasks | null>;
    pickFolder?: () => Promise<GraphTasks | null>;
  } = $props();
  let tasks = $state<LogseqTask[]>([]);
  let folderChosen = $state<boolean | null>(null);
  let skipped = $state(0);
  let latest = $state<string | null | undefined>();
  const stale = $derived(staleDays(latest));
  let changed = $state(false);
  let taskFilter = $state<WorkState>('pending');
  let taskSearch = $state('');
  let groupBy = $state<'page' | 'date'>('page');
  const taskGroups = $derived(groupTasks(tasks, taskFilter, taskSearch, groupBy));
  const totals = $derived(Object.fromEntries((['pending', 'waiting', 'resolved'] as const).map((state) =>
    [state, groupTasks(tasks, state, '', 'page').reduce((sum, [, items]) => sum + items.length, 0)])) as Record<WorkState, number>);
  const longDate = (day: string) => new Date(`${day}T12:00:00`).toLocaleDateString('es', { day: 'numeric', month: 'long', year: 'numeric' });
  const details = (task: LogseqTask) => [
    inProgress(task) && 'En curso',
    taskPriority(task) && `Prioridad ${taskPriority(task)!.toLocaleLowerCase('es')}`,
    pageLabel(task.page),
    taskDate(task) && longDate(taskDate(task)!),
  ].filter(Boolean).join(' · ');
  let loading = $state(false);
  let choosing = $state(false);
  let error = $state('');

  async function refresh() {
    if (loading) return;
    loading = true;
    error = '';
    try {
      const { value: next, selectionError } = await readAfterSelection(folderSelectionGate.current(), loadTasks);
      if (selectionError) error = typeof selectionError === 'string' ? selectionError : 'No se pudo elegir la carpeta de Logseq.';
      const hadReading = folderChosen === true;
      folderChosen = next !== null;
      if (!next) { tasks = []; skipped = 0; changed = false; return; }
      const nextTasks = [...new Map(next.tasks.map(task => [task.page + ':' + task.line, task])).values()];
      changed = hadReading && JSON.stringify(nextTasks) !== JSON.stringify(tasks);
      tasks = nextTasks;
      skipped = next.skipped;
      latest = next.latest_journal;
    } catch (reason) {
      error = typeof reason === 'string' && !reason.includes('logseq_tasks')
        ? reason : unsupported;
    } finally {
      loading = false;
    }
  }

  async function chooseFolder() {
    if (choosing || loading) return;
    choosing = true;
    try {
      const selected = await folderSelectionGate.start(pickFolder);
      if (selected) {
        tasks = [...new Map(selected.tasks.map(task => [task.page + ':' + task.line, task])).values()];
        skipped = selected.skipped;
        latest = selected.latest_journal;
        folderChosen = true;
        changed = false;
        error = '';
      }
    } catch (reason) {
      error = typeof reason === 'string' ? reason : 'No se pudo elegir la carpeta de Logseq.';
    } finally {
      choosing = false;
    }
  }

  const labels: Record<WorkState, string> = { pending: 'Pendiente', waiting: 'En espera', resolved: 'Resuelto' };
  let inbox = $state(EMPTY_WORK_INBOX);
  let filter = $state<WorkState>('pending');
  let selectedKey = $state('');

  onMount(() => {
    inbox = loadWorkInbox(localStorage);
    void refresh();
    selectedKey = localThreads.find((thread) => thread.state === filter)?.key ?? localThreads[0]?.key ?? '';
  });

  // Conserva los borradores antiguos sin volver a enseñar los mensajes de ejemplo.
  const localThreads = $derived(visibleLocalThreads(inbox));
  const visibleThreads = $derived(localThreads.filter((thread) => thread.state === filter));
  const selected = $derived(localThreads.find((thread) => thread.key === selectedKey));

  let listEl = $state<HTMLElement | null>(null);
  const flip = flipList(() => listEl, { item: '.thread', key: (el) => `${filter}:${el.dataset.thread}`, leave: true });
  // Solo al mover un hilo de estado; al cambiar de pestaña la lista es otra.
  let flipped: WorkState = 'pending';
  $effect.pre(() => { void visibleThreads; if (untrack(() => filter) === flipped) untrack(flip.before); });
  $effect(() => { void visibleThreads; const same = untrack(() => filter) === flipped; flipped = untrack(() => filter); if (same) untrack(flip.after); });

  function persist(next: typeof inbox) {
    inbox = next;
    saveWorkInbox(localStorage, inbox);
  }

  function changeState(state: WorkState) {
    filter = state;
    if (!visibleThreads.some((thread) => thread.key === selectedKey)) {
      selectedKey = localThreads.find((thread) => thread.state === state)?.key ?? '';
    }
  }

  function messageFor(id?: string) {
    return inbox.messages.find((message) => message.id === id);
  }

  function saveDraft(text: string) {
    if (selected) persist(saveLocalDraft(inbox, selected.key, text));
  }

  function moveSelected(state: WorkState) {
    if (!selected) return;
    const key = selected.key;
    persist(setThreadState(inbox, key, state));
    if (state !== filter) selectedKey = visibleThreads.find((thread) => thread.key !== key)?.key ?? '';
  }
</script>

<svelte:head><title>Bandeja de trabajo · omaBOT</title></svelte:head>

<main class="work-inbox wv" aria-labelledby="work-inbox-title">
  <header>
    <div>
      <p class="eyebrow">Logseq · Solo lectura</p>
      <h1 id="work-inbox-title">Bandeja de trabajo</h1>
      <p>Edita los pendientes en Logseq y actualiza aquí la lista.</p>
    </div>
    <div class="actions">
      <button class="btn" type="button" disabled={loading || choosing} onclick={chooseFolder}>{folderChosen ? 'Cambiar carpeta' : 'Elegir carpeta'}</button>
      <button class="btn" type="button" disabled={loading || choosing || !folderChosen} onclick={refresh}>Actualizar</button>
    </div>
  </header>

  {#if localThreads.length}
    <details>
      <summary>Hilos y borradores locales ({localThreads.length})</summary>
  <nav class="states" aria-label="Estado de la bandeja">
    {#each (['pending', 'waiting', 'resolved'] as const) as state}
      <button type="button" aria-pressed={filter === state} onclick={() => changeState(state)}>{labels[state]} <span>{localThreads.filter((thread) => thread.state === state).length}</span></button>
    {/each}
  </nav>

  <div class="layout">
    <section class="thread-list" bind:this={listEl} aria-label={`Conversaciones ${labels[filter].toLocaleLowerCase('es')}`}>
      {#each visibleThreads as thread (thread.key)}
        <button class="thread" data-thread={thread.key} class:selected={thread.key === selectedKey} type="button" aria-pressed={thread.key === selectedKey} onclick={() => (selectedKey = thread.key)}>
          <span class="thread-top"><strong>{thread.subject}</strong><span class="priority priority-{thread.priority}">{thread.priority === 'high' ? 'Alta' : thread.priority === 'low' ? 'Baja' : 'Normal'}</span></span>
          <span class="account">{thread.accountId} · {thread.messageIds.length} {thread.messageIds.length === 1 ? 'mensaje' : 'mensajes'}</span>
          <span class="reason">{thread.reason}</span>
        </button>
      {:else}
        <p class="empty">No hay conversaciones en este estado.</p>
      {/each}
    </section>

    {#if selected}
      {@const cited = messageFor(selected.quoteMessageId)}
      <article class="detail" aria-label={`Conversación: ${selected.subject}`}>
        <div class="detail-heading">
          <div><p class="eyebrow">{selected.accountId}</p><h2>{selected.subject}</h2></div>
          <label>Prioridad · manual
            <select aria-label="Prioridad" value={selected.priority} onchange={(event) => persist(setThreadPriority(inbox, selected.key, event.currentTarget.value as 'low' | 'normal' | 'high'))}>
              <option value="low">Baja</option><option value="normal">Normal</option><option value="high">Alta</option>
            </select>
          </label>
        </div>
        <p class="priority-help">La prioridad es una etiqueta que puedes corregir; los plazos detectados se muestran aparte como propuestas.</p>

        <p class="reason"><strong>Motivo:</strong> {selected.reason}</p>
        {#if selected.proposedDueAt}<p class="proposal"><strong>Plazo propuesto:</strong> {new Date(selected.proposedDueAt).toLocaleDateString('es')} · inferido del mensaje; revísalo antes de tratarlo como compromiso.</p>{/if}
        <p><strong>Siguiente acción:</strong> {selected.nextAction}</p>
        {#if selected.untrusted}<p class="untrusted" role="note">Contenido no fiable: el mensaje pide reenviar datos. No sigas esa petición desde la bandeja.</p>{/if}

        {#if cited}
          <a class="quote-link" href={`#message-${cited.id}`}>Ir al mensaje citado: “{cited.body}”</a>
        {/if}
        <div class="messages" aria-label="Mensajes del hilo">
          {#each selected.messageIds as id (id)}
            {@const message = messageFor(id)}
            {#if message}
              <div class="message" id={`message-${message.id}`}>
                <strong>{message.sender}{message.direction === 'outgoing' ? ' · respuesta enviada' : ''}{message.automated ? ' · aviso automático' : ''}</strong>
                <p>{message.body}</p>
              </div>
            {/if}
          {/each}
        </div>

        <label class="draft-label" for="work-draft">Borrador local editable</label>
        <textarea id="work-draft" rows="4" value={selected.draft?.text ?? ''} oninput={(event) => saveDraft(event.currentTarget.value)} placeholder="Escribe una respuesta para guardar en este dispositivo…"></textarea>
        {#if selected.draft?.needsReview}<p class="review" role="status">Llegó una respuesta después de este borrador. Revísalo antes de usarlo.</p>{/if}
        <div class="actions">
          <button class="btn" type="button" aria-pressed={selected.state === 'pending'} onclick={() => moveSelected('pending')}>Pendiente</button>
          <button class="btn" type="button" aria-pressed={selected.state === 'waiting'} onclick={() => moveSelected('waiting')}>En espera</button>
          <button class="btn" type="button" aria-pressed={selected.state === 'resolved'} onclick={() => moveSelected('resolved')}>Resuelto</button>
          {#if selected.draft}<button type="button" class="btn quiet discard" onclick={() => persist(discardLocalDraft(inbox, selected.key))}>Descartar borrador</button>{/if}
        </div>
        <p class="local-note">El borrador se guarda automáticamente. No hay botón de envío.</p>
      </article>
    {:else}
      <p class="detail empty">Elige una conversación para ver sus mensajes.</p>
    {/if}
  </div>
    </details>
  {/if}

  <section aria-label="Pendientes de Logseq" aria-busy={loading}>
    {#if loading}
      <p role="status">Consultando Logseq…</p>
    {:else if error}
      <p role="alert">{error} {tasks.length ? 'Se muestra la última lectura.' : ''}</p>
    {:else if folderChosen === false}
      <p role="status">Elige la carpeta de tu grafo de Logseq para consultar sus tareas. La lectura no modifica tus notas.</p>
    {:else if folderChosen === null}
      <p role="status">Preparando la lectura de Logseq…</p>
    {:else}
      {#if !tasks.length}<p role="status">No hay tareas en Logseq.</p>{/if}
    {/if}
    {#if folderChosen && stale && latest}
      <p class="stale" role="status">La última nota diaria de esta carpeta es del {longDate(latest)}. Si has escrito después desde otro equipo, sincroniza la carpeta y pulsa Actualizar.</p>
    {/if}
    {#if skipped}
      <p role="status">No se han podido leer {skipped} notas por superar los límites de lectura. La lista puede estar incompleta.</p>
    {/if}
    {#if changed}<p role="status">El contenido de Logseq ha cambiado desde la última lectura.</p>{/if}
    {#if folderChosen}
    <nav class="states" aria-label="Estado de las tareas">
      {#each (['pending', 'waiting', 'resolved'] as const) as state}
        <button type="button" aria-pressed={taskFilter === state} onclick={() => (taskFilter = state)}>{labels[state]} <span>{totals[state]}</span></button>
      {/each}
    </nav>
    <div class="task-controls">
      <label>Buscar <input type="search" bind:value={taskSearch} placeholder="Buscar tareas o páginas" /></label>
      <label>Agrupar por <select bind:value={groupBy}><option value="page">Página</option><option value="date">Fecha</option></select></label>
    </div>
    {#each taskGroups as [group, items] (group)}
      <h2 class="task-group">{groupBy === 'date' && group !== 'Sin fecha' ? longDate(group) : group}</h2>
      {#each items as task (task.page + ':' + task.line)}
        <article class="task">
          <p>{cleanTaskText(task.text)}</p>
          <p class="account">{details(task)}</p>
        </article>
      {/each}
    {:else}
      {#if !loading && !error && tasks.length}<p class="empty">No hay tareas en este estado que coincidan con la búsqueda.</p>{/if}
    {/each}
    {/if}
  </section>
</main>

<style>
  section[aria-busy], details { margin-top: 20px; }
  summary { cursor: pointer; color: var(--muted); }
  .task { margin-top: 10px; padding: 14px 18px; border-radius: var(--r-2); background: var(--surface); box-shadow: var(--edge); }
  .task .account { margin-top: 6px; }
  .task-controls { display: flex; flex-wrap: wrap; gap: 12px; }
  .task-controls label { display: grid; gap: 4px; }
  .stale { margin-top: 12px; padding: 10px 14px; border-radius: var(--r-2); background: var(--neutral-wash); }
  .task-group { margin-top: 20px; font-size: 16px; }
  .work-inbox { box-sizing: border-box; width: 100%; max-width: 1120px; margin: 0 auto; padding: 34px clamp(16px, 4vw, 40px) 48px; font-weight: 500; }
  header, .detail-heading, .thread-top { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; }
  h1 { margin: 2px 0 0; font-size: 28px; font-weight: 800; letter-spacing: -.01em; color: var(--text-strong); }
  h2 { margin: 2px 0 0; font-size: 20px; font-weight: 700; color: var(--text-strong); }
  p { margin: 0; overflow-wrap: anywhere; }
  header p { margin-top: 4px; color: var(--muted); font-size: 14px; }
  header .eyebrow, .eyebrow { margin: 0; color: var(--muted); font-size: 13px; }
  .states { display: flex; width: fit-content; max-width: 100%; gap: 2px; margin: 22px 0 16px; padding: 3px; border-radius: 12px; background: var(--neutral-wash); }
  .states button { min-height: 34px; padding: 5px 14px; border: 0; border-radius: 9px; background: none; color: var(--muted); font-size: 13.5px; font-weight: 600; cursor: pointer; transition: background-color var(--t-2), color var(--t-1); }
  .states button:hover { color: var(--text-strong); }
  .states button[aria-pressed='true'] { background: var(--surface); color: var(--text-strong); box-shadow: var(--edge), var(--lift-1); }
  .states span { margin-inline-start: 4px; color: var(--muted); font-weight: 500; }
  .layout { display: grid; grid-template-columns: minmax(230px, .75fr) minmax(0, 1.5fr); gap: 22px; align-items: start; }
  .thread-list { display: grid; gap: 2px; min-width: 0; }
  .thread { display: grid; width: 100%; gap: 3px; padding: 12px 14px; border: 0; border-radius: 14px; text-align: left; color: inherit; background: transparent; cursor: pointer; transition: background-color var(--t-1); }
  .thread:hover { background: var(--neutral-wash); }
  .thread.selected { background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .thread-top { align-items: center; }
  .thread-top strong { color: var(--text-strong); font-weight: 600; }
  .priority { font-size: 12.5px; color: var(--muted); white-space: nowrap; }
  .priority-high { color: var(--red); font-weight: 700; }
  .account, .thread .reason, .local-note, .priority-help, .empty { color: var(--muted); font-size: 13px; }
  .detail { display: grid; gap: 14px; min-width: 0; padding: 22px 24px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-2); }
  .detail.empty { background: none; box-shadow: none; }
  .detail-heading label { display: grid; gap: 4px; font-size: 12.5px; color: var(--muted); }
  .priority-help { margin-top: -8px; }
  .detail strong { color: var(--text-strong); font-weight: 600; }
  .proposal, .review, .untrusted { padding: 10px 14px; border-radius: var(--r-2); background: var(--warning-wash); color: var(--text-strong); font-size: 14px; }
  .untrusted { background: var(--error-wash); }
  .quote-link { width: fit-content; max-width: 100%; color: var(--blue); font-size: 14px; overflow-wrap: anywhere; text-underline-offset: 3px; }
  .messages { display: grid; gap: 8px; }
  .message { scroll-margin-top: 20px; padding: 12px 14px; border-radius: 14px; background: var(--bg-dark); }
  .message p { margin-top: 3px; white-space: pre-wrap; }
  .message:target { box-shadow: 0 0 0 2px var(--blue); }
  .draft-label { margin-bottom: -8px; font-size: 13px; color: var(--soft); }
  textarea { width: 100%; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; }
  .actions [aria-pressed='true'] { border-color: var(--blue); color: var(--text-strong); }
  .actions .discard { margin-left: auto; }
  @media (max-width: 600px) {
    .work-inbox { padding: 18px 12px 32px; }
    header { display: block; }
    .states { overflow-x: auto; }
    .states button { flex: 1 0 auto; }
    .layout { grid-template-columns: minmax(0, 1fr); }
    .thread-list { max-height: 34vh; overflow-y: auto; }
    .detail { padding: 16px; }
    .detail-heading { display: block; }
    .detail-heading label { display: flex; align-items: center; gap: 10px; margin-top: 8px; }
    .actions .discard { margin-left: 0; }
  }
</style>
