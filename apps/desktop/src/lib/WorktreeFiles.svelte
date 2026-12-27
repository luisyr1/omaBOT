<script lang="ts">
  import { api } from './api';
  import { language, t } from './i18n';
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
  let editorError = $state<{ action: 'open' | 'save'; error: string }>();
  let saved = $state(false);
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
    selected = path; editorError = undefined; saved = false;
    const stored = globalThis.localStorage?.getItem(markdownDraftKey(taskId, path));
    try { const result = await api.taskMarkdown(taskId, channelId, path); content = stored ?? result.content; savedHash = await hash(result.content); }
    catch (e) { editorError = { action: 'open', error: String(e) }; content = stored ?? ''; }
  }
  async function hash(value: string) {
    const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value));
    return [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('');
  }
  async function save() {
    if (!selected || !channelId) return;
    saving = true; editorError = undefined; saved = false;
    // Instantánea de lo que se envía: el usuario puede seguir editando o cambiar de fichero.
    const path = selected;
    const sent = content;
    const key = markdownDraftKey(taskId, path);
    globalThis.localStorage?.setItem(key, sent);
    try {
      const result = await api.saveTaskMarkdown(taskId, channelId, path, sent, savedHash || undefined);
      clearSavedDraft(globalThis.localStorage, key, sent);
      if (selected === path) { savedHash = result.content_hash; saved = true; }
    }
    catch (e) { if (selected === path) editorError = { action: 'save', error: String(e) }; }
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
  <span>{t('files.tree', {}, $language)}</span>
  <span>{t('files.editable', {}, $language)}</span>
  <button class="btn" disabled={loading || !store.connected} onclick={() => load(taskId)}>{t('files.reload', {}, $language)}</button>
</div>
{#if error}
  <p role="alert">{t('files.readError', { error }, $language)}</p>
{:else if loading && !paths.length}
  <p>{t('files.loading', {}, $language)}</p>
{:else if !tree.length}
  <p>{t('files.empty', {}, $language)}</p>
{:else}
  {#if truncated}<p>{t('files.partial', {}, $language)}</p>{/if}
  <div class="tree" aria-label={t('files.label', {}, $language)}>{@render branch(tree)}</div>
{/if}
{#if selected}
  <section class="editor" aria-label={t('files.editor', { path: selected }, $language)}>
    <h3>{selected}</h3>
    <textarea aria-label={t('files.content', {}, $language)} bind:value={content} oninput={() => { globalThis.localStorage?.setItem(markdownDraftKey(taskId, selected), content); }}></textarea>
    <div>
      <button class="btn" disabled={saving || !store.connected || !channelId} onclick={save}>{t('files.save', {}, $language)}</button>
      <button class="btn" type="button" onclick={() => open(selected)}>{t('files.reloadFile', {}, $language)}</button>
    </div>
    {#if saved}<p role="status">{t('files.saved', {}, $language)}</p>{/if}
    {#if editorError}
      <p role="alert">{editorError.action === 'open'
        ? t('files.openError', { error: editorError.error }, $language)
        : t('files.saveError', { error: editorError.error }, $language)}</p>
    {/if}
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
