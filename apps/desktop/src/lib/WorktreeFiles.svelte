<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import { fileTree, type FileNode } from './worktree-panel';

  let { taskId }: { taskId: string } = $props();
  let paths = $state<string[]>([]);
  let truncated = $state(false);
  let loading = $state(true);
  let error = $state('');
  const tree = $derived(fileTree(paths));

  $effect(() => { void load(taskId); });

  async function load(id: string) {
    loading = true;
    error = '';
    try {
      ({ paths, truncated } = await api.taskWorktreeFiles(id));
    } catch (e) {
      paths = [];
      error = String(e);
    } finally {
      loading = false;
    }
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
          <span title={node.path}>{node.name}</span>
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

<div class="bar">
  <span>Árbol de la carpeta de trabajo · solo lectura</span>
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

<style>
  .bar { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  .bar span, p { color: var(--muted); font-size: 13px; margin: 0; }
  p[role='alert'] { color: var(--red); }
  .tree { overflow: auto; min-height: 0; flex: 1; font: 13px/1.65 var(--mono); overflow-wrap: anywhere; }
  ul { list-style: none; padding-left: 1em; margin: 0; }
  .tree > ul { padding-left: 0; }
  summary { cursor: pointer; color: var(--soft); }
</style>
