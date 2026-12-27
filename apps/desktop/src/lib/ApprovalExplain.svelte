<script lang="ts">
  import { approvalLead, hiddenParts } from './inbox';
  import { EFFECT_LABELS, RISK_LABELS, type ApprovalExplain } from './types';

  let { explain, showSummary = true }: { explain: ApprovalExplain; showSummary?: boolean } = $props();

  const risk = $derived(explain.unclassified ? 'unknown' : explain.risk ?? 'unknown');
  // El riesgo se distingue también por la forma, no solo por el color.
  const RISK_ICON = {
    low: 'M5 12.5l4.5 4.5L19 7.5',
    medium: 'M12 7v6M12 17v.01M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z',
    high: 'M12 9v4M12 17v.01M12 3.5L2.5 20h19z',
    unknown: 'M9.2 9a3 3 0 1 1 4.3 2.7c-.9.5-1.5 1-1.5 2.1M12 17.5v.01',
  };
  const lead = $derived(approvalLead(explain));
  const request = $derived(hiddenParts(explain.detail ?? explain.request));
  /** Lo de dentro, solo si dice algo que la petición entera no dice ya. */
  const parts = $derived(
    (explain.parts ?? []).length > 1 || (explain.parts ?? []).some((p) => p !== explain.request)
      ? (explain.parts ?? [])
      : [],
  );
</script>

<div class="explain {risk}">
  {#if showSummary}<p class="summary">{lead.text}</p>{/if}
  {#if showSummary && lead.caption}<p class="label">{lead.caption}</p>{/if}
  <p class="head">
    <span>{EFFECT_LABELS[explain.effect ?? 'unknown']}</span>
    <span class="risk" title="Lo calcula omaBOT a partir de la orden: no es una garantía"><svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d={RISK_ICON[risk]} /></svg>{risk === 'unknown' ? 'Sin clasificar' : RISK_LABELS[risk]}</span>
  </p>
  {#if explain.task_title || (explain.description && explain.description !== lead.text)}
    <p class="label">Para qué</p>
    {#if explain.task_title}<p class="context">{explain.task_title}</p>{/if}
    {#if explain.description && explain.description !== lead.text}<p class="context"><strong>Según el bot</strong> · {explain.description}</p>{/if}
  {/if}
  {#if explain.warnings?.length}
    <ul class="warnings">
      {#each explain.warnings as w, i (i)}
        <li>⚠ {w}</li>
      {/each}
    </ul>
  {/if}
  <details open>
    <summary>Ver la petición y sus parámetros</summary>
  {#if explain.request}
    <pre class="request" aria-label="Detalle de la petición">{#each request as part, i (i)}{#if part.hidden}<mark class="hidden-char" title="Carácter oculto o de dirección: en la orden real no se ve">{part.text}</mark>{:else}{part.text}{/if}{/each}</pre>
  {/if}
  {#if parts.length}
    <p class="label">Lo que se ejecuta de verdad</p>
    <ul class="parts">
      {#each parts as p, i (i)}
        <li><code>{p}</code></li>
      {/each}
    </ul>
  {/if}
  {#if explain.touches?.length}
    <p class="label">Toca</p>
    <p class="touches">
      {#each explain.touches as t, i (i)}<code>{t}</code>{/each}
    </p>
  {/if}
  {#if explain.why}
    <p class="why"><strong>Por qué pregunta:</strong> {explain.why}</p>
  {/if}
  </details>
</div>

<style>
  .explain {
    display: flex;
    flex-direction: column;
    gap: 8px;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
    font-size: 14px;
    color: var(--soft);
  }
  .risk {
    order: -1;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 10px 3px 8px;
    border: 1px solid currentColor;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 800;
    color: var(--green);
  }
  .unknown .risk, .medium .risk {
    color: var(--yellow);
  }
  .high .risk {
    color: var(--red);
  }
  .summary {
    font-size: 19px;
    font-weight: 800;
    line-height: 1.35;
    color: var(--text-strong);
    text-wrap: pretty;
  }
  .context {
    font-size: 15px;
    color: var(--text);
  }
  summary {
    width: fit-content;
    min-height: 32px;
    display: flex;
    align-items: center;
    gap: 6px;
    list-style: none;
    cursor: pointer;
    color: var(--soft);
    font-size: 14px;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  summary::before {
    content: '›' / '';
    font-size: 18px;
    line-height: 1;
    transition: transform var(--t-2) var(--ease-out);
  }
  .explain :global(details[open] > summary::before) {
    transform: rotate(90deg);
  }
  summary:hover {
    color: var(--text-strong);
  }
  .request {
    margin: 2px 0 6px;
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
    color: var(--text);
    font-family: var(--mono);
    font-size: 13px;
    line-height: 1.55;
    white-space: pre-wrap;
    max-height: 320px;
    overflow-y: auto;
  }
  .label {
    margin-top: 4px;
    font-size: 12.5px;
    font-weight: 700;
    color: var(--muted);
  }
  .parts,
  .warnings {
    margin: 0;
    padding-left: 18px;
    font-size: 14px;
  }
  .warnings {
    list-style: none;
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--warning-wash);
    color: var(--text);
  }
  .high .warnings {
    background: var(--error-wash);
  }
  .touches {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  code {
    font-family: var(--mono);
    font-size: 13px;
  }
  .why {
    margin-top: 6px;
    font-size: 14px;
    color: var(--soft);
  }
  .hidden-char {
    padding: 0 2px;
    border-radius: 3px;
    background: var(--error-wash);
    color: var(--red);
  }
</style>
