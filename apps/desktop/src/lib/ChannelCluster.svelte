<script lang="ts">
  import Mascot from './Mascot.svelte';
  import { lookFor } from './look';
  import { clusterLayout } from './sidebar';
  import type { Bot } from './types';

  let { bots, size = 42 }: { bots: Bot[]; size?: number } = $props();
  const layout = $derived(clusterLayout(bots.length));
</script>

<span class="cluster" data-cells={layout.cells} style:--k={size / 42} aria-hidden="true">
  {#each bots.slice(0, layout.visible) as bot (bot.id)}
    <span class="cell">
      <Mascot {...lookFor(bot)} state="idle" still size={(layout.cells === 1 ? 34 : 19) * (size / 42)} pad={0} />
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
    width: calc(42px * var(--k));
    height: calc(42px * var(--k));
    flex: none;
    vertical-align: middle;
  }
  .cell {
    position: absolute;
    display: grid;
    place-items: center;
    width: calc(21px * var(--k));
    height: calc(21px * var(--k));
    left: 0;
    top: 0;
    border-radius: 50%;
    background: var(--cluster-halo, var(--bg-dark));
    box-shadow: 0 0 0 1px var(--cluster-halo, var(--bg-dark));
  }
  .cell:nth-child(2) { left: calc(21px * var(--k)); }
  .cell:nth-child(3) { top: calc(21px * var(--k)); }
  .cell:nth-child(4) { left: calc(21px * var(--k)); top: calc(21px * var(--k)); }
  .cluster[data-cells='1'] .cell {
    inset: calc(3px * var(--k));
    width: calc(36px * var(--k));
    height: calc(36px * var(--k));
  }
  .cluster[data-cells='2'] .cell:first-child { left: calc(2px * var(--k)); top: calc(2px * var(--k)); }
  .cluster[data-cells='2'] .cell:nth-child(2) { left: calc(19px * var(--k)); top: calc(19px * var(--k)); }
  .cluster[data-cells='3'] .cell:first-child { left: calc(10px * var(--k)); }
  .cluster[data-cells='3'] .cell:nth-child(2) { left: 0; top: calc(19px * var(--k)); }
  .cluster[data-cells='3'] .cell:nth-child(3) { left: calc(21px * var(--k)); top: calc(19px * var(--k)); }
  .extra, .empty {
    color: var(--text-strong);
    font-weight: 900;
    font-size: max(9px, calc(10px * var(--k)));
    overflow: hidden;
  }
  .empty { inset: calc(10px * var(--k)); }
</style>
