<!-- Cabecera de una sección de Ajustes: título, una frase y, a la derecha, cómo está ahora. -->
<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, hint = '', id, children }: { title: string; hint?: string; id?: string; children?: Snippet } = $props();
</script>

<div class="section-head">
  <div class="copy">
    <h2 {id}>{title}</h2>
    {#if hint}<p>{hint}</p>{/if}
  </div>
  {#if children}<div class="now">{@render children()}</div>{/if}
</div>

<style>
  .section-head { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 8px 16px; margin-bottom: 14px; }
  .copy { flex: 1 1 260px; min-width: 0; }
  h2 { margin: 0; color: var(--text-strong); font-size: 17px; overflow-wrap: anywhere; }
  p { margin: 3px 0 0; color: var(--muted); font-size: 13.5px; line-height: 1.45; }
  .now { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
</style>
