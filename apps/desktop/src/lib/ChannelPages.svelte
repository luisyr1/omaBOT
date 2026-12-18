<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import DocumentDraft from './DocumentDraft.svelte';
  import { renderPageMarkdown } from './markdown';
  import type { ChannelPage, ChannelPageSummary } from './types';

  let { channelId }: { channelId: string } = $props();
  let pages: ChannelPageSummary[] = $state([]);
  let nextBefore = $state<string>();
  let page = $state<ChannelPage | null>(null);
  let busy = $state(false);
  let error = $state('');
  let reviewing = $state(false);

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

  function open(id: string) {
    return load(async () => {
      page = await api.getChannelPage(channelId, id);
      reviewing = false;
    });
  }

  function back() {
    page = null;
    reviewing = false;
    void list();
  }

  onMount(() => { void list(); });
</script>

<section class="pages" aria-labelledby="channel-pages-heading" aria-busy={busy}>
  <div class="page-header">
    <h2 id="channel-pages-heading">Páginas del canal</h2>
    {#if page}
      <button class="btn" type="button" onclick={back} disabled={busy}>Volver a la lista</button>
      {#if !reviewing}
        <button class="btn" type="button" onclick={() => (reviewing = true)} disabled={busy}>Revisar</button>
      {/if}
    {/if}
    {#if !reviewing}
      <button class="btn" type="button" disabled={busy}
        onclick={() => page ? open(page.id) : list()}>Actualizar</button>
    {/if}
  </div>

  {#if busy}<p role="status">Cargando páginas…</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if page && reviewing}
    {#key page.id}
      <DocumentDraft {page} {channelId} onclose={() => (reviewing = false)} />
    {/key}
  {:else if page}
    <article>
      <h3>{page.title}</h3>
      <p class="version">Versión {page.version}</p>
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
  .markdown :global(pre) { overflow: auto; padding: .8rem; border: 1px solid var(--line); border-radius: .5rem; }
</style>
