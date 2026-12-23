<script lang="ts">
  // Pie de cada diapositiva del borrador (#925): si está aprobada, si no, o qué ha cambiado desde que se aprobó, y qué
  // hacer con ello. Aprobar y volver atrás son decisiones: llevan la guardia de pulsaciones repetidas.
  import { guardDecisions } from './decision-guard';
  import { plainNotes } from './proposal-notes';
  import SeenText from './SeenText.svelte';
  import WordDiff from './WordDiff.svelte';
  import type { ApprovalState, ApprovedChange } from './slide-approval';

  let { slideId, name, stamp, state, changes, pending = 0, look = false, fieldName, onapprove, onback, onwithdraw, onundo, onleave }: {
    slideId: string;
    /** «diapositiva 2: Resultados» */
    name: string;
    /** Cambia con lo que se enseña: no se aprueba algo distinto de lo que se estaba viendo al pulsar. */
    stamp: string;
    state: ApprovalState;
    changes: ApprovedChange[];
    /** Cambios del bot sin decidir en esta diapositiva: aprobarla no los acepta. */
    pending?: number;
    /** El diseño ya no es el de cuando se aprobó. */
    look?: boolean;
    fieldName: (change: ApprovedChange) => string;
    onapprove: () => void; onback: () => void; onwithdraw: () => void; onundo?: () => void; onleave?: () => void;
  } = $props();
  const uid = $props.id();
  const TITLE = { none: 'Sin aprobar', approved: 'Aprobada', changed: 'Cambió después de aprobarla', gone: 'Ya no está' };
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="approval {state}" role="group" tabindex="-1" data-approval={slideId} data-decision={stamp} aria-label={`Aprobación de la ${name}. ${TITLE[state]}`} aria-describedby={`${uid}-told`}
  use:guardDecisions onkeydown={(event) => { if (event.key === 'Escape') { event.stopPropagation(); onleave?.(); } }}>
  <div class="row">
    <svg class="mark" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" />{#if state === 'approved'}<path d="M7.8 12.4l2.9 2.9 5.6-6" />{:else if state === 'changed'}<path d="M12 7.2v5.6M12 16.4v.2" />{/if}</svg>
    <p id={`${uid}-told`}><strong>{TITLE[state]}</strong>
      {#if state === 'approved'}Su texto, sus datos y sus notas quedan guardados así.
      {:else if state === 'changed'}Lo que aprobaste sigue guardado. Tachado, lo aprobado; debajo, lo de ahora.
      {/if}
      {#if pending && state !== 'approved'}{pending === 1 ? 'El cambio del bot sigue sin decidir' : `Los ${pending} cambios del bot siguen sin decidir`}: aprobarla vale para el texto que tiene ahora.{/if}
      {#if look}<span class="look">El diseño de las presentaciones ha cambiado desde que la aprobaste. Se conserva lo que dice, pero se verá distinta.</span>{/if}</p>
    <div class="acts">
      {#if state === 'none'}<button class="btn" type="button" aria-label={`Aprobar la ${name}`} onclick={onapprove}>Aprobar</button>
      {:else if state === 'approved'}<button class="btn quiet" type="button" aria-label={`Quitar la aprobación de la ${name}`} onclick={onwithdraw}>Quitar aprobación</button>{/if}
      {#if onundo}<button class="btn quiet" type="button" onclick={onundo}>Deshacer</button>{/if}
    </div>
  </div>
  {#if state === 'changed'}
    <ul aria-label="Lo que ha cambiado desde que la aprobaste">
      {#each changes as change (change.key)}
        <li><strong>{fieldName(change)}</strong><div>
          {#if change.before}<del><span class="sr-only">{'Aprobado: '}</span><WordDiff before={change.before} after={change.after} side="before" /></del>{:else}<em>No estaba.</em>{/if}
          {#if change.after.trim()}<ins class:long={change.after.length > 60}><span class="sr-only">{'Ahora: '}</span>{#if change.before}<WordDiff before={change.before} after={change.after} side="after" />{:else}<SeenText text={change.after} />{/if}</ins>{:else}<em>Ahora está vacío o no está.</em>{/if}
          {#each plainNotes(change.before, change.after) as note (note)}<small><SeenText text={note} /></small>{/each}
        </div></li>
      {/each}
    </ul>
    <div class="acts end">
      <button class="btn quiet" type="button" aria-label={`Quitar la aprobación de la ${name}`} onclick={onwithdraw}>Quitar aprobación</button>
      <button class="btn" type="button" aria-label={`Volver a la versión aprobada de la ${name}`} onclick={onback}>Volver a la aprobada</button>
      <button class="btn primary" type="button" aria-label={`Aprobar la versión nueva de la ${name}`} onclick={onapprove}>Aprobar la nueva</button>
    </div>
  {/if}
</div>

<style>
  .approval { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; margin-top: 12px; padding: 6px 8px 6px 12px; border-radius: var(--r-2); background: var(--neutral-wash); color: var(--soft); font-size: 14px; line-height: 1.45; scroll-margin: var(--box-margin, 90px 16px 24px); transition: background-color var(--t-2); }
  .approval.approved { background: color-mix(in srgb, var(--green) 12%, var(--surface)); }
  .approval.changed { padding-block: 10px; background: color-mix(in srgb, var(--yellow) 12%, var(--surface)); }
  .approval:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .row { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 10px; }
  .mark { flex: none; width: 22px; height: 22px; fill: none; stroke: var(--muted); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
  .none .mark { stroke-dasharray: 3 3.3; }
  .approved .mark { stroke: var(--green); }
  .approved .mark circle { fill: color-mix(in srgb, var(--green) 22%, transparent); }
  .changed .mark { stroke: var(--yellow); }
  p { flex: 1 1 14rem; min-width: 0; margin: 0; }
  strong { color: var(--text-strong); font-weight: 700; }
  .look { display: block; margin-top: 4px; color: var(--text); }
  .acts { display: flex; flex-wrap: wrap; gap: 4px 6px; margin-inline-start: auto; }
  .end { justify-content: flex-end; }
  ul { display: grid; margin: 0; padding: 0; list-style: none; }
  li { display: grid; grid-template-columns: 8.5rem minmax(0, 1fr); gap: 2px 12px; padding: 7px 0; border-top: 1px solid var(--line); overflow-wrap: anywhere; }
  li div { max-height: min(15em, 34vh); overflow: auto; white-space: pre-line; }
  del, ins { display: block; text-decoration: none; }
  del { color: var(--soft); }
  ins { color: var(--text-strong); font-weight: 650; }
  ins.long { font-weight: 500; }
  small { display: block; width: fit-content; margin-top: 3px; padding: 2px 7px; border-radius: 6px; background: var(--warning-wash); color: var(--text-strong); font-size: 13px; }
  .sr-only { position: absolute; width: 1px; height: 1px; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @container (max-width: 560px) { li { grid-template-columns: minmax(0, 1fr); } }
</style>
