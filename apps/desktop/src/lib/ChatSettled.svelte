<!-- Una pregunta ya resuelta: su tarjeta se pliega a esta línea, que se despliega para releerla. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { EASE_OUT, canMove } from './chat-follow';
  import type { SettledQuestion } from './chat-layout';
  import { lookFor, nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import { store } from './store.svelte';

  let { item }: { item: SettledQuestion } = $props();
  const bot = $derived(store.botById(item.botId));

  /** Al devolverle el navegador se alegra y vuelve a lo suyo. */
  let cheering = $state(untrack(() => !!item.cheer));
  $effect(() => {
    if (!cheering) return;
    const timer = setTimeout(() => (cheering = false), 3600);
    return () => clearTimeout(timer);
  });

  /** La sombra de la tarjeta encoge hasta la línea. Se quita sola. */
  function fold(ghost: HTMLElement) {
    const own = ghost.parentElement?.offsetHeight ?? 0;
    if (!own || item.height <= own || !canMove()) {
      ghost.remove();
      return;
    }
    ghost.animate(
      [{ transform: `scaleY(${item.height / own})`, opacity: 1 }, { opacity: 0.8, offset: 0.7 }, { transform: 'none', opacity: 0 }],
      { duration: 320, easing: EASE_OUT },
    ).finished.then(() => ghost.remove(), () => ghost.remove());
  }
</script>

<div class="settled {item.tone}">
  <span class="ghost" aria-hidden="true" use:fold></span>
  <details>
    <summary>
      {#if item.cheer}<Mascot {...lookFor(bot)} state={cheering ? 'celebrating' : 'idle'} size={34} pad={2} still={!cheering} />{/if}
      <svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"><path d={item.tone === 'no' ? 'M7 7l10 10M17 7L7 17' : 'M5 12.5l4.5 4.5L19 7.5'} /></svg>
      <span class="result">{item.result}</span>
      <span class="what">{item.what}</span>
    </summary>
    <p><Mascot {...lookFor(bot)} state="idle" size={20} pad={0} still /> <strong>{nameOf(bot)}</strong> · {item.what}</p>
  </details>
</div>

<style>
  .settled {
    position: relative;
    display: flex;
    justify-content: center;
    color: var(--muted);
    font-size: 13px;
  }
  .ghost {
    position: absolute;
    inset: 0;
    border-radius: var(--r-1);
    background: var(--surface);
    transform-origin: top;
    pointer-events: none;
  }
  details {
    position: relative;
    min-width: 0;
    max-width: 100%;
    animation: settle var(--t-3) var(--ease-out);
  }
  summary {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    min-height: 32px;
    padding: 4px 12px;
    border-radius: 999px;
    list-style: none;
    cursor: pointer;
    transition: background var(--t-1);
  }
  summary::-webkit-details-marker { display: none; }
  summary:hover { background: var(--surface); }
  svg { flex: none; }
  .yes svg { color: var(--green); }
  .no svg { color: var(--red); }
  .result {
    flex: none;
    max-width: 60%;
    color: var(--text);
    font-weight: 700;
    overflow-wrap: anywhere;
  }
  .what {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  details[open] .what { visibility: hidden; }
  p {
    margin: 4px 0 0;
    padding: 12px 16px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
    color: var(--soft);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  @keyframes settle {
    from { opacity: 0; transform: translateY(8px); }
  }
  @media (prefers-reduced-motion: reduce) {
    details { animation: none; }
  }
</style>
