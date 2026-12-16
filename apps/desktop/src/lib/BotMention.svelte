<script lang="ts">
  import Mascot from './Mascot.svelte';
  import { lookFor } from './look';
  import type { Bot } from './types';

  let { bot, onOpen }: { bot: Bot; onOpen: () => void } = $props();
  const look = $derived(lookFor(bot));
</script>

<button
  class="bot-mention"
  type="button"
  aria-label="Abrir el chat con {bot.name}"
  style:--bot-accent={look.color}
  onclick={onOpen}
>
  <span aria-hidden="true"><Mascot {...look} state="idle" size={18} pad={0} still /></span>
  {bot.name}
</button>

<style>
  .bot-mention {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    vertical-align: baseline;
    border: 0;
    border-radius: 999px;
    padding: 1px 5px;
    background: var(--surface);
    color: var(--bot-accent, var(--text-strong));
    font: inherit;
    font-weight: 800;
    line-height: 1.4;
    cursor: pointer;
    box-decoration-break: clone;
  }
  .bot-mention:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
</style>
