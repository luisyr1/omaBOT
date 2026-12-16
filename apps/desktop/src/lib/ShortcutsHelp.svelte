<script lang="ts">
  // Hoja de atajos de teclado (Ctrl+/ o ?, #130).
  import { onMount, tick } from 'svelte';
  import { SHORTCUTS } from './palette';
  import { store } from './store.svelte';

  let closeBtn: HTMLButtonElement | undefined = $state();
  let fromMessage = $state(false);
  onMount(() => {
    const trigger = document.activeElement;
    fromMessage = trigger?.id === 'msg';
    closeBtn?.focus();
    return () => {
      // Ctrl+K puede haber llevado el foco a la paleta.
      void tick().then(() => {
        if (trigger instanceof HTMLElement && trigger.isConnected && document.activeElement === document.body) {
          trigger.focus();
        }
      });
    };
  });

  function close() {
    store.helpOpen = false;
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
    }
  }}
/>

<div class="overlay">
  <button class="backdrop" tabindex="-1" aria-label="Cerrar" onclick={close}></button>
  <div class="panel" role="dialog" aria-modal="true" aria-labelledby="shortcuts-title"
    aria-describedby={fromMessage ? 'shortcuts-return' : undefined}>
    <header>
      <h2 id="shortcuts-title">Atajos de teclado</h2>
      <button class="x" bind:this={closeBtn} aria-label="Cerrar" onclick={close}>×</button>
    </header>
    {#if fromMessage}
      <p id="shortcuts-return">Pulsa <kbd>Esc</kbd> para seguir escribiendo tu mensaje.</p>
    {/if}
    <dl>
      {#each SHORTCUTS as s (s.keys)}
        <dt><kbd>{s.keys}</kbd></dt>
        <dd>{s.what}</dd>
      {/each}
    </dl>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: grid;
    place-items: center;
  }
  .backdrop {
    position: absolute;
    inset: 0;
    border: 0;
    padding: 0;
    background: var(--overlay);
    cursor: default;
  }
  .panel {
    position: relative;
    width: min(620px, 92vw);
    max-height: 80vh;
    overflow-y: auto;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: 16px;
    padding: 18px 22px 22px;
    box-shadow: 0 24px 60px var(--shadow-deep);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h2 {
    margin: 0;
    font-size: 18px;
    color: var(--text-strong);
  }
  .x {
    border: 0;
    background: transparent;
    font-size: 24px;
    color: var(--muted);
    cursor: pointer;
  }
  p {
    margin: 10px 0 0;
    color: var(--text);
    font-size: 14px;
  }
  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 10px 18px;
    margin: 16px 0 0;
  }
  dt {
    text-align: right;
  }
  dd {
    margin: 0;
    color: var(--text);
    font-size: 14px;
    line-height: 1.4;
  }
  kbd {
    font-family: var(--mono);
    font-size: 12px;
    padding: 3px 7px;
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 6px;
    color: var(--soft);
    background: var(--bg-dark);
    white-space: nowrap;
  }
</style>
