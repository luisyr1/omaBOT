<script lang="ts">
  import Mascot from './Mascot.svelte';
  import { lookFor } from './look';
  import { clusterLayout } from './sidebar';
  import type { Bot } from './types';

  let { bots }: { bots: Bot[] } = $props();
  const layout = $derived(clusterLayout(bots.length));
</script>

<span class="cluster" data-cells={layout.cells} aria-hidden="true">
  {#each bots.slice(0, layout.visible) as bot (bot.id)}
    <span class="cell">
      <Mascot {...lookFor(bot)} state="idle" still size={layout.cells === 1 ? 34 : 19} pad={0} />
    </span>
  {/each}
  {#if layout.extra}
    <span class="cell extra">+{layout.extra}</span>
  {:else if !layout.cells}
    <span class="cell empty">#</span>
  {/if}
</span>

<style>
  .cluster {
    position: relative;
    display: inline-block;
    width: 42px;
    height: 42px;
    flex: none;
    vertical-align: middle;
  }
  .cell {
    position: absolute;
    display: grid;
    place-items: center;
    width: 21px;
    height: 21px;
    left: 0;
    top: 0;
    border-radius: 50%;
    background: var(--cluster-halo, var(--bg-dark));
    box-shadow: 0 0 0 1px var(--cluster-halo, var(--bg-dark));
  }
  .cell:nth-child(2) { left: 21px; }
  .cell:nth-child(3) { top: 21px; }
  .cell:nth-child(4) { left: 21px; top: 21px; }
  .cluster[data-cells='1'] .cell {
    inset: 3px;
    width: 36px;
    height: 36px;
  }
  .cluster[data-cells='2'] .cell:first-child { left: 2px; top: 2px; }
  .cluster[data-cells='2'] .cell:nth-child(2) { left: 19px; top: 19px; }
  .cluster[data-cells='3'] .cell:first-child { left: 10px; }
  .cluster[data-cells='3'] .cell:nth-child(2) { left: 0; top: 19px; }
  .cluster[data-cells='3'] .cell:nth-child(3) { left: 21px; top: 19px; }
  .extra, .empty {
    color: var(--text-strong);
    font-weight: 900;
    font-size: 10px;
    overflow: hidden;
  }
  .empty { inset: 10px; }
</style>
