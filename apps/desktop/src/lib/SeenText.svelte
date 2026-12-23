<script lang="ts">
  // Un texto tal cual, con lo que no se ve escrito como código y resaltado.
  import { visibleParts } from './hidden-text';
  let { text }: { text: string } = $props();
</script>

{#each visibleParts(text) as part, i (i)}{#if part.hidden}<mark title="Carácter que no se ve en el texto">{part.text}</mark>{:else}{part.text}{/if}{/each}

<style>
  mark { padding: 0 3px; border-radius: 4px; background: var(--red); color: var(--on-accent); font: 600 0.8em var(--mono); }
</style>
