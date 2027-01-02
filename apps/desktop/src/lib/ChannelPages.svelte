<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from './api';
  import DocumentDraft from './DocumentDraft.svelte';
  import SpreadsheetDraft from './SpreadsheetDraft.svelte';
  import PresentationDraft from './PresentationDraft.svelte';
  import CampaignReview from './CampaignReview.svelte';
  import SearchReportReview from './SearchReportReview.svelte';
  import ContactsReview from './ContactsReview.svelte';
  import { contactsSession, watchContacts } from './contacts-session';
  import { store } from './store.svelte';
  import { extractSpreadsheet } from './spreadsheet-draft';
  import { renderPageMarkdown } from './markdown';
  import { offlineHtml } from './static-html';
  import { campaignChart } from './page-campaign';
  import './work-views.css';
  import type { ChannelPage, ChannelPageSummary } from './types';

  let { channelId }: { channelId: string } = $props();
  /** La página de «Crear borrador Markdown», que no está publicada. */
  const LOCAL_PAGE = 'borrador-local';
  let pages: ChannelPageSummary[] = $state([]);
  let nextBefore = $state<string>();
  let page = $state<ChannelPage | null>(null);
  let busy = $state(false);
  let refreshing = false;
  let refreshGeneration = 0;
  let retryDelay = 0;
  let retryAt = 0;
  let error = $state('');
  let reviewing = $state(false);
  let htmlPreview = $state(false);
  let frame = $derived(page && htmlPreview && !reviewing ? offlineHtml(page.markdown) : null);
  let markup = $derived(page && !reviewing && !htmlPreview ? renderPageMarkdown(page.markdown) : '');
  let chart = $derived(campaignChart(markup));

  // Lo que no es una página de este canal va en un menú y, al abrirse, ocupa la vista: una cosa cada vez.
  type Tool = 'search' | 'contacts' | 'presentation' | 'campaign';
  const TOOLS: { title: string; items: { id: Tool; label: string; help: string }[] }[] = [
    { title: 'Con tus archivos', items: [
      { id: 'search', label: 'Evaluar informes de búsqueda', help: 'Qué páginas de tu web pierden clics en Google.' },
      { id: 'contacts', label: 'Revisar contactos CSV', help: 'Duplicados, bajas y a quién puedes escribir.' },
    ] },
    { title: 'Ejemplos para probar', items: [
      { id: 'presentation', label: 'Probar borrador de presentación', help: 'Cinco diapositivas con datos inventados.' },
      { id: 'campaign', label: 'Revisar campaña multicanal', help: 'Página, correo y publicación de una marca ficticia.' },
    ] },
  ];
  let tool = $state<Tool | null>(null);
  let toolsOpen = $state(false);
  let toolsMenu: HTMLElement | undefined = $state();
  let toolsButton: HTMLButtonElement | undefined = $state();
  let isSpreadsheet = $derived(!!page && !!extractSpreadsheet(page.markdown));
  let botId = $derived(store.channels.find((channel) => channel.id === channelId)?.bot_id);

  function invalidateRefresh() {
    refreshGeneration += 1;
    refreshing = false;
  }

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
    invalidateRefresh();
    await load(async () => {
      const result = await api.getChannelPage(channelId, id);
      retryDelay = 0;
      retryAt = 0;
      if (result.id !== id || (page && page.id !== id) || (page?.id === id && result.version < page.version)) return;
      if (page?.id !== id || page.version !== result.version) htmlPreview = false;
      page = result;
      reviewing = false;
    });
    await focusAfterChange(() => pageHeading);
  }

  function closeReview() {
    reviewing = false;
    void focusAfterChange(() => pageHeading ?? listHeading);
  }

  function back() {
    invalidateRefresh();
    page = null;
    htmlPreview = false;
    reviewing = false;
    void focusAfterChange(() => listHeading);
    void list();
  }

  function openTool(id: Tool) {
    invalidateRefresh();
    toolsOpen = false;
    tool = id;
    // Las que no llevan solas el foco a su título al abrirse.
    void focusAfterChange(() => document.querySelector<HTMLElement>('#presentation-heading, #campaign-heading') ?? undefined);
  }

  function closeTool() {
    tool = null;
    void focusAfterChange(() => toolsButton);
  }

  function toolsKey(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !toolsOpen) return;
    event.stopPropagation();
    toolsOpen = false;
    toolsButton?.focus();
  }

  function createMarkdownDraft() {
    invalidateRefresh();
    page = { id: LOCAL_PAGE, title: 'Borrador Markdown', version: 0, markdown: '' };
    reviewing = true;
  }

  function startReview() {
    invalidateRefresh();
    reviewing = true;
  }

  /** Correcciones de una revisión de contactos que se dejó a medias en este canal. */
  let contactsLeft = $state(0);
  onMount(() => watchContacts(() => (contactsLeft = contactsSession(channelId)?.corrections.size ?? 0)));

  onMount(async () => {
    const target = store.pagesTarget;
    store.pagesTarget = null;
    await list();
    if (target === 'presentation' || target === 'contacts') openTool(target);
    else if (target?.pageId === LOCAL_PAGE) createMarkdownDraft();
    else if (target) {
      await open(target.pageId);
      if (page?.id === target.pageId) reviewing = true;
    }
  });

  onMount(() => {
    const timer = setInterval(() => {
      const current = page;
      if (!current || current.id === LOCAL_PAGE || reviewing || tool || busy || refreshing || Date.now() < retryAt) return;
      const generation = ++refreshGeneration;
      refreshing = true;
      let timeout: ReturnType<typeof setTimeout> | undefined;
      let timedOut = false;
      void (async () => {
        try {
          const result = await Promise.race([
            api.getChannelPage(channelId, current.id),
            new Promise<never>((_, reject) => {
              timeout = setTimeout(() => {
                timedOut = true;
                reject(new Error('Se agotó el tiempo de actualización de la página'));
              }, 5_000);
            }),
          ]);
          retryDelay = 0;
          retryAt = 0;
          // La respuesta puede llegar después de salir de la página o entrar en revisión.
          if (generation !== refreshGeneration || page?.id !== current.id || reviewing || tool || result.id !== current.id || result.version < page.version) return;
          if (result.version !== page.version) htmlPreview = false;
          page = result;
        } catch {
          // La actualización periódica no interrumpe la página que ya está abierta.
          if (timedOut && generation === refreshGeneration) {
            retryDelay = Math.min(retryDelay ? retryDelay * 2 : 5_000, 60_000);
            retryAt = Date.now() + retryDelay;
            invalidateRefresh();
          }
        } finally {
          clearTimeout(timeout);
          if (generation === refreshGeneration) refreshing = false;
        }
      })();
    }, 2_000);
    return () => {
      clearInterval(timer);
      invalidateRefresh();
    };
  });
</script>

<svelte:window onclick={(event) => { if (toolsOpen && !toolsMenu?.contains(event.target as Node)) toolsOpen = false; }} />

<section class="pages wv" aria-labelledby="channel-pages-heading" aria-busy={busy}>
  <div class="page-header"><div class="bar">
    <h2 id="channel-pages-heading" tabindex="-1" bind:this={listHeading}>Páginas del canal</h2>
    {#if !tool}
      {#if page}
        <button class="btn quiet" type="button" onclick={back} disabled={busy}>Volver a la lista</button>
      {/if}
      {#if !reviewing}
        <button class="btn quiet" type="button" disabled={busy}
          onclick={() => page ? open(page.id) : list()}>Actualizar</button>
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="tools" bind:this={toolsMenu} onkeydown={toolsKey}
          onfocusout={(event) => { if (event.relatedTarget instanceof Node && !toolsMenu?.contains(event.relatedTarget)) toolsOpen = false; }}>
          <button class="btn quiet" type="button" aria-expanded={toolsOpen} aria-controls="channel-tools"
            bind:this={toolsButton} onclick={() => (toolsOpen = !toolsOpen)}>
            Herramientas
            <svg class="caret" viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6" /></svg>
          </button>
          <div class="tools-panel" id="channel-tools" hidden={!toolsOpen}>
            {#each TOOLS as group, index (group.title)}
              <p id="channel-tools-{index}">{group.title}</p>
              <ul aria-labelledby="channel-tools-{index}">
                {#each group.items as item (item.id)}
                  <li><button type="button" class="tool" aria-describedby="channel-tool-{item.id}" onclick={() => openTool(item.id)}>{item.label}</button>
                    <span id="channel-tool-{item.id}">{item.help}</span></li>
                {/each}
              </ul>
            {/each}
          </div>
        </div>
        {#if page}
          <button class="btn quiet" type="button" disabled={busy}
            onclick={() => (htmlPreview = !htmlPreview)}>{htmlPreview ? 'Ver Markdown' : 'Ver HTML sin red'}</button>
          <button class="btn primary" type="button" onclick={startReview} disabled={busy}>{isSpreadsheet ? 'Revisar hoja' : 'Revisar'}</button>
        {:else}
          <button class="btn" type="button" onclick={createMarkdownDraft}>Crear borrador Markdown</button>
        {/if}
      {/if}
    {/if}
  </div></div>

  {#if contactsLeft && !tool && !reviewing}
    <div class="halfway">
      <p>Tienes una revisión de contactos a medias, con {contactsLeft === 1 ? '1 corrección' : `${contactsLeft} correcciones`}.</p>
      <button class="btn" type="button" onclick={() => openTool('contacts')}>Seguir con la revisión</button>
    </div>
  {/if}
  {#if busy}<p role="status">Cargando páginas…</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if tool === 'search'}
    <SearchReportReview onclose={closeTool} />
  {:else if tool === 'contacts'}
    <ContactsReview {channelId} onclose={closeTool} />
  {:else if tool === 'presentation'}
    <PresentationDraft {channelId} onclose={closeTool} />
  {:else if tool === 'campaign'}
    <CampaignReview {channelId} onclose={closeTool} />
  {:else if page && reviewing}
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
      {#if frame !== null}
        <iframe title="Vista HTML sin red" sandbox="" referrerpolicy="no-referrer" srcdoc={frame}></iframe>
      {:else}
        <div class="markdown">{@html markup}</div>
      {/if}
      {#if chart}
        <!-- La descripción completa es una parada de teclado, igual que la tabla. -->
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="campaign-chart" role="region" aria-label="Tasa de clics de la campaña" tabindex="0">
          <strong>Tasa de clics · {chart.label}</strong>
          {#if chart.rate !== null}
            <meter aria-hidden="true" min="0" max="100" value={chart.rate}></meter>
          {/if}
          <span>{chart.clicks.toLocaleString('es-ES')} clics · {chart.impressions?.toLocaleString('es-ES') ?? 'Sin dato de'} impresiones</span>
          {#if chart.warning}<span>{chart.warning}</span>{/if}
        </div>
      {/if}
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
  .pages { flex: 1; min-width: 0; min-height: 0; overflow: auto; padding: 1.25rem; overflow-wrap: anywhere; }
  .page-header { container-type: inline-size; position: relative; z-index: 3; margin-bottom: 1.25rem; }
  .bar { display: flex; align-items: center; flex-wrap: wrap; gap: .3rem; }
  .tools { position: relative; }
  .caret { transition: transform var(--t-2) var(--ease-out); }
  [aria-expanded='true'] .caret { transform: rotate(180deg); }
  .tools-panel { position: absolute; z-index: 20; top: calc(100% + 6px); right: 0; width: 340px; padding: 8px; border: 1px solid var(--line); border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-3); transform-origin: top right; animation: tools-in var(--t-2) var(--ease-out); }
  .tools-panel p { margin: 8px 12px 4px; color: var(--muted); font-size: 12.5px; }
  .tools-panel ul { margin: 0; padding: 0; list-style: none; }
  .tools-panel li { position: relative; display: grid; gap: 2px; padding: 9px 12px; border-radius: var(--r-2); }
  .tools-panel li:hover { background: var(--neutral-tint); }
  .tools-panel li > span { color: var(--soft); font-size: 13px; line-height: 1.4; }
  .tool { justify-self: start; padding: 0; border: 0; background: none; color: var(--text-strong); font-size: 14px; font-weight: 700; text-align: left; cursor: pointer; }
  /* Toda la fila se pulsa y lleva el foco, sin meter la explicación en el nombre del botón. */
  .tool::after { content: ''; position: absolute; inset: 0; border-radius: var(--r-2); }
  .pages .tool:focus-visible { outline: none; }
  .tool:focus-visible::after { outline: 2px solid var(--cyan); outline-offset: -2px; }
  @keyframes tools-in { from { opacity: 0; transform: translateY(-6px) scale(0.98); } }
  .halfway { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; max-width: 780px; margin: 0 auto 1.25rem; padding: 12px 16px; border-radius: var(--r-2); background: var(--neutral-wash); box-sizing: border-box; }
  .halfway p { flex: 1 1 240px; margin: 0; line-height: 1.45; }
  h2 { margin: 0 auto 0 0; font-size: 1.15rem; }
  h3 { margin-bottom: .25rem; font-size: 1.35rem; }
  .version { color: var(--muted); font-size: .85rem; }
  .page-list { list-style: none; margin: 0 auto; padding: 0; display: grid; gap: .5rem; max-width: 780px; }
  .item { width: 100%; justify-content: space-between; min-height: 56px; padding-inline: 18px; border: 0; border-radius: 14px; box-shadow: var(--edge), var(--lift-1); font-size: 15px; white-space: normal; text-align: left; }
  .item .version { margin-inline-start: .5rem; }
  article { max-width: 760px; margin: 0 auto; }
  article h3 { color: var(--text-strong); }
  iframe { display: block; width: 100%; height: 55vh; border: 0; background: white; }
  .markdown { max-width: 75ch; line-height: 1.65; font-weight: 500; }
  .markdown :global(.h) { font-weight: 700; }
  .markdown :global(.md-table) { max-width: 100%; overflow-x: auto; margin: 0 0 .75rem; }
  .markdown :global(.md-table:focus-visible) { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .markdown :global(table) { border-collapse: collapse; }
  .markdown :global(th), .markdown :global(td) { border: 1px solid var(--line); padding: .35rem .55rem; text-align: start; }
  .markdown :global(pre) { overflow: auto; padding: .8rem; border: 1px solid var(--line); border-radius: .5rem; }
  .campaign-chart { display: grid; gap: .4rem; max-width: 75ch; padding: 1rem; border-radius: var(--r-2); background: var(--neutral-wash); }
  .campaign-chart meter { width: 100%; min-width: 0; height: 1.25rem; }
  .campaign-chart:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
  /* En estrecho, el título va en su línea y el menú se abre desde el borde de la vista. */
  @container (max-width: 640px) {
    .bar:has(.tools) h2 { flex-basis: 100%; }
    .bar .btn { padding-inline: 9px; }
    .bar .btn.quiet:nth-child(2) { margin-inline-start: -9px; }
    .bar:not(:has(.tools)) .btn.quiet { margin-inline: 0; }
    .tools { position: static; }
    .tools-panel { width: min(340px, 100%); }
  }
  @media (prefers-reduced-motion: reduce) { .tools-panel { animation: none; } }
</style>
