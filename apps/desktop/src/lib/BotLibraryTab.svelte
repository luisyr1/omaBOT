<script lang="ts">
  import { SvelteSet } from 'svelte/reactivity';
  import { api } from './api';
  import { flowchartSvg } from './library-mermaid';
  import {
    decodeText, fileKey, fileKind, fileLabel, filterLibrary, imageMime,
    type BotLibrary, type LibraryFile, type LibraryFilter,
  } from './library-view';
  import { highlight } from './library-highlight';
  import { renderMarkdown } from './markdown';
  import { offlineHtml } from './static-html';
  import { humanSize } from './store.svelte';

  let { botId }: { botId: string } = $props();

  const filters: [LibraryFilter, string][] = [
    ['all', 'Todo'], ['attachment', 'Adjuntos del chat'], ['workspace', 'Datos del agente'],
    ['workdir', 'Carpeta de trabajo'], ['links', 'Enlaces'], ['image', 'Imágenes'],
    ['markdown', 'Markdown'], ['code', 'Código'], ['html', 'HTML'], ['pdf', 'PDF'],
    ['mermaid', 'Mermaid'], ['text', 'Texto y otros'],
  ];
  const origins = { attachment: 'Adjunto', workspace: 'Datos del agente', workdir: 'Trabajo', message_path: 'Mensaje' };

  let library = $state<BotLibrary | null>(null);
  let search = $state('');
  let filter = $state<LibraryFilter>('all');
  let loadError = $state('');
  let loading = $state(false);
  let refresh = $state(0);
  let selected = $state<LibraryFile | null>(null);
  let preview = $state<{ mode: 'image' | 'text'; content: string } | null>(null);
  let previewError = $state('');
  const pending = new SvelteSet<string>();
  const opening = $derived(selected !== null && pending.has(openKey(selected)));
  let openError = $state('');
  // El aviso es común a todos los destinos y sobrevive a la recarga de la vista previa.
  let latestOpen: symbol | null = null;
  let source = $state(false);
  const visible = $derived(library ? filterLibrary(library, search, filter) : null);
  const kind = $derived(selected ? fileKind(selected.name) : 'text');
  const text = $derived(preview?.mode === 'text' ? preview.content : null);
  const frame = $derived(kind === 'html' && text !== null && !source ? offlineHtml(text) : null);
  const mermaid = $derived(kind === 'mermaid' && text !== null && !source ? flowchartSvg(text) : null);
  const tokens = $derived(text !== null && text.length <= 64 * 1024 && (kind === 'code' || source)
    ? highlight(text) : null);

  // Al actualizar el mismo bot conservamos la selección, al cambiar de bot no.
  $effect(() => {
    void botId;
    latestOpen = null;
    openError = '';
    library = null;
    selected = null;
    clearFilters();
  });

  $effect(() => {
    const id = botId;
    void refresh;
    let active = true;
    loading = true;
    loadError = '';
    api.botLibrary(id)
      .then((result) => {
        if (!active) return;
        library = result;
        if (selected) {
          const key = fileKey(selected.file);
          selected = library.files.find((entry) => fileKey(entry.file) === key) ?? null;
        }
      })
      .catch((err) => { if (active) loadError = `No se pudo cargar la biblioteca: ${err}`; })
      .finally(() => { if (active) loading = false; });
    return () => { active = false; };
  });

  $effect(() => {
    if (selected && !visible?.files.includes(selected)) selected = null;
  });

  $effect(() => {
    const id = botId;
    const entry = selected;
    preview = null;
    previewError = '';
    if (!entry || fileKind(entry.name) === 'pdf') return;
    let active = true;
    let url: string | null = null;
    api.botLibraryBytes(id, entry.file)
      .then((bytes) => {
        if (!active) return;
        const mime = imageMime(entry.name);
        if (mime) {
          url = URL.createObjectURL(new Blob([bytes], { type: mime }));
          preview = { mode: 'image', content: url };
        } else {
          const decoded = decodeText(bytes);
          if (decoded === null) previewError = 'Este formato no tiene vista previa.';
          else preview = { mode: 'text', content: decoded };
        }
      })
      .catch((err) => { if (active) previewError = `No se pudo previsualizar: ${err}`; });
    return () => {
      active = false;
      if (url) URL.revokeObjectURL(url);
    };
  });

  function clearFilters() {
    search = '';
    filter = 'all';
  }

  function select(entry: LibraryFile) {
    source = false;
    selected = entry;
  }

  function openKey(target: LibraryFile | string) {
    return typeof target === 'string'
      ? JSON.stringify([botId, 'link', target])
      : JSON.stringify([botId, 'file', fileKey(target.file)]);
  }

  async function openDestination(target: LibraryFile | string) {
    const key = openKey(target);
    if (pending.has(key)) return;
    pending.add(key);
    const operation = Symbol();
    latestOpen = operation;
    openError = '';
    try {
      if (typeof target === 'string') await api.openUrl(target);
      else await api.openBotLibraryFile(botId, target.file);
    } catch {
      if (latestOpen === operation) {
        openError = typeof target === 'string'
          ? 'No se pudo abrir el enlace.'
          : `No se pudo abrir el fichero «${target.name}».`;
      }
    } finally {
      pending.delete(key);
    }
  }
</script>

<section class="library" aria-label="Biblioteca del agente">
  <div class="controls">
    <label>Buscar <input type="search" bind:value={search} placeholder="Nombre, ruta o enlace" /></label>
    <label>Mostrar <select bind:value={filter}>
      {#each filters as [value, label] (value)}
        <option {value}>{label}</option>
      {/each}
    </select></label>
    <button type="button" disabled={loading} onclick={() => refresh++}>
      {loadError ? 'Reintentar' : 'Actualizar'}
    </button>
  </div>
  {#if loading}<p role="status">Cargando ficheros…</p>{/if}
  {#if loadError}
    <p class="error" role="alert">{loadError}<br />Pulsa «Reintentar» para volver a cargar la biblioteca.</p>
  {/if}
  {#if openError}<p class="error" role="alert">{openError}</p>{/if}
  {#if visible}
    {#if library?.limited}
      <p class="hint">La biblioteca alcanzó un límite de recorrido o de historial. La búsqueda solo incluye lo que aparece aquí.</p>
    {/if}
    {#if !visible.files.length && !visible.links.length}
      {#if library?.files.length || library?.links.length}
        <p class="hint" role="status">No hay resultados para este filtro.</p>
        <button type="button" onclick={clearFilters}>Quitar filtros</button>
      {:else if !loading && !loadError}
        <p class="hint" role="status">Todavía no hay ficheros ni enlaces.</p>
      {/if}
    {:else}
      <div class="panes">
        <ul class="entries" aria-label="Ficheros y enlaces">
          {#each visible.files as entry (fileKey(entry.file))}
            <li>
              <button type="button" class="entry" aria-pressed={selected && fileKey(selected.file) === fileKey(entry.file) || false}
                onclick={() => select(entry)}>
                <span>{fileLabel(entry)}</span>
                <small>{origins[entry.file.source]} · {humanSize(entry.size)}</small>
              </button>
            </li>
          {/each}
          {#each visible.links as link (link.url)}
            <li><button type="button" class="entry" disabled={pending.has(openKey(link.url))}
              onclick={() => openDestination(link.url)}>
              <span>{link.url}</span><small>Enlace · abrir en el navegador</small>
            </button></li>
          {/each}
        </ul>
        <div class="preview">
          {#if selected}
            <header>
              <strong>{fileLabel(selected)}</strong>
              <button type="button" disabled={opening} onclick={() => selected && openDestination(selected)}>
                {opening ? 'Abriendo…' : 'Abrir en el sistema'}
              </button>
              {#if (kind === 'html' || kind === 'mermaid') && text !== null}
                <button type="button" aria-pressed={source} onclick={() => (source = !source)}>
                  {source ? 'Vista previa' : 'Ver fuente'}
                </button>
              {/if}
            </header>
            {#if kind === 'pdf'}
              <p class="hint">Los PDF se abren en el visor del sistema.</p>
            {:else if previewError}
              <p role="status">{previewError}</p>
            {:else if preview?.mode === 'image'}
              <img src={preview.content} alt={selected.name} onerror={() => (previewError = 'La imagen no se pudo mostrar.')} />
            {:else if frame !== null}
              <iframe title="Vista previa HTML sin red" sandbox="" srcdoc={frame}></iframe>
            {:else if mermaid !== null}
              <div class="diagram">{@html mermaid}</div>
            {:else if text !== null}
              {#if kind === 'markdown'}
                <div class="markdown">{@html renderMarkdown(text, { diagrams: true })}</div>
              {:else if tokens}
                <pre><code>{#each tokens as token}<span class={token.tone}>{token.value}</span>{/each}</code></pre>
              {:else}
                {#if kind === 'mermaid' && !source}<p class="hint">Esta sintaxis de Mermaid no tiene vista gráfica. Se muestra el código.</p>{/if}
                <pre>{text}</pre>
              {/if}
            {:else}
              <p role="status">Cargando vista previa…</p>
            {/if}
          {:else}
            <p class="hint">Elige un fichero para verlo aquí.</p>
          {/if}
        </div>
      </div>
    {/if}
  {/if}
</section>

<style>
  .library, .panes, .preview, .entry { min-width: 0; }
  .controls, header { display: flex; flex-wrap: wrap; align-items: end; gap: .6rem; }
  .controls label { display: flex; flex-direction: column; gap: .25rem; color: var(--muted); }
  .controls label:first-child { flex: 1; }
  input, select, button { background: var(--surface-2); color: var(--text); border: 1px solid var(--line); border-radius: 8px; padding: .5rem .65rem; }
  button:not(:disabled) { cursor: pointer; }
  button:hover:not(:disabled), .entry[aria-pressed='true'] { border-color: var(--blue); }
  .hint, small { color: var(--muted); }
  .error { color: var(--red); overflow-wrap: anywhere; }
  .panes { margin-top: 1rem; display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 3fr); gap: 1rem; }
  .entries { list-style: none; padding: 0; margin: 0; max-height: 60vh; overflow: auto; }
  .entries li + li { margin-top: .35rem; }
  .entry { width: 100%; text-align: left; }
  .entry span, .entry small { display: block; overflow-wrap: anywhere; }
  .preview { border: 1px solid var(--line); border-radius: 10px; padding: .8rem; }
  header { align-items: center; margin-bottom: .6rem; }
  header strong { overflow-wrap: anywhere; flex-basis: 100%; }
  img { display: block; max-width: 100%; max-height: 60vh; object-fit: contain; }
  iframe { width: 100%; height: 55vh; border: 0; background: var(--paper); }
  pre, .diagram, .markdown { overflow: auto; max-height: 60vh; }
  pre { font-family: var(--mono); white-space: pre; padding: .6rem; background: var(--bg-dark); }
  .markdown :global(pre) { overflow: auto; }
  .markdown :global(.h) { font-weight: 800; font-size: 1.15em; }
  .keyword, .tag { color: var(--blue); }
  .string { color: var(--green); }
  .number { color: var(--cyan); }
  .comment { color: var(--muted); font-style: italic; }
  @media (max-width: 910px) {
    .panes { grid-template-columns: minmax(0, 1fr); }
    .entries { max-height: 24vh; }
  }
</style>
