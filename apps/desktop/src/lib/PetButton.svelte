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

  let mascot: Mascot | undefined = $state();
  /** El foco que trae un clic no cuenta: esa reacción ya la da la mano. */
  let byPointer = false;

  function pet(e: MouseEvent) {
    // Solo en esta vista. No cambia el estado del bot ni llama al daemon.
    clearTimeout(timer);
    reaction++;
    show = true;
    timer = setTimeout(() => (show = false), 850);
    // Con el teclado no hay pulsación que la aplaste.
    if (e.detail === 0) mascot?.react('pet');
  }

  $effect(() => () => clearTimeout(timer));
</script>

<button type="button" class="pet" aria-label="Acariciar a {nameOf(bot)}" title="Acariciar a {nameOf(bot)}" onclick={pet}
  onpointerdown={() => (byPointer = true)} onblur={() => (byPointer = false)}
  onfocus={() => { if (!byPointer) mascot?.react('focus'); }}>
  <span aria-hidden="true"><Mascot bind:this={mascot} {...lookFor(bot)} state={botState} {size} {pad} {still} /></span>
  {#if show}
    {#key reaction}
      <span class="heart" aria-hidden="true" style:color={lookFor(bot).color}>♥</span>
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
    inset-block-start: 12%;
    inset-inline-end: 12%;
    font-size: 0.95rem;
    line-height: 1;
    pointer-events: none;
    animation: pet-heart 850ms var(--ease-out) both;
  }
  @keyframes pet-heart {
    0% { transform: translateY(6px) scale(0.4); opacity: 0; }
    25% { transform: translateY(-2px) scale(1.1); opacity: 1; }
    60% { opacity: 1; }
    100% { transform: translateY(-16px) scale(0.9); opacity: 0; }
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
