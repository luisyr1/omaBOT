<script lang="ts">
  import { tick } from 'svelte';
  import RoutineEditor from './RoutineEditor.svelte';
  import { api, onDaemonEvent } from './api';
  import { describeSchedule, isRoutineVersionConflict, listNotice, routineDate, routineState, routineStatus, selectionNotice } from './routine-editor';
  import { createRoutineController, routineControllerState } from './routine-controller';
  import { store } from './store.svelte';
  import type { Routine, RoutineRun } from './types';

  let { botId, routineId }: { botId?: string; routineId?: string } = $props();
  const list = $state(routineControllerState());
  const controller = createRoutineController(list, api, () => ({
    connected: store.connected, capabilities: store.connection.capabilities,
  }));
  const { rows, editor, confirmation, pendingIds: reconcilingIds, conflict: versionConflict } = $derived(list);
  let filter = $state('');
  let historyId = $state<string>();
  let runs = $state<RoutineRun[] | null>(null);
  let historyError = $state('');
  let historyLoading = $state(false);
  let runRevision = $state(0);
  let live = $state(false);
  let pending = $state(false);
  let notice = $state('');
  let error = $state('');
  let title = $state<HTMLHeadingElement>();
  let historyTitle = $state<HTMLHeadingElement>();
  let returnTo: HTMLElement | null = null;
  const canToggle = $derived(!!store.connection.capabilities?.includes('set_routine_enabled'));
  const visible = $derived(rows?.filter((row) => (!filter || row.bot_id === filter)));
  // Sin lista (corte o relectura), el historial sigue a la vista con la última rutina conocida.
  let lastHistory: Routine | undefined;
  const history = $derived.by(() => {
    const found = rows?.find((row) => row.id === historyId);
    if (found) return (lastHistory = found);
    return rows === null && lastHistory?.id === historyId ? lastHistory : undefined;
  });
  const conflictRoutine = $derived(controller.conflictRoutine());
  const reload = $derived(listNotice(list, store.connected));
  const confirmationBlocked = $derived(confirmation &&
    selectionNotice(routineState(confirmation, list), 'vuelve a confirmar desde la lista'));

  $effect(() => { filter = botId ?? ''; runs = null; historyId = routineId; });
  $effect(() => { title?.focus(); });
  // Se observa el objeto de conexión, no el booleano derivado: un corte y una reconexión
  // sin render intermedio dejan `connected` en true, pero cambian el objeto y deben invalidar.
  $effect(() => {
    if (store.connection.state !== 'connected') return;
    let active = true;
    let off: (() => void) | undefined;
    void onDaemonEvent((event) => {
      if (!active) return;
      void controller.onEvent(event);
      if (event.type === 'routine_run' && event.run.routine_id === historyId) runRevision++;
    }).then((unlisten) => {
      if (!active) unlisten();
      else { off = unlisten; void controller.refresh(); live = true; }
    }).catch(() => {
      if (active) { void controller.refresh(); live = true; }
    });
    return () => { active = false; live = false; off?.(); controller.disconnect(); };
  });
  $effect(() => {
    void runRevision;
    const id = historyId;
    if (!id) { runs = null; historyLoading = false; historyError = ''; return; }
    if (store.connection.state !== 'connected') { runs = null; historyLoading = false; historyError = ''; return; }
    // Una sola lectura por conexión: se espera a escuchar eventos para no perder ejecuciones.
    if (!live) { runs = null; historyError = ''; historyLoading = true; return; }
    let active = true;
    runs = null;
    historyError = '';
    historyLoading = true;
    void api.listRoutineRuns(id).then((items) => {
      if (active) { runs = items; historyLoading = false; }
    }).catch((reason) => {
      if (active) { historyError = `No se pudo leer el historial. ${String(reason)}`; historyLoading = false; }
    });
    return () => { active = false; };
  });

  function rememberFocus() { returnTo = document.activeElement as HTMLElement | null; }
  async function restoreFocus() {
    await tick();
    (returnTo?.isConnected ? returnTo : title)?.focus();
    returnTo = null;
  }
  function edit(routine?: Routine) {
    if (controller.edit(routine, filter || store.bots[0]?.id)) rememberFocus();
  }
  function closeEditor() { controller.closeEditor(); void restoreFocus(); }
  async function save(overwrite: boolean) {
    await controller.save(overwrite);
    void controller.refresh();
    notice = 'Rutina guardada.';
    closeEditor();
  }
  function ask(routine: Routine, action: 'run' | 'delete') {
    if (!controller.ask(routine, action)) return;
    rememberFocus();
    error = '';
  }
  function closeConfirmation() { controller.closeConfirmation(); error = ''; void restoreFocus(); }
  async function perform() {
    if (pending) return;
    pending = true;
    error = '';
    try {
      const result = await controller.perform();
      if (!result) return;
      if (result.action === 'delete') {
        if (historyId === result.id) { historyId = undefined; runs = null; }
        notice = 'Rutina borrada.';
      } else {
        notice = `Ejecución manual: ${routineStatus(result.run.status)}.`;
        runRevision++;
      }
      void controller.refresh();
      closeConfirmation();
    } catch (reason) {
      if (isRoutineVersionConflict(reason)) {
        error = 'La rutina cambió mientras tanto. No se ha ejecutado ni borrado; revisa la versión actual antes de decidir.';
      } else error = `No se pudo completar la acción. ${String(reason)}`;
    }
    finally { pending = false; }
  }
  async function toggle(routine: Routine) {
    if (!store.connected || !canToggle || pending || reconcilingIds.includes(routine.id)) return;
    pending = true;
    error = '';
    try { await api.setRoutineEnabled(routine.id, !routine.enabled); void controller.refresh(); }
    catch (reason) { error = `No se pudo cambiar el estado. ${String(reason)}`; }
    finally { pending = false; }
  }
  async function showHistory(id: string) {
    // Con la misma rutina y una lectura fallida, Historial reintenta; si está en curso, solo enfoca.
    if (historyId === id && historyError) return retryHistory();
    if (historyId !== id) { runs = null; historyId = id; }
    await tick();
    document.getElementById('routine-history-title')?.focus();
  }
  async function retryHistory() {
    historyError = '';
    runs = null;
    runRevision++;
    await tick();
    historyTitle?.focus();
  }
</script>

<main class="routines">
  <header>
    <div><h1 bind:this={title} tabindex="-1">Rutinas</h1><p>Tareas que el equipo hace por su cuenta.</p></div>
    {#if !editor && !confirmation}
      <button class="btn" type="button" disabled={!store.connected || !store.bots.length || pending} onclick={() => edit()}>Nueva rutina</button>
    {/if}
  </header>
  {#if !store.connected}<p role="status">Sin conexión con el servicio de omaBOT.</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if reload}
    <p role={reload.role}>{reload.text}
      {#if reload.action}<button type="button" class="btn" onclick={controller.refresh}>{reload.action}</button>{/if}
    </p>
  {/if}

  {#if editor}
    <RoutineEditor bots={store.bots} bind:draft={editor.draft} routine={editor.routine}
      currentRoutine={conflictRoutine} {versionConflict} connected={store.connected} current={routineState(editor, list)} {save} cancel={closeEditor} />
  {:else if confirmation}
    <section class="card" aria-labelledby="routine-confirm-title">
      <h2 tabindex="-1" use:focus id="routine-confirm-title">{confirmation.action === 'delete' ? 'Borrar rutina' : 'Ejecutar ahora'}</h2>
      {#if confirmationBlocked}<p role={confirmationBlocked.role}>{confirmationBlocked.text}</p>
      {:else}
        <p>{confirmation.routine.name} · {confirmation.action === 'delete' ? 'Se borrará también su historial de ejecuciones.' : 'Se lanzará sin precomprobación, sin cambiar el horario.'}</p>
        <button class="btn" type="button" disabled={pending || !store.connected} onclick={perform}>{confirmation.action === 'delete' ? 'Confirmar borrado' : 'Confirmar ejecución'}</button>
      {/if}
      {#if error}<p role="alert">{error}</p>{/if}
      {#if versionConflict && conflictRoutine}
        <section aria-label="Versión actual de la rutina">
          <h3>Versión actual: {conflictRoutine.name}</h3>
          <p>{store.botById(conflictRoutine.bot_id)?.name ?? 'Bot no disponible'} · {describeSchedule(conflictRoutine)}</p>
          <p>{conflictRoutine.instruction}</p>
        </section>
      {/if}
      <button class="btn" type="button" disabled={pending} onclick={closeConfirmation}>Cancelar</button>
    </section>
  {:else}
    <label class="filter">Filtrar por bot <select bind:value={filter}>
      <option value="">Todos los bots</option>
      {#each store.bots as bot (bot.id)}<option value={bot.id}>{bot.name}</option>{/each}
    </select></label>
    {#if store.connected && !canToggle}<p>Este servicio de omaBOT no permite cambiar el estado con el interruptor.</p>{/if}
    {#if visible && !visible.length}<p>No hay rutinas para mostrar.</p>{/if}
    {#if visible?.length}
      <ul class="routine-list">
        {#each visible as routine (routine.id)}
          <li class="card">
            <h2>{routine.name}</h2>
            <p>{store.botById(routine.bot_id)?.name ?? 'Bot no disponible'} · {describeSchedule(routine)}</p>
            <dl>
              <div><dt>Estado</dt><dd>{routine.enabled ? 'Activa' : 'Inactiva'}</dd></div>
              <div><dt>Próxima ejecución</dt><dd>{routine.next_run_ms != null ? routineDate(routine.next_run_ms) : 'Sin fecha programada'}</dd></div>
              <div><dt>Último resultado</dt><dd>{routineStatus(routine.last_status)}{routine.last_run_ms != null ? ` · ${routineDate(routine.last_run_ms)}` : ''}</dd></div>
            </dl>
            <div class="actions">
              <button class="btn" type="button" aria-label={`Editar ${routine.name}`} onclick={() => edit(routine)} disabled={pending || reconcilingIds.includes(routine.id)}>Editar</button>
              {#if canToggle}<button class="btn" type="button" role="switch" aria-label={`Activación de ${routine.name}`}
                aria-checked={routine.enabled} disabled={pending || reconcilingIds.includes(routine.id)} onclick={() => toggle(routine)}>{routine.enabled ? 'Desactivar' : 'Activar'}</button>{/if}
              <button class="btn" type="button" aria-label={`Ejecutar ahora ${routine.name}`} disabled={pending || reconcilingIds.includes(routine.id)} onclick={() => ask(routine, 'run')}>Ejecutar ahora</button>
              <button class="btn" type="button" aria-label={`Borrar ${routine.name}`} disabled={pending || reconcilingIds.includes(routine.id)} onclick={() => ask(routine, 'delete')}>Borrar</button>
              <button class="btn" type="button" aria-label={`Historial de ${routine.name}`} onclick={() => showHistory(routine.id)}>Historial</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if history}
      <section class="card" aria-labelledby="routine-history-title">
        <h2 bind:this={historyTitle} id="routine-history-title" tabindex="-1">Historial de {history.name}</h2>
        <button class="btn" type="button" onclick={() => store.openTasks({ botId: history.bot_id })}>Abrir línea de tiempo del bot</button>
        {#if historyError}<p role="alert">{historyError}</p>
          <button class="btn" type="button" onclick={retryHistory}>Reintentar</button>
        {:else if !store.connected}<p role="status">Sin conexión; el historial no está disponible.</p>
        {:else if historyLoading || runs === null}<p role="status">Cargando ejecuciones…</p>
        {:else if !runs.length}<p>Todavía no hay ejecuciones.</p>
        {:else}
          <ol>
            {#each runs as run (run.id)}
              <li><strong>{routineStatus(run.status)}</strong> · {routineDate(run.started_at_ms)}
                {#if run.note}<p>{run.note}</p>{/if}
                {#if run.report}<p class="report">{run.report}</p>{/if}
              </li>
            {/each}
          </ol>
        {/if}
      </section>
    {/if}
  {/if}
</main>

<script lang="ts" module>
  function focus(element: HTMLElement) { element.focus(); }
</script>

<style>
  .routines { min-width: 0; overflow: auto; padding: clamp(.75rem, 3vw, 2rem); }
  .routines > * { max-width: 60rem; margin-inline: auto; }
  header, .actions, dl { display: flex; flex-wrap: wrap; align-items: start; gap: .75rem; }
  header { justify-content: space-between; margin-bottom: 1.25rem; }
  h1, h2, p { margin: 0 0 .4rem; overflow-wrap: anywhere; }
  h2 { font-size: 1.15rem; }
  p, dt { color: var(--muted); }
  .filter { display: flex; align-items: baseline; flex-wrap: wrap; gap: .5rem; }
  select { font: inherit; max-width: 100%; color: var(--text-strong); background: var(--bg-dark); border: 1px solid var(--line); padding: .5rem; border-radius: 6px; }
  .routine-list { display: grid; gap: .8rem; list-style: none; padding: 0; }
  .card { padding: 1rem; border: 1px solid var(--line); border-radius: 12px; background: var(--surface); }
  dd { margin: 0; color: var(--text-strong); }
  ol { padding-inline-start: 1.25rem; overflow-wrap: anywhere; }
  ol li { margin-block: .75rem; }
  .report { white-space: pre-wrap; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  :is(button, select):focus-visible { outline: 2px solid var(--text-strong); outline-offset: 2px; }
</style>
