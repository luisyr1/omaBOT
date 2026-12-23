<script lang="ts">
  // Cuánto hay aprobado en el borrador de presentación y «Exportar lo aprobado» (#925): si falta algo, dice qué y lleva a ello.
  import { guardDecisions } from './decision-guard';
  import SeenText from './SeenText.svelte';
  import type { ApprovalState } from './slide-approval';

  interface Item { id: string; name: string; state: ApprovalState }
  let { slides, gone, refused, message = '', onexport, onvisit, onback, onwithdraw, onundo }: {
    slides: readonly Item[];
    /** Aprobadas que ya no están en el borrador. */
    gone: readonly { id: string; title: string; text: string }[];
    /** Se ha pedido exportar y no se puede. */
    refused: boolean;
    message?: string;
    onexport: () => void; onvisit: (id: string) => void; onback: (id: string) => void; onwithdraw: (id: string) => void; onundo?: () => void;
  } = $props();
  const missing = $derived(slides.filter((slide) => slide.state === 'none'));
  const changed = $derived(slides.filter((slide) => slide.state === 'changed').length);
  const done = $derived(slides.length - missing.length);
</script>

<section class="summary" aria-label="Diapositivas aprobadas">
  <div class="line">
    <p><strong>{done ? `${done} de ${slides.length} ${done === 1 ? 'aprobada' : 'aprobadas'}` : 'Ninguna aprobada todavía'}</strong>
      {#if changed}<span class="changed">{changed === 1 ? '1 ha cambiado después' : `${changed} han cambiado después`}</span>{/if}
      <span class="what">{done ? 'Lo aprobado no cambia aunque tú o el bot cambiéis el borrador.' : 'Aprueba cada diapositiva cuando te convenza: lo aprobado no cambia aunque tú o el bot cambiéis el borrador.'}</span></p>
    <button class="btn" type="button" data-export-approved onclick={onexport}>Exportar lo aprobado</button>
  </div>
  {#if refused && (missing.length || gone.length || !slides.length)}
    <div class="refused" role="alert">
      <p><strong>No se ha exportado.</strong> {!slides.length && !gone.length ? 'No queda ninguna diapositiva.' : !missing.length ? 'Decide antes si lo aprobado que ya no está se recupera o se quita del todo:' : missing.length === 1 ? 'Falta por aprobar:' : `Faltan ${missing.length} por aprobar:`}</p>
      {#if missing.length}<ul>{#each missing as slide (slide.id)}<li><button class="btn quiet" type="button" onclick={() => onvisit(slide.id)}>{slide.name}</button></li>{/each}</ul>{/if}
    </div>
  {/if}
  {#each gone as slide (slide.id)}
    <div class="gone" role="group" tabindex="-1" data-approval={slide.id} data-decision={`aprobada quitada ${slide.id}`} use:guardDecisions aria-label={`Aprobada que ya no está en el borrador: ${slide.title || 'sin título'}`}>
      <p><strong>«<SeenText text={slide.title || 'Sin título'} />» estaba aprobada y ya no está en el borrador.</strong> Lo aprobado sigue guardado.</p>
      <details><summary>Ver lo aprobado</summary><p class="text"><SeenText text={slide.text} /></p></details>
      <div class="acts">
        <button class="btn quiet" type="button" aria-label={`Quitar también de lo aprobado: ${slide.title}`} onclick={() => onwithdraw(slide.id)}>Quitarla también de lo aprobado</button>
        <button class="btn" type="button" aria-label={`Recuperar la diapositiva aprobada: ${slide.title}`} onclick={() => onback(slide.id)}>Recuperarla</button>
      </div>
    </div>
  {/each}
  <div class="said" class:empty={!message}><p role="status" tabindex="-1">{message}</p>{#if message && onundo}<button class="btn quiet" type="button" onclick={onundo}>Deshacer</button>{/if}</div>
</section>

<style>
  .summary { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; font-size: 14px; line-height: 1.45; }
  .line, .gone, .said { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 14px; }
  p { flex: 1 1 16rem; min-width: 0; margin: 0; color: var(--text); overflow-wrap: anywhere; }
  strong { color: var(--text-strong); font-weight: 700; }
  .line strong { font-size: 15px; }
  .what { display: block; color: var(--muted); font-size: 13px; }
  .changed { margin-inline-start: 6px; padding: 1px 8px; border-radius: 9px; background: color-mix(in srgb, var(--yellow) 20%, var(--surface)); color: var(--text-strong); font-weight: 600; font-size: 13px; }
  .refused, .gone { padding: 10px 14px; border-radius: var(--r-2); background: var(--warning-wash); }
  .gone:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
  ul { display: flex; flex-wrap: wrap; gap: 4px; margin: 6px 0 0 -8px; padding: 0; list-style: none; }
  li .btn { text-align: start; white-space: normal; text-decoration: underline; text-underline-offset: 3px; }
  details { flex: 1 1 100%; order: 1; }
  summary { width: fit-content; min-height: 32px; align-content: center; color: var(--text-strong); font-weight: 600; cursor: pointer; }
  .text { white-space: pre-wrap; }
  .acts { display: flex; flex-wrap: wrap; gap: 4px 6px; margin-inline-start: auto; }
  .said.empty { position: absolute; }
  .said p:focus { outline: none; }
  .said p:focus-visible { outline: 2px solid var(--cyan); outline-offset: 4px; border-radius: 4px; }
</style>
