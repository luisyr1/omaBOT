<script lang="ts">
  import { tick, untrack } from 'svelte';
  import RoutineEditor from './RoutineEditor.svelte';
  import { api, onDaemonEvent } from './api';
  import { describeSchedule, isRoutineVersionConflict, listNotice, nextRunText, routineDate, routineState, routineStatus, selectionNotice } from './routine-editor';
  import { createRoutineController, routineControllerState } from './routine-controller';
  import { lookFor } from './look';
  import Mascot from './Mascot.svelte';
  import { store } from './store.svelte';
  import { flipList } from './work-motion';
  import { untilText } from './usage';
  import './work-views.css';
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

  // Lo que falta para la próxima ejecución se pone al día cada medio minuto, sin mover nada.
  let now = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), 30_000);
    return () => clearInterval(timer);
  });
  let listEl = $state<HTMLElement | null>(null);
  const flip = flipList(() => listEl, { item: '.routine', key: (el) => el.dataset.routine });
  $effect.pre(() => { void visible; untrack(flip.before); });
  $effect(() => { void visible; untrack(flip.after); });
  const runTone = (status?: string) => status === 'ok' || status === 'silent' ? 'ok' : status === 'failed' || status === 'interrupted' ? 'bad' : status === 'running' ? 'on' : 'off';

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

<main class="routines wv">
  <header>
    <div><h1 bind:this={title} tabindex="-1">Rutinas</h1><p>Tareas que el equipo hace por su cuenta.</p></div>
    {#if !editor && !confirmation}
      <button class="btn primary" type="button" disabled={!store.connected || !store.bots.length || pending} onclick={() => edit()}>Nueva rutina</button>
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
    <section class="card confirm appear" aria-labelledby="routine-confirm-title">
      <h2 tabindex="-1" use:focus id="routine-confirm-title">{confirmation.action === 'delete' ? 'Borrar rutina' : 'Ejecutar ahora'}</h2>
      {#if confirmationBlocked}<p role={confirmationBlocked.role}>{confirmationBlocked.text}</p>
      {:else}
        <p>{confirmation.routine.name} · {confirmation.action === 'delete' ? 'Se borrará también su historial de ejecuciones.' : 'Se lanzará sin precomprobación, sin cambiar el horario.'}</p>
        <button class="btn {confirmation.action === 'delete' ? 'danger' : 'primary'}" type="button" disabled={pending || !store.connected} onclick={perform}>{confirmation.action === 'delete' ? 'Confirmar borrado' : 'Confirmar ejecución'}</button>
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
    {#if store.connected && rows === null && !list.error}
      <div class="skeleton" aria-hidden="true"><span></span><span></span><span></span></div>
    {/if}
    {#if visible && !visible.length}
      <div class="calm">
        <Mascot {...lookFor(store.botById(filter) ?? store.front)} state="idle" size={96} pad={10} />
        <strong>No hay rutinas para mostrar.</strong>
        <p>Una rutina es un encargo que se repite solo: un resumen cada mañana, una revisión cada lunes…</p>
      </div>
    {/if}
    {#if visible?.length}
      <ul class="routine-list" bind:this={listEl}>
        {#each visible as routine (routine.id)}
          {@const bot = store.botById(routine.bot_id)}
          {@const busy = pending || reconcilingIds.includes(routine.id)}
          <li class="card routine" class:off={!routine.enabled} class:open={historyId === routine.id} data-routine={routine.id}>
            <div class="what">
              <span class="face" aria-hidden="true">{#if bot}<Mascot {...lookFor(bot)} state={routine.enabled ? 'idle' : 'sleeping'} size={36} pad={1} still />{/if}</span>
              <div>
                <h2>{routine.name}</h2>
                <p class="when">{describeSchedule(routine)} · {bot?.name ?? 'Bot no disponible'}</p>
              </div>
              {#if canToggle}
                <button class="switch" type="button" role="switch" aria-label={`Activación de ${routine.name}`}
                  aria-checked={routine.enabled} disabled={busy} onclick={() => toggle(routine)}>
                  <span class="state">{routine.enabled ? 'Activa' : 'Inactiva'}</span>
                </button>
              {:else}<span class="state">{routine.enabled ? 'Activa' : 'Inactiva'}</span>{/if}
            </div>
            <dl>
              <div class="next"><dt>Próxima ejecución</dt>
                <dd>{#if routine.next_run_ms != null}<time title={routineDate(routine.next_run_ms)}>{nextRunText(routine.next_run_ms, now)}</time>
                  {#if routine.next_run_ms > now}<small>{untilText(routine.next_run_ms, now)}</small>{/if}
                {:else}Sin fecha programada{/if}</dd></div>
              <div><dt>Último resultado</dt><dd><span class="dot {runTone(routine.last_status)}" aria-hidden="true"></span>{routineStatus(routine.last_status)}{#if routine.last_run_ms != null}<small>{routineDate(routine.last_run_ms)}</small>{/if}</dd></div>
            </dl>
            <div class="actions">
              <button class="btn quiet" type="button" aria-label={`Ejecutar ahora ${routine.name}`} disabled={busy} onclick={() => ask(routine, 'run')}>Ejecutar ahora</button>
              <button class="btn quiet" type="button" aria-label={`Historial de ${routine.name}`} onclick={() => showHistory(routine.id)}>Historial</button>
              <button class="btn quiet" type="button" aria-label={`Editar ${routine.name}`} onclick={() => edit(routine)} disabled={busy}>Editar</button>
              <button class="btn quiet" type="button" aria-label={`Borrar ${routine.name}`} disabled={busy} onclick={() => ask(routine, 'delete')}>Borrar</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if history}
      <section class="card history appear" aria-labelledby="routine-history-title">
        <h2 bind:this={historyTitle} id="routine-history-title" tabindex="-1">Historial de {history.name}</h2>
        <button class="btn quiet" type="button" onclick={() => store.openTasks({ botId: history.bot_id })}>Abrir línea de tiempo del bot</button>
        {#if historyError}<p role="alert">{historyError}</p>
          <button class="btn" type="button" onclick={retryHistory}>Reintentar</button>
        {:else if !store.connected}<p role="status">Sin conexión; el historial no está disponible.</p>
        {:else if historyLoading || runs === null}<p role="status">Cargando ejecuciones…</p>
        {:else if !runs.length}<p>Todavía no hay ejecuciones.</p>
        {:else}
          <ol class="runs">
            {#each runs as run (run.id)}
              <li><span class="dot {runTone(run.status)}" aria-hidden="true"></span><strong>{routineStatus(run.status)}</strong> <span class="at">{routineDate(run.started_at_ms)}</span>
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
  .routines { min-width: 0; overflow: auto; padding: 34px clamp(.75rem, 3vw, 2rem) 48px; font-weight: 500; }
  .routines > :global(*) { max-width: 780px; margin-inline: auto; }
  header, .actions, dl { display: flex; flex-wrap: wrap; align-items: flex-start; }
  header { justify-content: space-between; gap: 12px; margin-bottom: 24px; }
  h1, h2, p { margin: 0; overflow-wrap: anywhere; }
  h1 { font-size: 28px; font-weight: 800; letter-spacing: -.01em; color: var(--text-strong); }
  h2 { font-size: 16.5px; font-weight: 700; color: var(--text-strong); }
  p, dt, small, .at { color: var(--muted); }
  header p { margin-top: 4px; font-size: 14px; }
  .routines > p { margin-bottom: 14px; }
  .routines > p[role='alert'], .confirm p[role='alert'] { padding: 10px 14px; border-radius: var(--r-2); background: var(--error-wash); color: var(--text-strong); }
  .filter { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; margin-bottom: 14px; font-size: 13.5px; color: var(--muted); }
  select { max-width: 100%; }
  .routine-list { display: grid; gap: 10px; list-style: none; padding: 0; }
  .card { min-width: 0; padding: 16px 18px; border: 0; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); transition: box-shadow var(--t-2), background-color var(--t-3); }
  .routine:hover, .routine.open { box-shadow: var(--edge), var(--lift-2); }
  .routine.off { background: var(--neutral-wash); box-shadow: none; }
  .what { display: grid; grid-template-columns: 40px minmax(0, 1fr) auto; align-items: center; gap: 14px; }
  .face { width: 40px; height: 38px; display: grid; place-items: center; transition: opacity var(--t-3); }
  .off .face { opacity: .55; }
  .when { margin-top: 2px; font-size: 14.5px; color: var(--soft); }
  .state { min-width: 3.6em; text-align: end; font-size: 13px; font-weight: 600; color: var(--muted); }
  dl { gap: 8px 36px; margin: 14px 0 10px 54px; }
  dt { font-size: 12.5px; }
  dd { margin: 1px 0 0; font-size: 14px; font-weight: 600; color: var(--text-strong); }
  .next { min-width: 13rem; }
  small { margin-inline-start: 7px; font-size: 12.5px; font-weight: 500; }
  .dot { display: inline-block; width: 7px; height: 7px; margin-inline-end: 7px; border-radius: 50%; background: var(--muted); vertical-align: 1px; }
  .dot.ok { background: var(--green); }
  .dot.bad { background: var(--red); }
  .dot.on { background: var(--blue); }
  .routine .actions { gap: 2px; margin-left: 40px; }
  .history { margin-top: 18px; }
  .history h2 { margin-bottom: 4px; }
  .history > .btn { margin-inline-start: -14px; }
  .confirm { display: grid; gap: 12px; justify-items: start; }
  .confirm section { justify-self: stretch; padding: 12px 14px; border-radius: var(--r-2); background: var(--bg-dark); }
  .runs { list-style: none; margin: 8px 0 0; padding: 0; overflow-wrap: anywhere; }
  .runs li { position: relative; padding: 0 0 16px 20px; }
  .runs li::before { content: ''; position: absolute; left: 3px; top: 18px; bottom: 0; width: 1px; background: var(--line); }
  .runs li:last-child::before { display: none; }
  .runs .dot { position: absolute; left: 0; top: 8px; margin: 0; }
  .runs strong { color: var(--text-strong); font-weight: 600; }
  .runs .at { font-size: 13px; }
  .runs p { margin-top: 3px; font-size: 14px; }
  .report { white-space: pre-wrap; color: var(--soft); }
  @media (max-width: 600px) {
    dl { margin-left: 0; }
    .routine .actions { margin-left: -14px; }
    .what { gap: 10px; }
    .switch .state { position: absolute; width: 1px; height: 1px; min-width: 0; overflow: hidden; clip: rect(0, 0, 0, 0); }
  }
</style>
