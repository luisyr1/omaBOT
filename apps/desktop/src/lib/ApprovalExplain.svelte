<script lang="ts">
  import { approvalLead, hiddenParts } from './inbox';
  import { EFFECT_LABELS, RISK_LABELS, type ApprovalExplain } from './types';

  let { explain, showSummary = true }: { explain: ApprovalExplain; showSummary?: boolean } = $props();

  const risk = $derived(explain.unclassified ? 'unknown' : explain.risk ?? 'unknown');
  const lead = $derived(approvalLead(explain));
  const request = $derived(hiddenParts(explain.request));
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
    <span class="risk" title="Lo calcula omaBOT a partir de la orden: no es una garantía">{risk === 'unknown' ? 'Sin clasificar' : RISK_LABELS[risk]}</span>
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
  <details open={risk !== 'low'}>
    <summary>Ver la orden exacta</summary>
  {#if explain.request}
    <pre class="request" aria-label="Petición entera">{#each request as part, i (i)}{#if part.hidden}<mark class="hidden-char" title="Carácter oculto o de dirección: en la orden real no se ve">{part.text}</mark>{:else}{part.text}{/if}{/each}</pre>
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
    gap: 6px;
    border-left: 4px solid var(--green);
    padding-left: 10px;
    overflow-wrap: anywhere;
  }
  .explain.unknown, .explain.medium {
    border-left-color: var(--yellow);
  }
  .explain.high {
    border-left-color: var(--red);
  }
  p {
    margin: 0;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 8px;
  }
  .risk {
    font-size: 12px;
    font-weight: 800;
    border-radius: 999px;
    padding: 2px 10px;
    background: var(--surface);
    color: var(--green);
  }
  .unknown .risk, .medium .risk {
    color: var(--yellow);
  }
  .high .risk {
    color: var(--red);
  }
  .summary {
    font-size: 1.15rem;
    font-weight: 700;
    color: var(--text-strong);
  }
  summary {
    cursor: pointer;
    color: var(--soft);
    font-size: 14px;
    margin-block: 4px;
  }
  .request {
    margin: 0;
    padding: 8px 10px;
    border-radius: 10px;
    background: var(--bg-dark);
    color: var(--text);
    font-family: var(--mono);
    font-size: 13px;
    white-space: pre-wrap;
    max-height: 320px;
    overflow-y: auto;
  }
  .label {
    font-size: 12px;
    font-weight: 800;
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
    padding-left: 0;
    color: var(--soft);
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
