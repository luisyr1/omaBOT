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

<h3>Rutinas</h3>
{#if store.connected && !canToggle}<p>Este servicio de omaBOT no permite activar ni desactivar rutinas desde el panel.</p>{/if}
{#if error}<p role="alert">{error}</p>{/if}
{#if rows === null}<p>Sin datos de rutinas.</p>
{:else if !rows.length}<p>No hay rutinas para este bot.</p>
{:else}
  <ul>
    {#each rows as routine (routine.id)}
      <li>
        <div><strong>{routine.name}</strong><span>{schedule(routine)}</span></div>
        {#if canToggle}
          <button type="button" role="switch" aria-checked={routine.enabled} aria-label={routine.name}
            disabled={pending !== null} onclick={() => toggle(routine)}>{routine.enabled ? 'Activa' : 'Inactiva'}</button>
        {:else}
          <span>{routine.enabled ? 'Activa' : 'Inactiva'}</span>
        {/if}
      </li>
    {/each}
  </ul>
{/if}
<button type="button" onclick={openRoutines}>Abrir Rutinas</button>

<style>
  h3, p, ul { margin: 0; }
  ul { display: grid; gap: 8px; padding: 0; list-style: none; }
  li { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px; border-radius: 8px; background: var(--surface); }
  li div { min-width: 0; overflow-wrap: anywhere; }
  span { display: block; color: var(--muted); }
  button { min-width: 44px; min-height: 44px; color: var(--text-strong); background: var(--bg-dark); border: 1px solid var(--line); border-radius: 8px; }
  button:focus-visible { outline: 2px solid var(--text-strong); outline-offset: -2px; }
</style>
