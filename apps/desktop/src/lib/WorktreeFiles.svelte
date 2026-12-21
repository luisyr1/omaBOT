<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import { clearSavedDraft, fileTree, markdownDraftKey, type FileNode } from './worktree-panel';

  let { taskId }: { taskId: string } = $props();
  let paths = $state<string[]>([]);
  let truncated = $state(false);
  let loading = $state(true);
  let error = $state('');
  let selected = $state('');
  let content = $state('');
  let savedHash = $state('');
  let editorError = $state('');
  let editorNotice = $state('');
  let saving = $state(false);
  let channelId = $state('');
  const tree = $derived(fileTree(paths));

  $effect(() => { void load(taskId); });

  async function load(id: string) {
    loading = true;
    error = '';
    try {
      ({ paths, truncated } = await api.taskWorktreeFiles(id));
      const task = (await api.listTasks()).find((item) => item.id === id);
      const bot = task?.assigned_bot_id ? (await api.listBots()).find((item) => item.id === task.assigned_bot_id) : undefined;
      channelId = bot?.channel_id ?? '';
    } catch (e) {
      paths = [];
      error = String(e);
    } finally {
      loading = false;
    }
  }

  async function open(path: string) {
    selected = path; editorError = ''; editorNotice = '';
    const stored = globalThis.localStorage?.getItem(markdownDraftKey(taskId, path));
    try { const result = await api.taskMarkdown(taskId, channelId, path); content = stored ?? result.content; savedHash = await hash(result.content); }
    catch (e) { editorError = `No se pudo abrir. El borrador local se conserva. ${String(e)}`; content = stored ?? ''; }
  }
  async function hash(value: string) {
    const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
    return [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('');
  }
  async function save() {
    if (!selected || !channelId) return;
    saving = true; editorError = ''; editorNotice = '';
    // Instantánea de lo que se envía: el usuario puede seguir editando o cambiar de fichero.
    const path = selected;
    const sent = content;
    const key = markdownDraftKey(taskId, path);
    globalThis.localStorage?.setItem(key, sent);
    try {
      const result = await api.saveTaskMarkdown(taskId, channelId, path, sent, savedHash || undefined);
      clearSavedDraft(globalThis.localStorage, key, sent);
      if (selected === path) { savedHash = result.content_hash; editorNotice = 'Guardado en la carpeta de la tarea.'; }
    }
    catch (e) { if (selected === path) editorError = `No se guardó; se conserva el borrador local. Si el documento cambió, recárgalo antes de guardar. ${String(e)}`; }
    finally { saving = false; }
  }
</script>

{#snippet branch(nodes: FileNode[])}
  <ul>
    {#each nodes as node (node.path)}
      <li>
        {#if node.children.length}
          <details>
            <summary>{node.name}/</summary>
            {@render branch(node.children)}
          </details>
        {:else}
          {#if node.name.toLowerCase().endsWith('.md')}<button class="file" type="button" onclick={() => open(node.path)}>{node.name}</button>{:else}<span title={node.path}>{node.name}</span>{/if}
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

<div class="bar">
  <span>Árbol de la carpeta de trabajo · solo lectura</span>
  <span>Archivos de la carpeta de trabajo · Markdown editable</span>
  <button class="btn" disabled={loading || !store.connected} onclick={() => load(taskId)}>Recargar</button>
</div>
{#if error}
  <p role="alert">No se pudo leer el árbol: {error}</p>
{:else if loading && !paths.length}
  <p>Cargando los ficheros…</p>
{:else if !tree.length}
  <p>Sin ficheros en la carpeta de trabajo.</p>
{:else}
  {#if truncated}<p>Lista parcial. Se alcanzó el límite de ficheros.</p>{/if}
  <div class="tree" aria-label="Ficheros de la carpeta de trabajo">{@render branch(tree)}</div>
{/if}
{#if selected}
  <section class="editor" aria-label={`Editor Markdown ${selected}`}>
    <h3>{selected}</h3>
    <textarea aria-label="Contenido Markdown" bind:value={content} oninput={() => { globalThis.localStorage?.setItem(markdownDraftKey(taskId, selected), content); }}></textarea>
    <div><button class="btn" disabled={saving || !store.connected || !channelId} onclick={save}>Guardar Markdown</button><button class="btn" type="button" onclick={() => open(selected)}>Recargar del worktree</button></div>
    {#if editorNotice}<p role="status">{editorNotice}</p>{/if}{#if editorError}<p role="alert">{editorError}</p>{/if}
  </section>
{/if}

<style>
  .bar { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  .bar span, p { color: var(--muted); font-size: 13px; margin: 0; }
  p[role='alert'] { color: var(--red); }
  .tree { overflow: auto; min-height: 0; flex: 1; font: 13px/1.65 var(--mono); overflow-wrap: anywhere; }
  ul { list-style: none; padding-left: 1em; margin: 0; }
  .tree > ul { padding-left: 0; }
  summary { cursor: pointer; color: var(--soft); }
  .file { border: 0; padding: 0; color: var(--accent); background: transparent; font: inherit; cursor: pointer; }
  .editor { display: grid; gap: 8px; min-height: 0; }
  .editor h3 { margin: 0; font-size: 14px; }
  textarea { min-height: 180px; resize: vertical; font: 13px/1.5 var(--mono); }
</style>
