<script lang="ts">
  import { untrack } from 'svelte';
  import { describeSchedule, isRoutineVersionConflict, plainCron, previewNext, readSchedule, routineDate, selectionNotice, triggerFor } from './routine-editor';
  import type { RoutineDraft } from './routine-controller';
  import type { RoutineState } from './routine-editor';
  import type { Bot, Routine } from './types';
  import './work-views.css';

  let { bots, draft = $bindable(), routine, currentRoutine, versionConflict, connected, current, save, cancel }: {
    bots: Bot[];
    draft: RoutineDraft;
    routine?: Routine;
    currentRoutine?: Routine;
    versionConflict: boolean;
    connected: boolean;
    current: RoutineState;
    save: (overwrite: boolean) => Promise<void>;
    cancel: () => void;
  } = $props();
  const initialSchedule = untrack(() => JSON.stringify(readSchedule(routine)));
  const schedule = $derived(draft.schedule);
  let pending = $state(false);
  let error = $state('');
  const blocked = $derived(selectionNotice(current, 'vuelve a abrirla para editar la versión actual'));
  const unchanged = $derived(!!routine && JSON.stringify(schedule) === initialSchedule);
  const trigger = $derived(unchanged && routine ? routine.trigger : triggerFor(schedule, routine?.trigger));
  /** El horario elegido, en una frase, mientras se edita. */
  const spoken = $derived(schedule.mode === 'advanced' ? plainCron(schedule.cron, schedule.zone.trim() || undefined)
    : trigger.kind === 'cron' && schedule.time ? describeSchedule({ trigger } as Routine) : undefined);
  const estimate = $derived(!unchanged && routine?.enabled !== false ? previewNext(schedule, Date.now()) : undefined);
  const valid = $derived(!!bots.find((bot) => bot.id === draft.botId) && !!draft.name.trim() && !!draft.instruction.trim()
    && (schedule.mode === 'advanced' ? !!schedule.cron.trim() : schedule.mode === 'keep'
      || schedule.mode === 'hours' || !!schedule.time));

  async function saveDraft(overwrite = false) {
    if (pending || !valid || !connected || (overwrite
      ? !versionConflict || !currentRoutine || current !== 'changed' : !!blocked)) return;
    error = '';
    pending = true;
    try {
      await save(overwrite);
    } catch (reason) {
      error = isRoutineVersionConflict(reason)
        ? 'La rutina cambió mientras tanto. Tu borrador sigue aquí; revisa la versión actual antes de decidir.'
        : `No se pudo guardar la rutina. ${String(reason)}`;
    } finally { pending = false; }
  }
  function submit(event: SubmitEvent) {
    event.preventDefault();
    void saveDraft();
  }
</script>

<form class="wv" aria-label={routine ? 'Editar rutina' : 'Nueva rutina'} onsubmit={submit}>
  <h2 tabindex="-1" use:focus>{routine ? 'Editar rutina' : 'Nueva rutina'}</h2>
  <fieldset disabled={pending}>
    <label>Nombre <input bind:value={draft.name} maxlength="80" required /></label>
    <label>Bot <select bind:value={draft.botId} disabled={!!routine} required>
      <option value="">Elige un bot</option>
      {#each bots as bot (bot.id)}<option value={bot.id}>{bot.name}</option>{/each}
    </select></label>
    <label>Instrucción <textarea bind:value={draft.instruction} maxlength="4000" rows="4" required></textarea></label>
    <div class="schedule">
    <label>Horario <select bind:value={schedule.mode}>
      {#if routine && routine.trigger.kind !== 'cron'}<option value="keep">Conservar el disparador actual</option>{/if}
      <option value="daily">Cada día</option>
      <option value="workdays">Días laborables</option>
      <option value="weekly">Cada semana</option>
      <option value="hours">Cada N horas</option>
      <option value="advanced">Cron avanzado</option>
    </select></label>
    {#if schedule.mode === 'daily' || schedule.mode === 'workdays' || schedule.mode === 'weekly'}
      <label>Hora <input type="time" bind:value={schedule.time} required /></label>
    {/if}
    {#if schedule.mode === 'weekly'}
      <label>Día <select bind:value={schedule.weekday}>
        {#each ['Lunes', 'Martes', 'Miércoles', 'Jueves', 'Viernes', 'Sábado', 'Domingo'] as day, index}
          <option value={(index + 1) % 7}>{day}</option>
        {/each}
      </select></label>
    {:else if schedule.mode === 'hours'}
      <label>Intervalo <select bind:value={schedule.hours}>
        {#each [1, 2, 3, 4, 6, 8, 12] as hours}<option value={hours}>{hours === 1 ? '1 hora' : `${hours} horas`}</option>{/each}
      </select></label>
    {:else if schedule.mode === 'advanced'}
      <label>Expresión cron <input placeholder="0 9 * * 1-5" bind:value={schedule.cron} required /></label>
      <label>Zona horaria IANA (opcional) <input placeholder="Europe/Madrid" bind:value={schedule.zone} /></label>
      <p>Usa cinco campos: minuto, hora, día del mes, mes y día de la semana.</p>
    {/if}
    </div>
    <p class="preview" aria-live="polite">
      {#if spoken}<strong>{spoken}</strong>{/if}
      {#if routine?.enabled === false}Sin próxima ejecución: rutina inactiva.
      {:else if unchanged && routine?.next_run_ms != null}Próxima ejecución programada: {routineDate(routine.next_run_ms)}.
      {:else if estimate !== undefined}Próxima ejecución estimada: {routineDate(estimate)} (hora local).
      {:else if trigger.kind === 'event'}Sin fecha fija: se ejecuta al recibir el evento.
      {:else}El daemon confirma la próxima ejecución al guardar.{/if}
    </p>
  </fieldset>
  {#if blocked}<p role={blocked.role}>{versionConflict && currentRoutine && current === 'changed'
    ? 'La rutina cambió. Revisa la versión actual y decide si quieres guardar tu borrador sobre ella.'
    : blocked.text}</p>{/if}
  {#if versionConflict && currentRoutine}
    <section aria-label="Versión actual de la rutina">
      <h3>Versión actual: {currentRoutine.name}</h3>
      <p>{describeSchedule(currentRoutine)}</p>
      <p>{currentRoutine.instruction}</p>
    </section>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <div class="actions">
    <button class="btn primary" type="submit" disabled={!valid || pending || !connected || !!blocked}>{pending ? 'Guardando…' : 'Guardar rutina'}</button>
    {#if versionConflict && currentRoutine}
      <button class="btn" type="button" disabled={!valid || pending || !connected || current !== 'changed'}
        onclick={() => saveDraft(true)}>Guardar mi borrador sobre esta versión</button>
    {/if}
    <button class="btn quiet" type="button" disabled={pending} onclick={cancel}>Cancelar</button>
  </div>
</form>

<script lang="ts" module>
  function focus(element: HTMLElement) { element.focus(); }
</script>

<style>
  form { padding: 22px 24px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-2); font-weight: 500; }
  h2 { margin: 0 0 16px; font-size: 20px; color: var(--text-strong); }
  fieldset { display: grid; gap: 16px; border: 0; padding: 0; margin: 0 0 18px; min-width: 0; }
  label { display: grid; gap: 6px; min-width: 0; font-size: 13.5px; font-weight: 600; color: var(--soft); }
  .schedule { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr)); gap: 12px; }
  .schedule p { grid-column: 1 / -1; font-size: 13px; }
  p { color: var(--muted); margin: 0; overflow-wrap: anywhere; }
  .preview { padding: 12px 14px; border-radius: var(--r-2); background: var(--neutral-wash); font-size: 14px; }
  .preview strong { display: block; color: var(--text-strong); font-size: 15px; font-weight: 600; }
  p[role='alert'] { margin-bottom: 12px; padding: 10px 14px; border-radius: var(--r-2); background: var(--error-wash); color: var(--text-strong); }
  section { display: grid; gap: .35rem; margin-bottom: 12px; padding: 12px 14px; border-radius: var(--r-2); background: var(--bg-dark); }
  section h3, section p { margin: 0; }
  .actions { display: flex; flex-wrap: wrap; gap: .5rem; }
</style>
