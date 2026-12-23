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

<div class="overlay help">
  <button class="backdrop" tabindex="-1" aria-label="Cerrar" onclick={close}></button>
  <div class="panel" role="dialog" aria-modal="true" aria-labelledby="shortcuts-title"
    aria-describedby={fromMessage ? 'shortcuts-return' : undefined}>
    <header>
      <h2 id="shortcuts-title">Atajos de teclado</h2>
      <button class="x" bind:this={closeBtn} aria-label="Cerrar" onclick={close}><svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M6 6l12 12 M18 6L6 18" /></svg></button>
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
    animation: fade-in var(--t-2) backwards;
  }
  .panel {
    position: relative;
    width: min(620px, 92vw);
    max-height: 80vh;
    overflow-y: auto;
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--r-4);
    padding: 20px 26px 26px;
    animation: dialog-in var(--t-3) var(--ease-spring) backwards;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-inline-end: -8px;
  }
  h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 800;
    color: var(--text-strong);
  }
  .x {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    padding: 0;
    border: 0;
    border-radius: 11px;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
    transition: background-color var(--t-1), color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .x:hover { background: var(--neutral-tint); color: var(--text-strong); }
  .x:active { transform: scale(0.9); }
  p {
    margin: 10px 0 0;
    color: var(--text);
    font-size: 14px;
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    align-items: baseline;
    gap: 14px 20px;
    margin: 18px 0 0;
  }
  dt { text-align: right; }
  dd {
    margin: 0;
    color: var(--text);
    font-size: 14px;
    line-height: 1.45;
  }
  kbd {
    display: inline-block;
    font-family: var(--mono);
    font-size: 12px;
    padding: 4px 8px;
    border: 1px solid var(--line);
    border-bottom-width: 2px;
    border-radius: 7px;
    color: var(--text);
    background: var(--bg-dark);
    white-space: nowrap;
  }
  @media (max-width: 560px) {
    .panel { padding: 16px 18px 22px; }
    dl { grid-template-columns: minmax(0, 1fr); gap: 4px; }
    dt { text-align: left; }
    dd { margin-bottom: 12px; }
  }
</style>
