<!--
  Bandeja de trabajo (#1777): lo que publica cada bot y, si se quiere, una carpeta de Logseq (#1769).
  Sin listas de bots se ve solo la de la carpeta, sin pestañas.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api, onDaemonEvent } from './api';
  import { store } from './store.svelte';
  import PublishedWorkView from './PublishedWorkView.svelte';
  import WorkInboxView from './WorkInboxView.svelte';
  import { PublishedWorkLoader, type PublishedInbox, type PublishedSource } from './published-work';

  let sources = $state<PublishedSource[]>([]);
  let inboxes = $state<Record<string, PublishedInbox>>({});
  /** Sin elegir: la primera lista de un bot, que es lo que alguien ha pedido ver aquí. */
  let chosen = $state<string | null>(null);
  let failed = $state(false);
  const selected = $derived(chosen && (chosen === 'folder' || sources.some((source) => source.bot_id === chosen)) ? chosen : sources[0]?.bot_id ?? 'folder');
  const loader = new PublishedWorkLoader(api.listPublishedWork, api.getPublishedWork, (next, data, error) => {
    // Un fallo no vacía lo que ya se ve: se conserva y se avisa.
    failed = error;
    if (error) return;
    sources = next.filter((source) => data[source.bot_id]);
    inboxes = data;
  });
  $effect(() => { loader.setConnected(store.connected); });
  onMount(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void onDaemonEvent((event) => { 
      if (event.type === 'work_inbox_updated') loader.updated(event.bot_id, event.revision);
      else if (event.type === 'bot_deleted') {
        sources = sources.filter((source) => source.bot_id !== event.bot_id);
        loader.removed(event.bot_id);
      }
    }).then((unlisten) => {
      if (disposed) unlisten(); else { stop = unlisten; void loader.refresh(); }
    }).catch(() => { if (!disposed) failed = true; });
    return () => { disposed = true; stop?.(); loader.dispose(); };
  });
  function botName(id: string): string { return store.botById(id)?.name ?? 'un bot'; }
</script>

<!-- Una sola caja con su desplazamiento: el marco de la app reserva una fila por pantalla. -->
<div class="page">
{#if sources.length}
  <nav class="origins" aria-label="Origen de las tareas">
    {#each sources as source (source.bot_id)}
      <button type="button" aria-pressed={selected === source.bot_id} onclick={() => (chosen = source.bot_id)}>De {botName(source.bot_id)}</button>
    {/each}
    <button type="button" aria-pressed={selected === 'folder'} onclick={() => (chosen = 'folder')}>De una carpeta</button>
  </nav>
{/if}
{#if failed && store.connected}
  <p class="stale" role="status">{sources.length ? 'No se ha podido actualizar. Ves la última lista recibida.' : 'No se han podido leer las listas de tus bots.'}
    <button type="button" onclick={() => void loader.refresh()}>Reintentar</button></p>
{/if}
{#if selected === 'folder'}
  <WorkInboxView />
{:else}
  {#key selected}<PublishedWorkView inbox={inboxes[selected]} botName={botName(selected)} />{/key}
{/if}
</div>

<style>
  .origins, .stale { box-sizing: border-box; width: 100%; max-width: 1120px; margin: 0 auto; padding: 18px clamp(16px, 4vw, 40px) 0; }
  .origins { display: flex; flex-wrap: wrap; gap: 6px; }
  .origins button { min-height: 34px; padding: 5px 14px; border: 0; border-radius: 9px; background: none; color: var(--muted); font-size: 13.5px; font-weight: 600; cursor: pointer; overflow-wrap: anywhere; }
  .origins button:hover { color: var(--text-strong); }
  .origins button[aria-pressed='true'] { background: var(--surface); color: var(--text-strong); box-shadow: var(--edge); }
  .stale { color: var(--muted); font-size: 14px; }
  .stale button { padding: 0; border: 0; background: none; color: var(--blue); font: inherit; text-decoration: underline; cursor: pointer; }
</style>
