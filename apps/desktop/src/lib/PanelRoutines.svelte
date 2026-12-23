<script lang="ts">
  import { api, onDaemonEvent } from './api';
  import { store } from './store.svelte';
  import type { Routine } from './types';

  let { botId }: { botId: string } = $props();
  let rows = $state<Routine[] | null>(null);
  let pending = $state<string | null>(null);
  let error = $state('');
  const canToggle = $derived(store.connected && !!store.connection.capabilities?.includes('set_routine_enabled'));

  $effect(() => {
    const bot = botId;
    rows = null;
    if (!store.connected) return;
    let active = true;
    let revision = 0;
    let off: (() => void) | undefined;
    function reload() {
      const request = ++revision;
      void api.listRoutines(bot).then((items) => {
        if (active && request === revision) rows = items.filter((r) => r.bot_id === bot);
      }).catch(() => {
        if (active && request === revision) rows = null;
      });
    }
    void onDaemonEvent((event) => {
      if (!active) return;
      if ((event.type === 'routine_changed' && event.routine.bot_id === bot)
        || event.type === 'routine_deleted') reload();
    }).then((unlisten) => {
      if (!active) unlisten();
      else { off = unlisten; reload(); }
    }).catch(() => { if (active) reload(); });
    return () => { active = false; off?.(); };
  });

  const date = (ms: number) => new Date(ms).toLocaleString('es-ES', { dateStyle: 'medium', timeStyle: 'short' });
  function schedule(r: Routine) {
    if (r.next_run_ms != null) return date(r.next_run_ms);
    if (r.trigger?.kind === 'cron') return `${r.trigger.expr} · ${r.trigger.tz ?? 'hora local'}`;
    if (r.trigger?.kind === 'once') return date(r.trigger.at_ms);
    if (r.trigger?.kind === 'event') return 'Al recibir un evento';
    return 'Sin datos de horario';
  }

  function openRoutines() {
    store.view = { kind: 'routines', botId };
  }

  async function toggle(routine: Routine) {
    if (!canToggle || pending !== null) return;
    pending = routine.id;
    error = '';
    try {
      await api.setRoutineEnabled(routine.id, !routine.enabled);
      // La lista se actualiza con routine_changed, también cuando edita otro cliente.
    } catch (e) {
      error = `No se pudo cambiar la rutina: ${e}`;
    } finally {
      pending = null;
    }
  }
</script>

<div class="head">
  <h3>Rutinas</h3>
  <button type="button" class="open" onclick={openRoutines}>Abrir Rutinas</button>
</div>
{#if store.connected && !canToggle}<p>Este servicio de omaBOT no permite activar ni desactivar rutinas desde el panel.</p>{/if}
{#if error}<p role="alert">{error}</p>{/if}
{#if rows === null}<p class="none">Sin datos de rutinas.</p>
{:else if !rows.length}
  <div class="blank">
    <p>No hay rutinas para este bot.</p>
    <span>Una rutina le encarga algo a su hora, sin que tengas que pedirlo.</span>
  </div>
{:else}
  <ul>
    {#each rows as routine (routine.id)}
      <li>
        <div><strong>{routine.name}</strong><span>{schedule(routine)}</span></div>
        {#if canToggle}
          <button type="button" class="switch" role="switch" aria-checked={routine.enabled} aria-label={routine.name}
            disabled={pending !== null} onclick={() => toggle(routine)}>{routine.enabled ? 'Activa' : 'Inactiva'}</button>
        {:else}
          <span>{routine.enabled ? 'Activa' : 'Inactiva'}</span>
        {/if}
      </li>
    {/each}
  </ul>
{/if}
<style>
  h3, p, ul { margin: 0; }
  .head { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-block-start: 8px; }
  h3 { font-family: var(--sans); font-size: 13px; font-weight: 800; color: var(--soft); }
  .open { min-height: 32px; margin-inline-end: -8px; padding: 0 8px; border: 0; border-radius: 9px; background: transparent; color: var(--blue); font-size: 13px; font-weight: 800; cursor: pointer; transition: background-color var(--t-1); }
  .open:hover { background: var(--neutral-wash); }
  ul, .blank { padding: 0 14px; border-radius: var(--r-2); background: var(--surface); box-shadow: var(--lift-1), var(--edge); }
  ul { list-style: none; }
  li { display: flex; align-items: center; justify-content: space-between; gap: 10px; min-height: 56px; padding: 8px 0; }
  li + li { border-block-start: 1px solid var(--line); }
  li div { min-width: 0; overflow-wrap: anywhere; }
  strong { color: var(--text-strong); font-weight: 700; }
  span { display: block; color: var(--muted); font-size: 12.5px; }
  .none { color: var(--muted); }
  .blank { padding-block: 14px; }
  .blank p { color: var(--text-strong); font-weight: 700; }
  button:focus-visible { outline: 2px solid var(--text-strong); outline-offset: -2px; }
</style>
