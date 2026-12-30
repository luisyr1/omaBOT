<!--
  Tarjeta destacada de un «PR listo» en «Te necesita» (#537): cabecera con la mascota del bot,
  cuatro casillas de estado (CI, revisión, conflictos y limitaciones), el resumen del
  Coordinador con «Qué cambia» y los ficheros plegados, y la barra de acciones. Los datos salen
  de `merge_readiness` y del diff de la tarea; lo que falta dice «sin datos». «Fusionar» es el
  `approve_merge` de siempre con la cabecera que se ve y pide confirmación.
-->
<script lang="ts">
  import DecisionFailure from './DecisionFailure.svelte';
  import { tick } from 'svelte';
  import { api } from './api';
  import { DECISION_WAIT_MS, decisionIgnored } from './decision-guard';
  import { composerBusy } from './inbox';
  import { lookFor, nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import { renderMarkdown } from './markdown';
  import { approveGate, shortSha } from './merge';
  import { ago, canDismiss, diffStat, fold, forHead, splitSummary, statusBoxes, testReportForHead, TONE_ICON, TONE_LABEL } from './pr-card';
  import { store } from './store.svelte';
  import { botLabel } from './templates.svelte';
  import type { AttentionItem, DiffFile, MergeReadiness } from './types';

  interface Props {
    item: AttentionItem;
    /** `undefined`: cargando; `null`: no se pudo saber. */
    readiness: MergeReadiness | null | undefined;
    files: DiffFile[] | null | undefined;
    busy: boolean;
    /** Ejecuta una acción con el estado de ocupado y los errores de la bandeja. */
    act: (fn: () => Promise<unknown>) => void;
    onPostpone: () => void;
    /** Aviso de que esta versión sustituye a la que se miraba (lo anuncia la bandeja). */
    moved?: string;
    /** Por qué no salió la última acción de esta tarjeta. */
    failure?: string;
    onFailureClose?: () => void;
  }
  let { item, readiness, files, busy, act, onPostpone, moved = '', failure = '', onFailureClose }: Props = $props();

  let open = $state(false);
  let confirming = $state(false);

  const bot = $derived(store.botById(item.bot_id));
  const task = $derived(item.task_id ? store.taskById(item.task_id) : undefined);
  const r = $derived(readiness ?? null);
  /** Lo que describe una versión (casillas y resumen) sale solo de la cabecera que se ve. */
  const seen = $derived(forHead(r, item.head_sha) ?? null);
  const summary = $derived(seen?.request?.summary ?? item.detail ?? '');
  const parts = $derived(splitSummary(summary));
  const boxes = $derived(statusBoxes(seen));
  const stat = $derived(diffStat(files));
  const folded = $derived(fold(parts.rest, files, open));
  /** La cabecera que la persona tiene delante: la del aviso. */
  const sha = $derived(item.head_sha ?? r?.head_sha ?? null);
  const testReport = $derived(testReportForHead(seen, sha));
  const gate = $derived(approveGate(r, sha, busy));
  const title = $derived(task?.title ?? r?.pr_title ?? item.title);

  // Otro PR u otra cabecera es otra tarjeta (la lista va por `item.key`): empieza plegada y sin
  // confirmar. Una lectura de la bandeja que trae el mismo aviso no toca la confirmación.

  /** Los botones de fusión no se desactivan de verdad: perderían el foco si el PR cambia. */
  const blocked = $derived(!gate.enabled || !store.connected);
  const reasonId = $props.id();

  let mergeButton = $state<HTMLButtonElement | null>(null);
  let cancelButton = $state<HTMLButtonElement | null>(null);

  /** Pide confirmación o la retira. El botón pulsado desaparece: el foco pasa a «Cancelar» (no a
   * «Sí, fusionar», para que repetir Intro no fusione) o vuelve a «Fusionar». */
  async function confirm(on: boolean) {
    if (on && blocked) return;
    confirming = on;
    asked = performance.now();
    await tick();
    (on ? cancelButton : mergeButton)?.focus();
  }

  /** Cuándo se pidió confirmar: «Sí, fusionar» sale casi donde estaba «Fusionar». */
  let asked = 0;

  function merge(event: MouseEvent) {
    // El segundo clic de un doble clic en «Fusionar» no confirma nada. Con el teclado (`detail` 0) hay
    // que llegar hasta aquí a propósito: el foco está en «Cancelar». Cuenta cuándo se pulsó, no cuándo se atiende.
    if (event.detail && event.timeStamp - asked < DECISION_WAIT_MS) return decisionIgnored();
    if (!item.task_id || !sha || blocked) return;
    const taskId = item.task_id;
    const head = sha;
    // La confirmación sigue a la vista, con el foco, hasta saber el resultado.
    act(() => api.approveMerge(taskId, head).finally(() => (confirming = false)));
  }

  function review() {
    if (item.task_id) store.openTasks({ taskId: item.task_id, tab: 'merge' });
  }

  async function askChanges() {
    if (!bot) return;
    const channel = bot.is_front ? store.channels.find((c) => c.name === 'general')?.id : bot.channel_id;
    if (channel && !composerBusy(store.draftOf(channel), store.drafts[channel]?.length ?? 0, store.hasPendingClipboardPaste(channel), '')) {
      store.setDraft(channel, `Cambios para el PR #${item.pr_number ?? r?.pr_number ?? ''}${sha ? ` (${shortSha(sha)})` : ''}: `);
    }
    await store.openBot(bot);
  }

  function openForge() {
    if (r?.pr_url) api.openUrl(r.pr_url).catch((err) => (store.notice = `No se pudo abrir el enlace: ${err}`));
  }

  function dismiss() {
    const key = item.key;
    act(() => api.dismissAttention(key));
  }
</script>

{#snippet icon(kind: 'check' | 'clock' | 'cross' | 'dash')}
  <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
    {#if kind === 'check'}<path d="M5 12.5l4.5 4.5L19 7.5"></path>
    {:else if kind === 'clock'}<circle cx="12" cy="12" r="8"></circle><path d="M12 8v4.5l3 2"></path>
    {:else if kind === 'cross'}<path d="M6 6l12 12M18 6L6 18"></path>
    {:else}<path d="M6 12h12"></path>{/if}
  </svg>
{/snippet}

<article class="card" data-card tabindex="-1" aria-label="PR listo para fusionar: {title}">
  <header class="top">
    <Mascot {...lookFor(bot)} state="idle" size={56} pad={2} />
    <div class="heading">
      <p class="eyebrow">
        <span class="kicker">PR listo para fusionar</span> ·
        <span class="who" style:color={lookFor(bot).color}>{nameOf(bot)}</span>{#if bot && !bot.is_front}{' '}· <span>{botLabel(bot)}</span>{/if} · <span>{ago(item.created_at_ms)}</span>
      </p>
      <h3>{title}</h3>
      <p class="mono">
        {#if item.pr_number ?? r?.pr_number}<span class="chip">#{item.pr_number ?? r?.pr_number}</span>{/if}
        {#if r}<span>{r.head} → {r.base}</span>{/if}
        {#if sha}<span>{shortSha(sha)}</span>{/if}
        {#if stat}
          <span><span class="add">+{stat.additions}</span> <span class="del">−{stat.deletions}</span> en {stat.files} {stat.files === 1 ? 'fichero' : 'ficheros'} (en esta copia)</span>
        {:else if files === null}
          <span>cambios: sin datos</span>
        {/if}
      </p>
    </div>
  </header>

  {#if readiness === undefined}
    <p class="hint">Consultando el PR en el servicio de proyectos…</p>
  {/if}
  <ul class="boxes" aria-label="Estado del PR">
    {#each boxes as b (b.id)}
      <li class="box {b.tone}">
        <span class="icon">{@render icon(TONE_ICON[b.tone])}<span class="sr">{TONE_LABEL[b.tone]}:</span></span>
        <div class="text">
          <strong>{b.title}</strong><span class="sub">{b.sub}</span>
          {#if b.more?.length}
            <details class="more-checks">
              <summary>{b.moreLabel}</summary>
              <ul>{#each b.more as name}<li>{name}</li>{/each}</ul>
            </details>
          {/if}
          {#if b.id === 'ci'}
            {#if testReport}
              <details class="test-evidence">
                <summary>Pruebas de {shortSha(testReport.head_sha)} · intento {testReport.attempt} · {testReport.state === 'pending' ? 'pendiente' : testReport.state === 'failed' ? 'fallido' : 'terminado'}</summary>
                <p>{testReport.passed} superadas · {testReport.failed} fallidas · {testReport.omitted} omitidas · {testReport.unknown ?? 'sin detalle'} desconocidas</p>
                {#if testReport.omitted_cases.length}
                  <ul aria-label="Pruebas omitidas">
                    {#each testReport.omitted_cases as skipped (skipped.name)}
                      <li><strong>{skipped.name}:</strong> {skipped.reason}</li>
                    {/each}
                  </ul>
                {:else if testReport.omitted > 0}
                  <p>Sin detalle de las pruebas omitidas.</p>
                {/if}
                {#if testReport.unreported_jobs.length}
                  <ul aria-label="Controles verdes sin informe de pruebas">
                    {#each testReport.unreported_jobs as job (job)}
                      <li>{job}: control en verde, informe de pruebas sin detalle.</li>
                    {/each}
                  </ul>
                {/if}
                {#if testReport.artifacts.length}
                  <ul aria-label="Artefactos y procedencia">
                    {#each testReport.artifacts as artifact, index (index)}
                      <li>
                        <strong>{artifact.name}</strong> · {artifact.provenance} ·
                        {artifact.state === 'available' ? 'disponible' : artifact.state === 'expired' ? 'caducado' : 'sin permisos'}
                      </li>
                    {/each}
                  </ul>
                  {#if testReport.artifacts.some((artifact) => artifact.state === 'available')}
                    <p>Consulta los artefactos disponibles con «Abrir PR»; omaBOT no descarga su contenido.</p>
                  {/if}
                {:else}
                  <p>Este servicio no ofrece artefactos.</p>
                {/if}
              </details>
            {:else}
              <p class="test-evidence">Pruebas: Sin detalle · resultados desconocidos</p>
            {/if}
          {/if}
        </div>
      </li>
    {/each}
  </ul>

  {#if parts.lead}
    <div class="md lead">{@html renderMarkdown(parts.lead, { filePaths: false, diagrams: false })}</div>
  {:else if !summary && seen?.request?.state === 'open'}
    <p class="hint">El Coordinador está preparando el resumen…</p>
  {/if}
  {#if folded}
    <button class="fold" aria-expanded={folded.shown} onclick={() => (open = !open)}>{folded.label}<svg class:open={folded.shown} viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6" /></svg></button>
    {#if folded.shown}
      <div class="more">
        {#if parts.rest}<div class="md">{@html renderMarkdown(parts.rest, { filePaths: false, diagrams: false })}</div>{/if}
        {#if files?.length}
          <p class="hint">Ficheros cambiados en la copia de la tarea: la rama principal puede haber avanzado desde entonces.</p>
          <ul class="files" aria-label="Ficheros cambiados en la tarea">
            {#each files as f (f.path)}
              <li><code>{f.path}</code> <span class="nums"><span class="add">+{f.additions}</span> <span class="del">−{f.deletions}</span></span></li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  {/if}

  {#if moved}<p class="warn">{moved}</p>{/if}
  <div class="live" role="status" id={reasonId}>{#if gate.reason && r && !r.merged}<p class="warn">{gate.reason}</p>{/if}</div>

  <div class="bar">
    <DecisionFailure text={failure} onclose={onFailureClose} />
    {#if confirming}
      <span class="ask">¿Fusionar el PR #{item.pr_number ?? r?.pr_number} del repositorio {seen?.repo || 'desconocido'} en <code>{shortSha(sha ?? '')}</code>? Lo hace omaBOT con la credencial del servicio de proyectos; el servicio no está identificado.</span>
      <button class="btn primary merge" aria-disabled={blocked} aria-describedby={reasonId} onclick={merge}>{busy ? 'Fusionando…' : 'Sí, fusionar'}</button>
      <button class="btn" bind:this={cancelButton} disabled={busy} onclick={() => confirm(false)}>Cancelar</button>
    {:else}
      <button
        class="btn primary merge"
        bind:this={mergeButton}
        aria-disabled={blocked}
        aria-describedby={reasonId}
        title={gate.reason ?? undefined}
        onclick={() => confirm(true)}>Fusionar {sha ? shortSha(sha) : ''}</button
      >
      <button class="btn" disabled={!item.task_id} onclick={review}>Ver cambios</button>
      {#if bot}<button class="btn" onclick={askChanges}>Pedir cambios a {nameOf(bot)}</button>{/if}
      {#if r?.pr_url}<button class="btn link" onclick={openForge}>Abrir PR</button>{/if}
      <span class="later">
      <button class="btn" onclick={onPostpone}>Posponer</button>
      <button
        class="btn"
        disabled={busy || !store.connected || !canDismiss(item)}
        title={canDismiss(item) ? undefined : 'Aún no se conoce la cabecera del PR: no se puede quitar'}
        onclick={dismiss}>Hecho, quitar</button
      >
      </span>
    {/if}
  </div>
</article>

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px 16px 0;
  }
  .top {
    display: flex;
    gap: 12px;
    align-items: flex-start;
  }
  .heading {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .eyebrow {
    margin: 0;
    font-size: 12px;
    color: var(--muted);
  }
  .kicker {
    color: var(--green);
    font-weight: 800;
  }
  .who {
    font-weight: 800;
  }
  h3 {
    margin: 0;
    font-size: 20px;
    font-weight: 800;
    line-height: 1.3;
    color: var(--text-strong);
    overflow-wrap: anywhere;
  }
  .mono {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    font-family: var(--mono);
    font-size: 12.5px;
    color: var(--soft);
  }
  .chip {
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 0 6px;
    color: var(--text-strong);
  }
  .add {
    color: var(--green);
  }
  .del {
    color: var(--red);
  }
  .boxes {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(190px, 1fr));
    gap: 8px;
  }
  .box {
    display: flex;
    gap: 10px;
    align-items: flex-start;
    border: 1px solid transparent;
    border-radius: var(--r-2);
    padding: 12px 14px;
    background: var(--bg-dark);
  }
  .icon {
    flex: none;
    display: flex;
  }
  .box.ok .icon {
    color: var(--green);
  }
  .box.warn {
    border-color: var(--yellow);
  }
  .box.warn .icon {
    color: var(--yellow);
  }
  .box.bad {
    border-color: var(--red);
  }
  .box.bad .icon {
    color: var(--red);
  }
  .box.none .icon {
    color: var(--muted);
  }
  .text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .text strong {
    color: var(--text-strong);
    font-size: 14px;
  }
  .sub {
    font-size: 12.5px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .more-checks {
    font-size: 12px;
    color: var(--muted);
  }
  .more-checks ul {
    margin: 3px 0 0;
    padding-left: 18px;
  }
  .more-checks li {
    overflow-wrap: anywhere;
  }
  .test-evidence {
    margin-top: 5px;
    font-size: 12px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .test-evidence summary {
    min-height: 32px;
    display: flex;
    align-items: center;
    cursor: pointer;
  }
  .test-evidence p {
    margin: 3px 0;
  }
  .test-evidence ul {
    margin: 3px 0 0;
    padding-left: 18px;
  }
  .test-evidence li {
    overflow-wrap: anywhere;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  .md {
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  .md :global(.h) {
    margin: 1.1em 0 0.3em;
    font-weight: 800;
    color: var(--text-strong);
  }
  .md :global(blockquote) {
    margin: 0 0 0.8em;
    padding-left: 1em;
    border-left: 3px solid var(--line);
    color: var(--soft);
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--line);
  }
  .md :global(:is(ul, ol)) {
    margin: 0.4em 0 0.8em;
    padding-left: 1.4em;
  }
  .md :global(> :first-child) {
    margin-top: 0;
  }
  .md :global(li > :is(ul, ol)) {
    margin: 0.2em 0 0;
  }
  .md :global(> :last-child),
  .md :global(blockquote > :last-child) {
    margin-bottom: 0;
  }
  .fold {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 0;
    background: transparent;
    color: var(--blue);
    font-size: 14px;
    font-weight: 700;
    padding: 0;
    min-height: 32px;
    cursor: pointer;
  }
  .fold svg {
    transition: transform var(--t-2) var(--ease-out);
  }
  .fold svg.open {
    transform: rotate(180deg);
  }
  .more {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 320px;
    overflow-y: auto;
    padding: 14px 16px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
  }
  .files {
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 13px;
  }
  .files li {
    display: flex;
    gap: 12px;
    padding: 4px 0;
  }
  .files code {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .files .nums {
    flex: none;
    font-family: var(--mono);
  }
  code {
    font-family: var(--mono);
  }
  .hint,
  .warn {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
  }
  p.warn {
    padding: 10px 14px;
    border-radius: var(--r-2);
    background: var(--warning-wash);
    color: var(--text);
  }
  .bar {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 0 -16px;
    padding: 10px 16px;
    background: var(--surface-2);
    border-top: 1px solid var(--line);
    border-radius: 0 0 var(--r-2) var(--r-2);
  }
  .bar .btn {
    min-height: 44px;
  }
  .bar .btn {
    transition: border-color var(--t-1), opacity var(--t-2), transform var(--t-2) var(--ease-spring);
  }
  .bar .btn:active:not(:disabled, [aria-disabled='true']) {
    transform: scale(0.97);
  }
  .bar .ask {
    animation: ask var(--t-2) var(--ease-out);
  }
  @keyframes ask {
    from { opacity: 0; transform: translateX(-6px); }
  }
  @media (prefers-reduced-motion: reduce) {
    .bar .ask { animation: none; }
  }
  .bar .merge {
    background: var(--green);
    border-color: var(--green);
    color: var(--bg-dark);
  }
  /* Apagado, no un verde a medias: no parece que se pueda fusionar. */
  .bar .merge[aria-disabled='true'] {
    border-color: var(--line);
    background: transparent;
    color: var(--muted);
    cursor: default;
  }
  /* Vacía no ocupa hueco, pero sigue ahí para que se anuncie lo que llegue. */
  .live:empty {
    position: absolute;
  }
  .bar .link {
    background: transparent;
    border-color: transparent;
    color: var(--blue);
  }
  .later {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-left: auto;
  }
  .later .btn {
    border-color: transparent;
    background: transparent;
    color: var(--soft);
  }
  .later .btn:hover:not(:disabled) {
    border-color: var(--control-line);
  }
  .ask {
    font-size: 13.5px;
  }
  button:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: 2px;
  }
  .card:focus {
    outline: none;
  }
  .card:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: 2px;
    border-radius: 12px;
  }
</style>
