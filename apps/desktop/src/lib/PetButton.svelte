<script lang="ts">
  import Mascot from './Mascot.svelte';
  import { lookFor, nameOf } from './look';
  import type { Bot, BotState } from './types';

  let { bot, state: botState, size, pad, still = false }: {
    bot: Bot; state: BotState; size: number; pad: number; still?: boolean;
  } = $props();

  let reaction = $state(0);
  let show = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  function pet() {
    // Solo en esta vista. No cambia el estado del bot ni llama al daemon.
    clearTimeout(timer);
    reaction++;
    show = true;
    timer = setTimeout(() => (show = false), 850);
  }

  $effect(() => () => clearTimeout(timer));
</script>

<button type="button" class="pet" aria-label="Acariciar a {nameOf(bot)}" title="Acariciar a {nameOf(bot)}" onclick={pet}>
  <span aria-hidden="true"><Mascot {...lookFor(bot)} state={botState} {size} {pad} {still} /></span>
  {#if show}
    {#key reaction}
      <span class="heart" aria-hidden="true">♥</span>
    {/key}
  {/if}
</button>
<span class="sr-only" role="status">{show ? '¡Gracias por la caricia!' : ''}</span>

<style>
  .pet {
    position: relative;
    flex: none;
    display: block;
    padding: 0;
    border: 0;
    border-radius: 16px;
    background: transparent;
    cursor: pointer;
  }
  .pet:focus-visible {
    outline: 2px solid var(--text-strong);
    outline-offset: -2px;
  }
  .heart {
    position: absolute;
    inset-block-start: 10%;
    inset-inline-end: 8%;
    display: grid;
    place-items: center;
    width: 1.65rem;
    height: 1.65rem;
    border: 2px solid var(--text-strong);
    border-radius: 50%;
    background: var(--surface);
    color: var(--text-strong);
    font-size: 1rem;
    pointer-events: none;
    animation: pet-heart 850ms ease-out both;
  }
  @keyframes pet-heart {
    0% { transform: translateY(3px) scale(0.75); }
    30% { transform: translateY(-4px) scale(1.05); }
    75% { opacity: 1; }
    100% { transform: translateY(-12px); opacity: 0; }
  }
  @media (prefers-reduced-motion: reduce) {
    .heart { animation: none; }
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
