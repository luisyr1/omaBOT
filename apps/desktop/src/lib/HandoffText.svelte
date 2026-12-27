<!-- Lo que se pide en una cesión del navegador (#1607): la frase del daemon con el dominio
     comprobado destacado y qué ve el bot mientras. El plazo va aparte (`HandoffTime`). -->
<script lang="ts">
  import { handoffText, type HandoffQuestion } from './browser-handoff';
  import { hiddenParts } from './inbox';

  let { question }: { question: HandoffQuestion } = $props();
  const text = $derived(handoffText(question));
</script>

{#snippet marked(piece: string)}{#each hiddenParts(piece) as part, i (i)}{#if part.hidden}<mark title="Carácter oculto o de dirección">{part.text}</mark>{:else}{part.text}{/if}{/each}{/snippet}

<p class="ask">{@render marked(text.before)}{#if text.site}<strong class="site" title="Dirección comprobada por omaBOT">{text.site}</strong>{/if}{@render marked(text.after)}</p>
{#if text.privacy}
  <p class="privacy">
    <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10c2.4 3.2 5.4 4.8 9 4.8s6.6-1.6 9-4.8M6.2 13.2 4.6 16M12 14.8V18M17.8 13.2l1.6 2.8" /></svg>
    {text.privacy}
  </p>
{/if}
<style>
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .ask {
    color: var(--text);
    font-size: 16px;
    font-weight: 600;
    line-height: 1.5;
  }
  .site {
    color: var(--text-strong);
    font-weight: 900;
  }
  .privacy {
    display: flex;
    align-items: center;
    gap: 9px;
    color: var(--green);
    font-size: 14px;
    font-weight: 700;
  }
  svg { flex: none; }
  mark {
    padding: 0 2px;
    border-radius: 3px;
    background: var(--error-wash);
    color: var(--red);
    font-family: var(--mono);
  }
</style>
