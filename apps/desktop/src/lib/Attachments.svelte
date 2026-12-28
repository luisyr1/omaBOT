<script lang="ts">
  // Adjuntos de un mensaje del historial: las imágenes como miniaturas (se piden a omabotd)
  // y el resto como fichas con nombre y tamaño. Una miniatura se amplía al pulsarla.
  import { SvelteMap } from 'svelte/reactivity';
  import { api } from './api';
  import { language, t } from './i18n';
  import { humanSize, store } from './store.svelte';
  import type { Attachment } from './types';

  let { items, mine = false, botId }: { items: Attachment[]; mine?: boolean; botId?: string } = $props();
  let zoom = $state<Attachment | null>(null);
  /** Por qué no se abrió cada archivo. */
  const failures = new SvelteMap<string, string>();
  const attempts = new Map<string, number>();

  async function openFile(id: string) {
    const attempt = (attempts.get(id) ?? 0) + 1;
    attempts.set(id, attempt);
    failures.delete(id);
    try {
      if (botId) await api.openBotLibraryFile(botId, { source: 'attachment', id });
      else await api.openAttachment(id);
    } catch (error) {
      const reason = (error instanceof Error ? error.message : `${error ?? ''}`).replace(/\.$/, '');
      if (attempt === attempts.get(id)) failures.set(id, reason || t('attachment.noReason', {}, $language));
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
    {:else}
      <button type="button" class="file open" title={t('attachment.open', { name: a.name }, $language)}
        onclick={() => openFile(a.id)}>
        {@render caption(a)}
      </button>
      {#if failures.has(a.id)}
        <span class="error" role="alert">{t('attachment.failed', { name: a.name, reason: failures.get(a.id) ?? '' }, $language)}</span>
      {/if}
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
    border: 1px solid var(--line);
    border-radius: var(--r-3);
    overflow: hidden;
    background: var(--bg-dark);
    cursor: zoom-in;
    width: 180px;
    height: 130px;
    display: flex;
    align-items: center;
    justify-content: center;
    transition: border-color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .thumb:active {
    transform: scale(0.98);
  }
  .thumb:hover {
    border-color: var(--control-line);
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    animation: show var(--t-2) var(--ease-out);
  }
  .loading {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 3px solid var(--line);
    border-top-color: var(--blue);
    animation: spin 0.9s steps(12) infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes show {
    from { opacity: 0; }
  }
  @media (prefers-reduced-motion: reduce) {
    .thumb img, .loading, .zoom[open], .zoom[open] img { animation: none; }
  }
  .file {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    padding: 8px 14px 8px 8px;
    border-radius: var(--r-2);
    background: var(--surface-2);
    border: 1px solid var(--line);
    max-width: min(320px, 100%);
    transition: border-color var(--t-1), background var(--t-1);
  }
  .open {
    cursor: pointer;
    text-align: left;
  }
  .open:hover {
    border-color: var(--control-line);
    background: var(--surface);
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
    border-radius: var(--r-1);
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
    animation: show var(--t-2) var(--ease-out);
  }
  /* Conserva el cierre al pulsar la imagen o el fondo. */
  .zoom button::after {
    content: '';
    position: absolute;
    inset: 0;
    cursor: zoom-out;
  }
  .zoom .btn:focus-visible {
    outline-color: var(--overlay-text);
  }
  .zoom img {
    max-width: 100%;
    min-height: 0;
    object-fit: contain;
    border-radius: var(--r-2);
    box-shadow: var(--lift-3);
    animation: grow var(--t-3) var(--ease-out);
  }
  @keyframes grow {
    from { transform: scale(0.94); }
  }
  .caption {
    overflow-wrap: anywhere;
    color: var(--overlay-text);
    font-size: 14px;
  }
</style>
