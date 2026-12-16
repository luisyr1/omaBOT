<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';

  interface Props {
    target: { kind: 'task' | 'bot'; id: string };
    botId?: string | null;
  }
  let { target, botId }: Props = $props();
  let opening = $state(false);
  let error = $state('');

  async function takeControl() {
    if (!botId || opening || !store.connected) return;
    opening = true;
    error = '';
    try {
      await api.openTerminal(botId, undefined, target.kind === 'task' ? target.id : undefined);
    } catch (e) {
      error = String(e);
    } finally {
      opening = false;
    }
  }
</script>

<div class="terminal" role="region" aria-label="Terminal en solo lectura">
  <div class="terminal-bar">
    <strong>Solo lectura</strong>
    <button class="btn" disabled={!botId || !store.connected || opening} onclick={takeControl}>Tomar el control</button>
  </div>
  <p>Órdenes y resultados que comunica el motor. Para escribir, toma la sesión del bot en una terminal externa.</p>
  {#if !botId}<p>Esta tarea no tiene bot asignado.</p>{/if}
  {#if error}<p role="alert">No se pudo abrir la terminal: {error}</p>{/if}
  {#await import('./ActivityPanel.svelte') then { default: ActivityPanel }}
    <ActivityPanel {target} commandsOnly />
  {:catch}
    <p role="alert">No se pudo cargar la salida de terminal.</p>
  {/await}
</div>

<style>
  .terminal { display: flex; flex-direction: column; flex: 1; min-height: 0; gap: 8px; }
  .terminal-bar { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  strong { color: var(--soft); font-size: 13px; }
  p { color: var(--muted); margin: 0; font-size: 13px; }
  p[role='alert'] { color: var(--red); }
</style>
