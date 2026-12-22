<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from './api';
  import DocumentDraft from './DocumentDraft.svelte';
  import SpreadsheetDraft from './SpreadsheetDraft.svelte';
  import PresentationDraft from './PresentationDraft.svelte';
  import CampaignReview from './CampaignReview.svelte';
  import { store } from './store.svelte';
  import { extractSpreadsheet } from './spreadsheet-draft';
  import { renderPageMarkdown } from './markdown';
  import type { ChannelPage, ChannelPageSummary } from './types';

  let { channelId }: { channelId: string } = $props();
  let pages: ChannelPageSummary[] = $state([]);
  let nextBefore = $state<string>();
  let page = $state<ChannelPage | null>(null);
  let busy = $state(false);
  let error = $state('');
  let reviewing = $state(false);
  let presentationDemo = $state(false);
  let campaignDemo = $state(false);
  let isSpreadsheet = $derived(!!page && !!extractSpreadsheet(page.markdown));
  let botId = $derived(store.channels.find((channel) => channel.id === channelId)?.bot_id);

  async function load(operation: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await operation();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function list(before?: string) {
    return load(async () => {
      const result = await api.listChannelPages(channelId, before);
      pages = before ? [...pages, ...result.pages] : result.pages;
      nextBefore = result.next_before;
    });
  }

  // Con teclado, el botón pulsado desaparece al abrir, cerrar o volver: el foco va al título
  // de lo que se muestra en vez de perderse en el `body`.
  let listHeading: HTMLElement | undefined = $state();
  let pageHeading: HTMLElement | undefined = $state();
  async function focusAfterChange(target: () => HTMLElement | undefined) {
    await tick();
    target()?.focus();
  }

  async function open(id: string) {
    await load(async () => {
      page = await api.getChannelPage(channelId, id);
      reviewing = false;
    });
    await focusAfterChange(() => pageHeading);
  }

  function closeReview() {
    reviewing = false;
    void focusAfterChange(() => pageHeading ?? listHeading);
  }

  function back() {
    page = null;
    reviewing = false;
    void focusAfterChange(() => listHeading);
    void list();
  }

  function createMarkdownDraft() {
    page = { id: 'borrador-local', title: 'Borrador Markdown', version: 0, markdown: '' };
    reviewing = true;
  }

  onMount(() => { void list(); });
</script>

<section class="pages" aria-labelledby="channel-pages-heading" aria-busy={busy}>
  <div class="page-header">
    <h2 id="channel-pages-heading" tabindex="-1" bind:this={listHeading}>Páginas del canal</h2>
    <button class="btn" type="button" onclick={() => (presentationDemo = true)}>Probar borrador de presentación</button>
    <button class="btn" type="button" onclick={() => (campaignDemo = true)}>Revisar campaña multicanal</button>
    {#if page}
      <button class="btn" type="button" onclick={back} disabled={busy}>Volver a la lista</button>
      {#if !reviewing}
        <button class="btn" type="button" onclick={() => (reviewing = true)} disabled={busy}>{isSpreadsheet ? 'Revisar hoja' : 'Revisar'}</button>
      {/if}
    {/if}
    {#if !page}
      <button class="btn" type="button" onclick={createMarkdownDraft}>Crear borrador Markdown</button>
    {/if}
    {#if !reviewing}
      <button class="btn" type="button" disabled={busy}
        onclick={() => page ? open(page.id) : list()}>Actualizar</button>
    {/if}
  </div>

  {#if busy}<p role="status">Cargando páginas…</p>{/if}
  {#if presentationDemo}<PresentationDraft {channelId} onclose={() => (presentationDemo = false)} />{/if}
  {#if campaignDemo}<CampaignReview {channelId} onclose={() => (campaignDemo = false)} />{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if page && reviewing}
    {#key page.id}
      {#if isSpreadsheet}
        <SpreadsheetDraft {page} {channelId} onclose={closeReview} />
      {:else}
        <DocumentDraft {page} {channelId} {botId} onclose={closeReview} />
      {/if}
    {/key}
  {:else if page}
    <article>
      <h3 tabindex="-1" bind:this={pageHeading}>{page.title}</h3>
      <p class="version">Revisión {page.version}</p>
      <div class="markdown">{@html renderPageMarkdown(page.markdown)}</div>
    </article>
  {:else if pages.length}
    <ul class="page-list">
      {#each pages as item (item.id)}
        <li>
          <button class="btn item" type="button" onclick={() => open(item.id)} disabled={busy}>
            {item.title} <span class="version">Versión {item.version}</span>
          </button>
        </li>
      {/each}
    </ul>
    {#if nextBefore}
      <button class="btn" type="button" onclick={() => list(nextBefore)} disabled={busy}>Más páginas</button>
    {/if}
  {:else if !busy && !error}
    <p>Aún no hay páginas publicadas en este canal.</p>
  {/if}
</section>

<style>
  .pages { flex: 1; min-height: 0; overflow: auto; padding: 1.25rem; overflow-wrap: anywhere; }
  .page-header { display: flex; align-items: center; flex-wrap: wrap; gap: .6rem; }
  h2 { margin: 0 auto 0 0; font-size: 1.15rem; }
  h3 { margin-bottom: .25rem; font-size: 1.35rem; }
  .version { color: var(--muted); font-size: .85rem; }
  .page-list { list-style: none; padding: 0; display: grid; gap: .5rem; }
  .item { width: 100%; text-align: left; }
  .item .version { margin-inline-start: .5rem; }
  .markdown { max-width: 75ch; line-height: 1.55; }
  .markdown :global(.h) { font-weight: 700; }
  .markdown :global(.md-table) { max-width: 100%; overflow-x: auto; margin: 0 0 .75rem; }
  .markdown :global(.md-table:focus-visible) { outline: 2px solid var(--accent); outline-offset: 2px; }
  .markdown :global(table) { border-collapse: collapse; }
  .markdown :global(th), .markdown :global(td) { border: 1px solid var(--line); padding: .35rem .55rem; text-align: start; }
  .markdown :global(pre) { overflow: auto; padding: .8rem; border: 1px solid var(--line); border-radius: .5rem; }
</style>
