<script lang="ts">
  // Barra de una propuesta por decidir, en la hoja y en la presentación: por qué cambio vas, saltar al anterior o al
  // siguiente, y decidirlos todos después de verlos juntos. Cada propuesta estrena barra (`{#key}`).
  import { tick } from 'svelte';
  import { guardDecisions } from './decision-guard';
  import SeenText from './SeenText.svelte';
  import WordDiff from './WordDiff.svelte';

  interface Item { id: number; name: string; conflict: boolean; /** Lo aprobado que cambiaría: va con su nombre en «Aceptar todo». */ approved?: string }
  let { items, current, message = '', warning = '', keeps, allowAll = true, detail, onstep, onall, onundo }: {
    /** Lo que falta por decidir, en orden. */
    items: readonly Item[];
    current?: number;
    message?: string;
    /** Algo que conviene saber antes de decidir. */
    warning?: string;
    /** Qué pasa si te arrepientes de aceptarlos todos. */
    keeps: string;
    /** Sin saber qué leyó el bot no se aceptan todos de golpe. */
    allowAll?: boolean;
    detail: (id: number) => { before: string; after: string; notes: string[]; gone?: boolean };
    onstep: (by: 1 | -1) => void;
    onall: (ids: number[], accept: boolean) => void;
    onundo?: () => void;
  } = $props();
  const uid = $props.id();
  const PAGE = 100;

  const at = $derived(items.findIndex((item) => item.id === current));
  const ready = $derived(items.filter((item) => !item.conflict));
  let asking = $state.raw<{ accept: boolean; seen: string; ids: number[]; list: { item: Item; before: string; after: string; notes: string[]; gone?: boolean }[] } | null>(null);
  let shown = $state(PAGE);
  let changed = $state(false);
  let panel: HTMLElement | undefined = $state();
  let bar: HTMLElement | undefined = $state();

  const mark = (list: readonly Item[]) => list.map((item) => `${item.id}${item.conflict ? '!' : ''}${item.approved ?? ''}`).join();
  async function ask(accept: boolean) {
    const chosen = accept ? ready : items;
    const list = chosen.map((item) => ({ item, ...detail(item.id) }));
    // Lo que trae algo que no se ve va delante: es lo que no se puede pasar por alto.
    if (accept) list.sort((a, b) => Number(b.notes.length > 0) - Number(a.notes.length > 0));
    changed = false;
    shown = PAGE;
    asking = { accept, seen: mark(items), ids: chosen.map((item) => item.id), list };
    await tick();
    // Al panel, no a su botón: un segundo Intro no puede confirmar lo que aún no se ha leído.
    panel?.focus();
  }
  async function cancel() {
    const accept = asking?.accept;
    asking = null;
    await tick();
    bar?.querySelector<HTMLElement>(accept ? '[data-all="yes"]' : '[data-all="no"]')?.focus();
  }
  // Se confirma lo que se ha enseñado: si algo cambia mientras tanto, hay que volver a mirarlo.
  $effect(() => {
    if (asking && mark(items) !== asking.seen) { asking = null; changed = true; }
  });
  function confirm() {
    if (!asking) return;
    const { ids, accept } = asking;
    asking = null;
    onall(ids, accept);
  }
  const approved = $derived(asking?.accept ? [...new Set(asking.list.flatMap(({ item }) => item.approved ?? []))] : []);
  const flagged = $derived(asking?.list.filter((entry) => entry.notes.length).length ?? 0);
  const count = (n: number) => (n === 1 ? '1 cambio' : `${n} cambios`);
</script>

<section class="proposal-bar" aria-label="Propuesta del bot por decidir" bind:this={bar}>
  {#if items.length}
    <div class="line">
      <div class="steps" role="group" aria-label="Ir de un cambio a otro">
        <button type="button" aria-label="Cambio anterior" title="Anterior (Mayús+F8)" onclick={() => onstep(-1)}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 15l6-6 6 6" /></svg></button>
        <span class="count">{at >= 0 ? `${at + 1} de ${items.length}` : count(items.length)}</span>
        <button type="button" aria-label="Cambio siguiente" title="Siguiente (F8)" onclick={() => onstep(1)}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6" /></svg></button>
      </div>
      <p class="said" role="status">{message || (at >= 0 ? `Cambio del bot: ${items[at].name}` : 'El bot propone cambios. F8 lleva de uno a otro.')}</p>
      {#if onundo}<button class="btn quiet" type="button" onclick={onundo}>Deshacer</button>{/if}
      <div class="all" use:guardDecisions data-decision={`${uid} todo`}>
        <button class="btn quiet" type="button" data-all="no" aria-expanded={asking?.accept === false ? true : undefined} onclick={() => ask(false)}>Rechazar todo</button>
        {#if allowAll}<button class="btn" type="button" data-all="yes" aria-expanded={asking?.accept ? true : undefined} disabled={!ready.length} onclick={() => ask(true)}>Aceptar todo</button>{/if}
      </div>
    </div>
  {:else}
    <div class="line"><p class="said done" role="status">{message}</p>{#if onundo}<button class="btn quiet" type="button" onclick={onundo}>Deshacer</button>{/if}</div>
  {/if}
  {#if items.length && warning}<p class="warn">{warning}</p>{/if}
  {#if changed}<p class="warn" role="alert">Algo ha cambiado mientras decidías y no se ha aplicado nada. Vuelve a mirarlo.</p>{/if}
  {#if asking}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="confirm" role="alertdialog" tabindex="-1" bind:this={panel} aria-labelledby={`${uid}-ask`} aria-describedby={`${uid}-keeps${approved.length ? ` ${uid}-approved` : ''}`}
      data-decision={`${uid} confirmar ${asking.accept} ${asking.seen}`} use:guardDecisions
      onkeydown={(event) => { if (event.key === 'Escape') { event.stopPropagation(); void cancel(); } }}>
      <h5 id={`${uid}-ask`}>¿{asking.accept ? 'Aceptar' : 'Rechazar'} {asking.ids.length === 1 ? 'el cambio que queda' : `los ${asking.ids.length} cambios`}?</h5>
      <p id={`${uid}-keeps`}>
        {asking.accept ? keeps : 'Todo se queda como está ahora.'}
        {#if asking.accept && items.length > ready.length}{items.length - ready.length === 1 ? 'El que está en conflicto no se toca.' : `Los ${items.length - ready.length} en conflicto no se tocan.`}{/if}
        {#if asking.accept && flagged}<strong>{flagged === 1 ? 'Uno tiene algo' : `${flagged} tienen algo`} en lo que conviene fijarse: va primero.</strong>{/if}
      </p>
      {#if approved.length}<p class="warn" id={`${uid}-approved`}><strong>{approved.length === 1 ? 'Cambia una diapositiva que tienes aprobada' : `Cambia ${approved.length} diapositivas que tienes aprobadas`}:</strong> {approved.join('; ')}. Lo aprobado se conserva y podrás volver a ello.</p>{/if}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <ul tabindex="0" aria-label="Cambios que se van a decidir">
        {#each asking.list.slice(0, shown) as { item, before, after, notes, gone } (item.id)}
          <li><strong>{item.name}</strong> <span>{#each notes as note (note)}<small><SeenText text={note} /></small>{/each}
            {#if before}<del><WordDiff {before} {after} side="before" /></del>{/if} {#if after}<ins class:long={after.length > 60}><WordDiff {before} {after} side="after" /></ins>{:else}<em>{gone ? 'se quita' : 'queda vacío'}</em>{/if}</span></li>
        {/each}
      </ul>
      <div class="end">
        {#if asking.list.length > shown}<button class="btn quiet" type="button" aria-expanded="false" onclick={() => (shown += PAGE)}>Ver más ({asking.list.length - shown})</button>{/if}
        <button class="btn quiet" type="button" onclick={cancel}>Cancelar</button>
        <button class="btn primary" type="button" data-all="confirm" onclick={confirm}>{asking.accept ? 'Sí, aceptar' : 'Sí, rechazar'} {count(asking.ids.length)}</button>
      </div>
    </div>
  {/if}
</section>

<style>
  .proposal-bar { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; padding: 6px 8px; border-radius: 14px; background: color-mix(in srgb, var(--purple) 13%, var(--surface)); box-shadow: var(--edge), var(--lift-2); font-size: 14px; }
  .line { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 12px; min-width: 0; }
  .steps { display: flex; align-items: center; gap: 2px; }
  .steps button { display: grid; place-items: center; width: 32px; height: 32px; padding: 0; border: 0; border-radius: 9px; background: transparent; color: var(--text-strong); cursor: pointer; }
  .steps button:hover { background: var(--neutral-tint); }
  .steps svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-width: 2.2; stroke-linecap: round; stroke-linejoin: round; }
  .count { min-width: 4.2rem; color: var(--text-strong); font-weight: 700; font-variant-numeric: tabular-nums; text-align: center; }
  p { margin: 0; }
  .said { flex: 1 1 9rem; min-width: 0; color: var(--text); overflow-wrap: anywhere; }
  .done { padding: 5px 8px; }
  .all { display: flex; gap: 4px; margin-inline-start: auto; }
  .warn { padding: 6px 10px; border-radius: 9px; background: var(--warning-wash); color: var(--text-strong); font-size: 13.5px; }
  .confirm { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; padding: 12px 14px; border-radius: 10px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); color: var(--text); animation: in var(--t-3) var(--ease-out); }
  .confirm:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
  h5 { margin: 0; color: var(--text-strong); font-size: 16px; font-weight: 700; }
  strong { color: var(--text-strong); }
  ul { display: grid; gap: 1px; max-height: min(34vh, 280px); margin: 0; padding: 0; overflow: auto; list-style: none; }
  li { display: grid; grid-template-columns: 10.5rem minmax(0, 1fr); gap: 2px 12px; padding: 6px 2px; border-top: 1px solid var(--line); }
  li strong { overflow-wrap: anywhere; }
  li strong::first-letter { text-transform: uppercase; }
  li span { min-width: 0; overflow-wrap: anywhere; white-space: pre-line; }
  /* Lo tacha `WordDiff`: entero, o solo lo que cambia en un texto largo. */
  del { color: var(--soft); text-decoration: none; }
  ins { color: var(--text-strong); font-weight: 650; text-decoration: none; }
  ins.long { display: block; font-weight: 500; }
  small { display: block; width: fit-content; margin-bottom: 3px; padding: 2px 7px; border-radius: 6px; background: var(--warning-wash); color: var(--text-strong); font-size: 13px; }
  .end { display: flex; justify-content: flex-end; flex-wrap: wrap; gap: 6px; }
  @media (max-width: 600px) { li { grid-template-columns: minmax(0, 1fr); } }
  @keyframes in { from { opacity: 0; transform: translateY(-6px); } }
  @media (prefers-reduced-motion: reduce) { .confirm { animation: none; } }
</style>
