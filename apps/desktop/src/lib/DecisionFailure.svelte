<!--
  Por qué no salió una respuesta. Flota pegado a los botones de su petición (es hijo de su grupo, con
  `position: relative`): si ocupara sitio los movería, y el siguiente clic caería en otra parte. Recoge
  los clics que le caen encima y no tapa los botones de otra petición; si no cabe, se desplaza por dentro.
-->
<script lang="ts">
  import { HARMLESS } from './decision-guard';

  let { text, id, down = false, under = false, onclose }: {
    text: string;
    id?: string;
    /** Para lo que no es de una tarjeta a la vista: va en el primer hueco libre de lo que se ve. */
    down?: boolean;
    /** Cuelga por debajo de los botones: encima está la orden exacta, que con riesgo no se puede tapar. */
    under?: boolean;
    onclose?: () => void;
  } = $props();

  let box = $state<HTMLElement>();
  let room = $state(1000);
  /** Debajo no siempre cabe: con los botones al borde de lo visible, el aviso no se vería. */
  let below = $state(false);
  let shift = $state(6);
  /** Alto mínimo: dos líneas y su botón de cerrar. */
  const MIN = 44;
  const GAP = 10;

  /** Lo que se ve de la zona donde está el aviso. */
  function visible(spot: Element) {
    let [top, bottom] = [0, innerHeight];
    for (let el = spot.parentElement; el; el = el.parentElement) {
      if (!/auto|scroll|hidden|clip/.test(getComputedStyle(el).overflowY)) continue;
      const rect = el.getBoundingClientRect();
      [top, bottom] = [Math.max(top, rect.top), Math.min(bottom, rect.bottom)];
    }
    return { top, bottom };
  }

  /** Lo que no se puede tapar: los botones y la orden de otras peticiones y, de la propia, lo que cambia la decisión. */
  function untouchable(mine: Element | null) {
    const found: { top: number; bottom: number }[] = [];
    for (const el of document.querySelectorAll('[data-decision] :is(button, input, textarea, select, summary, a[href], pre)')) {
      if (el.matches(HARMLESS) || box!.contains(el)) continue;
      // Al colgar hacia abajo solo puede quedar tapada la respuesta escrita, no una casilla marcada.
      if (mine?.contains(el) && (!under || el.closest('form'))) continue;
      const { top, bottom, height } = el.getBoundingClientRect();
      if (height) found.push({ top, bottom });
    }
    return found;
  }

  /** Sitio libre hasta lo que no se puede tapar o hasta donde se deja de ver. */
  function measure() {
    const spot = box?.offsetParent;
    if (!box || !spot) return;
    const view = visible(spot);
    const taken = untouchable(down ? null : box.closest('[data-decision]'));
    const { top, bottom } = spot.getBoundingClientRect();
    if (down) {
      // Se queda con el primer hueco donde quepa entero o, si no lo hay, con el mayor.
      const need = box.scrollHeight + 2 + GAP;
      let [from, best] = [view.top, { at: view.top, size: 0 }];
      for (const next of [...taken.filter((el) => el.bottom > view.top && el.top < view.bottom).sort((a, b) => a.top - b.top), { top: view.bottom, bottom: view.bottom }]) {
        if (best.size < need && next.top - from > best.size) best = { at: from, size: next.top - from };
        from = Math.max(from, next.bottom);
      }
      room = best.size - GAP;
      shift = best.at + 6 - top;
      return;
    }
    const free = Math.min(view.bottom, ...taken.filter((el) => el.top >= bottom).map((el) => el.top)) - bottom - GAP;
    below = under && free >= MIN;
    room = below ? free : top - Math.max(view.top, ...taken.filter((el) => el.bottom <= top).map((el) => el.bottom)) - GAP;
  }

  $effect(() => {
    if (!text || !box) return;
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(box.closest('[data-decision]') ?? box.offsetParent?.parentElement ?? box);
    window.addEventListener('resize', measure);
    window.addEventListener('scroll', measure, { capture: true, passive: true });
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', measure);
      window.removeEventListener('scroll', measure, { capture: true });
    };
  });

  function close() {
    // Con el teclado, el foco vuelve a los botones que el aviso acompañaba.
    if (box?.contains(document.activeElement)) {
      [...(box.parentElement?.querySelectorAll<HTMLElement>('input, button, [tabindex]') ?? [])].find((el) => !box?.contains(el))?.focus();
    }
    onclose?.();
  }
</script>

{#if text}
  <div class="decision-failure" class:down class:below bind:this={box} style:max-height="{Math.max(MIN, room)}px" style:top={down ? `${shift}px` : undefined}>
    <p {id} role="alert">{text}</p>
    <button type="button" aria-label="Cerrar el aviso" onclick={close}><span aria-hidden="true">×</span></button>
  </div>
{/if}

<style>
  .decision-failure {
    position: absolute;
    z-index: 3;
    inset: auto 0 calc(100% + 6px);
    box-sizing: border-box;
    min-width: 0;
    overflow-y: auto;
    border: 1px solid var(--error-line);
    border-radius: var(--r-2);
    background: var(--error-bg);
    box-shadow: var(--lift-3);
    color: var(--error-text);
    animation: failure-in var(--t-2) var(--ease-out);
  }
  .below { inset: calc(100% + 6px) 0 auto; }
  .down { z-index: 7; inset: 6px 0 auto; }
  p {
    margin: 0;
    padding: 6px 42px 6px 12px;
    color: inherit;
    font-size: 13.5px;
    font-weight: 500;
    line-height: 1.4;
    white-space: normal;
    overflow-wrap: anywhere;
  }
  button {
    position: absolute;
    top: 0;
    right: 0;
    display: grid;
    place-items: center;
    width: 40px;
    min-width: 40px;
    height: 42px;
    min-height: 0;
    padding: 0;
    border: 0;
    border-radius: var(--r-2);
    background: transparent;
    color: inherit;
    font-size: 20px;
    line-height: 1;
    cursor: pointer;
  }
  button:hover { background: var(--error-wash); }
  button:focus-visible { outline: 2px solid var(--cyan); outline-offset: -2px; }
  /* Sin fundido: el texto se lee desde el primer fotograma. */
  @keyframes failure-in { from { transform: translateY(6px); } }
  @media (prefers-reduced-motion: reduce) { .decision-failure { animation: none; } }
</style>
