<script lang="ts">
  import type { SkillDraft } from './types';

  let { draft }: { draft: SkillDraft } = $props();
  const changes = $derived(draft.previous ? [
    { label: 'Descripción', before: draft.previous.description, after: draft.description },
    { label: 'Procedimiento', before: draft.previous.body, after: draft.body },
  ].filter((field) => field.before !== field.after) : []);
</script>

<div class="preview">
  <strong>{draft.name}</strong>
  {#if draft.previous}
    <p>Al aceptar se sustituye el SKILL.md de la biblioteca.</p>
    {#each changes as field (field.label)}
      <p>{field.label}</p>
      <pre class="removed" aria-label="Versión anterior">{field.before.split('\n').map((line) => `− ${line}`).join('\n')}</pre>
      <pre class="added" aria-label="Versión propuesta">{field.after.split('\n').map((line) => `+ ${line}`).join('\n')}</pre>
    {:else}
      <p>No hay cambios visibles en la descripción ni en el procedimiento.</p>
    {/each}
  {:else}
    <p>{draft.description}</p>
    <pre>{draft.body}</pre>
  {/if}
</div>

<style>
  .preview { margin: 0.4rem 0; min-width: 0; }
  p { margin: 0.4rem 0; overflow-wrap: anywhere; }
  pre {
    margin: 0.3rem 0;
    padding: 0.5rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 20rem;
    overflow: auto;
  }
  .removed { border-inline-start: 2px solid var(--red); }
  .added { border-inline-start: 2px solid var(--green); }
</style>
