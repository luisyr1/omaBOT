<script lang="ts">
  // Adjuntos de un mensaje del historial: las imágenes como miniaturas (se piden a omabotd)
  // y el resto como fichas con nombre y tamaño. Una miniatura se amplía al pulsarla.
  import { SvelteSet } from 'svelte/reactivity';
  import { api } from './api';
  import { humanSize, store } from './store.svelte';
  import type { Attachment } from './types';

  let { items, mine = false, botId }: { items: Attachment[]; mine?: boolean; botId?: string } = $props();
  let zoom = $state<Attachment | null>(null);
  const failedIds = new SvelteSet<string>();
  const attempts = new Map<string, number>();

  async function openFile(id: string) {
    if (!botId) return;
    const attempt = (attempts.get(id) ?? 0) + 1;
    attempts.set(id, attempt);
    failedIds.delete(id);
    try {
      await api.openBotLibraryFile(botId, { source: 'attachment', id });
    } catch {
      if (attempt === attempts.get(id)) failedIds.add(id);
    }
  }

  function showPreview(dialog: HTMLDialogElement) {
    dialog.showModal();
  }

  function previewKey(event: KeyboardEvent) {
    // Los atajos globales no deben actuar sobre el chat. Escape lo gestiona el diálogo.
    event.stopPropagation();
    // Cerrar es el único control. Evita que Tab salte a la interfaz del navegador.
    if (event.key === 'Tab') event.preventDefault();
  }

  $effect(() => {
    for (const a of items) if (a.kind === 'image') void store.loadThumb(a);
  });

  function ext(name: string): string {
    const i = name.lastIndexOf('.');
    return i > 0 ? name.slice(i + 1, i + 5).toUpperCase() : 'FICH';
  }
</script>

{#snippet caption(a: Attachment)}
        <span class="ext">{ext(a.name)}</span>
        <span class="meta">
          <span class="name">{a.name}</span>
          <small>{humanSize(a.size)}</small>
        </span>
{/snippet}

<div class="atts" class:mine>
  {#each items as a (a.id)}
    {#if a.kind === 'image' && store.thumbs[a.id] !== ''}
      <button type="button" class="thumb" aria-haspopup="dialog" title="{a.name} · {humanSize(a.size)}"
        onclick={(event) => {
          event.currentTarget.focus();
          zoom = a;
        }}>
        {#if store.thumbs[a.id]}
          <img src={store.thumbs[a.id]} alt={a.name} />
        {:else}
          <span class="loading" aria-label="cargando"></span>
        {/if}
      </button>
    {:else if botId}
      <button type="button" class="file open" title="Abrir {a.name} en el sistema"
        onclick={() => openFile(a.id)}>
        {@render caption(a)}
      </button>
      {#if failedIds.has(a.id)}
        <span class="error" role="alert">No se pudo abrir «{a.name}». Pulsa el archivo para volver a intentarlo.</span>
      {/if}
    {:else}
      <span class="file" title="{a.name} · {a.mime}">
        {@render caption(a)}
      </span>
    {/if}
  {/each}
</div>

{#if zoom}
  <dialog class="zoom" aria-label={zoom.name} use:showPreview
    onkeydown={previewKey} onclose={() => (zoom = null)}>
    <button class="btn" type="button" onclick={(event) => {
      event.stopPropagation();
      event.currentTarget.closest('dialog')?.close();
    }}>Cerrar</button>
    <img src={store.thumbs[zoom.id]} alt={zoom.name} />
    <span class="caption">{zoom.name} · {humanSize(zoom.size)}</span>
  </dialog>
{/if}

<style>
  .atts {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .atts.mine {
    justify-content: flex-end;
  }
  .thumb {
    padding: 0;
    border: 2px solid var(--line);
    border-radius: 14px;
    overflow: hidden;
    background: var(--bg-dark);
    cursor: zoom-in;
    width: 180px;
    height: 130px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .thumb:hover {
    border-color: var(--blue);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .loading {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 3px solid var(--line);
    border-top-color: var(--blue);
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .file {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    padding: 8px 14px 8px 8px;
    border-radius: 14px;
    background: var(--surface-2);
    border: 2px solid var(--line);
    max-width: 280px;
  }
  .open {
    cursor: pointer;
    text-align: left;
  }
  .open:hover {
    border-color: var(--blue);
  }
  .error {
    flex-basis: 100%;
    overflow-wrap: anywhere;
    color: var(--red);
  }
  .ext {
    flex: none;
    width: 38px;
    height: 38px;
    border-radius: 10px;
    background: var(--bg-dark);
    color: var(--cyan);
    font-family: var(--mono);
    font-size: 11px;
    font-weight: 800;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .meta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .name {
    font-weight: 800;
    font-size: 14px;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .meta small {
    color: var(--muted);
    font-size: 12px;
  }
  .zoom[open] {
    position: fixed;
    inset: 0;
    width: 100%;
    height: 100%;
    max-width: none;
    max-height: none;
    border: 0;
    background: var(--overlay-deep);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 32px;
  }
  /* Conserva el cierre al pulsar la imagen o el fondo. */
  .zoom button::after {
    content: '';
    position: absolute;
    inset: 0;
    cursor: zoom-out;
  }
  .zoom img {
    max-width: 100%;
    min-height: 0;
    object-fit: contain;
    border-radius: 12px;
    box-shadow: 0 12px 40px var(--shadow-deep);
  }
  .caption {
    overflow-wrap: anywhere;
    color: var(--soft);
    font-size: 14px;
  }
</style>
