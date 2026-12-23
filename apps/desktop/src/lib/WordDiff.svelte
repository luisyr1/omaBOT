<script lang="ts">
  // Un lado de un cambio: lo de antes, tachado, o lo nuevo. En un texto largo solo se tacha o se resalta lo que cambia.
  import { wordChanges } from './document-format';
  import SeenText from './SeenText.svelte';
  let { before, after, side }: { before: string; after: string; side: 'before' | 'after' } = $props();
  const text = $derived(side === 'before' ? before : after);
  const parts = $derived.by(() => {
    const whole = [{ text, changed: side === 'before' }];
    if (!before || !after || Math.max(before.length, after.length) <= 60) return whole;
    const changes = wordChanges(before, after);
    if (!changes) return whole;
    const found: { text: string; changed: boolean }[] = [];
    let at = 0;
    for (const change of changes) {
      found.push({ text: before.slice(at, change.at), changed: false }, { text: side === 'before' ? before.slice(change.at, change.at + change.removed) : change.inserted, changed: true });
      at = change.at + change.removed;
    }
    return [...found, { text: before.slice(at), changed: false }].filter((part) => part.text);
  });
</script>

{#each parts as part, i (i)}{#if part.changed}<span class={side}><SeenText text={part.text} /></span>{:else}<SeenText text={part.text} />{/if}{/each}

<style>
  .before { color: var(--soft); text-decoration: line-through; text-decoration-color: var(--red); }
  .after { border-radius: 3px; background: color-mix(in srgb, var(--green) 30%, transparent); font-weight: 700; }
</style>
