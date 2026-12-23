<script lang="ts">
  // Un cambio propuesto por el bot, en su sitio de la hoja o de la diapositiva: qué se pone, lo que no salta a la
  // vista dicho con palabras y dos botones. Si lo que hay ya no es lo que leyó el bot, solo se puede descartar.
  import type { Snippet } from 'svelte';
  import { guardDecisions } from './decision-guard';
  import SeenText from './SeenText.svelte';
  import WordDiff from './WordDiff.svelte';

  let { id, name, stamp, position = '', conflict = false, current = false, label = '', before = '', after = '', fresh = false, struck = false, code = false, end = false, out = false, result = '', notes = [], ondecide, onfocus, onleave, children }: {
    id: number; name: string;
    /** Identifica la petición para la guardia de pulsaciones: cambia si cambia lo que se enseña. */
    stamp: string;
    position?: string; conflict?: boolean; current?: boolean;
    /** Frase en lugar del texto nuevo, para una fila o una diapositiva entera. */
    label?: string;
    before?: string; after?: string;
    /** No había nada antes. */
    fresh?: boolean;
    /** Lo de antes también se enseña aquí, porque en su sitio no se ve entero. */
    struck?: boolean;
    code?: boolean;
    /** Un número va a la derecha, como en su columna. */
    end?: boolean;
    /** Algo entero que se quita. */
    out?: boolean; result?: string; notes?: string[];
    ondecide: (accept: boolean) => void; onfocus?: () => void; onleave?: () => void; children?: Snippet;
  } = $props();
  const uid = $props.id();
  const long = $derived(Math.max(before.length, after.length) > 120);
</script>

{#snippet told()}{#each notes as note (note)}<p class="note"><SeenText text={note} /></p>{/each}{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div class="change-box" class:conflict class:current class:whole={!!label} class:end class:out role="group" tabindex="-1" data-change={id} data-decision={stamp}
  aria-label={`Cambio ${position ? `${position}: ` : ''}${name}${conflict ? ', en conflicto' : ''}`} aria-describedby={`${uid}-told`}
  use:guardDecisions onfocusin={() => onfocus?.()} onkeydown={(event) => { if (event.key === 'Escape') { event.stopPropagation(); onleave?.(); } }}>
  <div class="what" id={`${uid}-told`}>
    <!-- Solo se desplaza el texto. Si es largo, los avisos van delante: quedan junto a los botones aunque la caja no quepa. -->
    {#if long}{@render told()}{/if}
    <div class="text">
    {#if conflict}<p class="clash">{@render children?.()}</p>{/if}
    {#if label}<p>{label}</p>
    {:else}
      {#if struck || conflict}<del class:code>{#if before}<SeenText text={before} />{:else}vacía{/if}</del>{:else if !fresh}<span class="sr-only">Se quita: {before || 'nada, estaba vacío'}. Se pone:</span>{/if}
      {#if after}<ins class:code class:long={after.length > 60}><WordDiff {before} {after} side="after" /></ins>{:else}<ins class="empty">queda vacío</ins>{/if}
    {/if}
    {#if !conflict}{@render children?.()}{/if}
    </div>
    {#if result}<small>{result}</small>{/if}
    {#if !long}{@render told()}{/if}
  </div>
  <div class="acts">
    {#if conflict}
      <button type="button" class="wide" aria-label={`Descartar la propuesta: ${name}`} onclick={() => ondecide(false)}>Dejar lo mío</button>
    {:else}
      <button type="button" class="yes" data-proposal-action aria-label={`Aceptar: ${name}`} title="Aceptar" aria-describedby={`${uid}-told`} onclick={() => ondecide(true)}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg></button>
      <button type="button" class="no" aria-label={`Rechazar: ${name}`} title="Rechazar" aria-describedby={`${uid}-told`} onclick={() => ondecide(false)}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7l10 10M17 7L7 17" /></svg></button>
    {/if}
  </div>
</div>

<style>
  .change-box { display: flex; align-items: flex-start; gap: 6px; box-sizing: border-box; min-width: 0; padding: 4px 4px 4px 10px; border-radius: 8px; background: color-mix(in srgb, var(--green) 13%, var(--surface)); color: var(--text-strong); font-size: 14px; font-weight: 500; line-height: 1.45; text-align: start; scroll-margin: var(--box-margin, 44px 16px 16px 60px); transition: box-shadow var(--t-2); }
  .change-box.whole { align-items: center; }
  .change-box.conflict { --ins-size: inherit; background: color-mix(in srgb, var(--yellow) 15%, var(--surface)); }
  .change-box.out { background: color-mix(in srgb, var(--red) 13%, var(--surface)); }
  .change-box.current { box-shadow: 0 0 0 2px var(--purple); }
  .change-box:focus-visible { outline: 2px solid var(--cyan); outline-offset: 0; box-shadow: none; }
  .change-box.end .what { text-align: end; }
  .conflict:not(.whole) { flex-wrap: wrap; justify-content: flex-end; }
  .conflict:not(.whole) .what { flex-basis: 100%; }
  .conflict.end .what { text-align: start; }
  .conflict del { display: inline; margin-inline-end: 6px; }
  .what { flex: 1; min-width: 0; padding-block: 5px; overflow-wrap: anywhere; }
  .text { max-height: min(13em, 26vh); overflow: auto; }
  del, ins { white-space: pre-wrap; }
  p { margin: 0; }
  del { display: block; color: var(--soft); text-decoration-color: var(--red); }
  ins { color: var(--text-strong); font-size: var(--ins-size, inherit); font-weight: 650; line-height: 1.35; text-decoration: none; }
  /* En un texto largo pesa solo lo que cambia. */
  ins.long { font-weight: 500; }
  .code { font-family: var(--mono); font-size: 0.93em; }
  .empty { color: var(--soft); font-style: italic; font-weight: 500; }
  small { display: block; color: var(--soft); font-size: 12.5px; font-variant-numeric: tabular-nums; }
  .note, .clash { margin-top: 3px; padding: 2px 7px; border-radius: 6px; background: var(--warning-wash); font-size: 13px; }
  .clash { margin: 0 0 3px; padding: 0; background: none; }
  .acts { display: flex; flex: none; gap: 4px; }
  button { display: grid; place-items: center; width: 32px; height: 32px; padding: 0; border: 1px solid color-mix(in srgb, var(--control-line) 60%, transparent); border-radius: 8px; background: var(--surface); color: var(--text-strong); font: 600 13px var(--sans); cursor: pointer; transition: transform var(--t-2) var(--ease-spring), border-color var(--t-1); }
  button.wide { width: auto; padding-inline: 10px; }
  button.yes { border-color: transparent; background: var(--green); color: var(--on-accent); }
  button:hover { border-color: var(--text-strong); }
  button:active { transform: scale(0.94); }
  svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round; }
  .sr-only { position: absolute; width: 1px; height: 1px; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
