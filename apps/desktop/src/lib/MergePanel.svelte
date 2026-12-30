<!--
  Detalle del PR de una tarea. Enseña el resumen del Coordinador,
  la CI de la cabecera, conflictos y cambios pedidos, el SHA corto y las aprobaciones anteriores.
  La aprobación sigue en «PR listo» de Te necesita. Se recarga con `merge_changed`,
  con los cambios de la tarea y con «Recargar».
-->
<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './api';
  import { CI_COLORS, CI_LABELS, conflictsFact, headMoved, shortSha } from './merge';
  import { renderMarkdown } from './markdown';
  import { store } from './store.svelte';
  import { ReadinessRequests, taskReadiness, when } from './tasks';
  import type { MergeApproval, MergeReadiness } from './types';

  interface Props {
    taskId: string;
    /** Abre el diff de la tarea (si tiene worktree). */
    onShowDiff?: () => void;
  }
  let { taskId, onShowDiff }: Props = $props();

  let reply = $state<MergeReadiness | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  const task = $derived(store.taskById(taskId));
  const readiness = $derived(store.connected ? taskReadiness(task, reply) : null);
  const notice = $derived(store.attention.find((item) => item.kind === 'pr_ready' && item.task_id === taskId));
  const requests = new ReadinessRequests();
  let refresh = $state(0);
  let root = $state<HTMLElement>();
  /** La cabecera cambió con el panel abierto. */
  let moved = $state('');
  let seenHead: string | undefined;
  $effect(() => {
    const head = task?.head_sha;
    if (seenHead && head && head !== seenHead) moved = headMoved(seenHead, head);
    if (head) seenHead = head;
  });

  // Al recargar o cambiar de cabecera desaparece el botón con el foco: pasa al panel, no a la página.
  $effect.pre(() => {
    void readiness;
    void notice;
    const active = document.activeElement;
    if (!root?.contains(active)) return;
    void tick().then(() => {
      if (document.activeElement === document.body) root?.focus({ preventScroll: true });
    });
  });

  $effect(() => {
    void refresh;
    void store.mergeVersion[taskId];
    void task?.state;
    const head_sha = task?.head_sha;
    const pr_number = task?.pr_number;
    const ticket = requests.start();
    reply = null;
    error = null;
    loading = false;
    if (store.connected && head_sha && pr_number) {
      void load(ticket, { id: taskId, head_sha, pr_number });
    }
    return () => requests.invalidate();
  });

  async function load(ticket: symbol, expected: { id: string; head_sha: string; pr_number: number }) {
    loading = true;
    try {
      const current = await api.mergeReadiness(expected.id);
      if (requests.isCurrent(ticket)) reply = requests.resolve(ticket, expected, current);
    } catch (err) {
      if (requests.isCurrent(ticket)) error = String(err);
    } finally {
      if (requests.isCurrent(ticket)) loading = false;
    }
  }

  function open(url: string) {
    api.openUrl(url).catch((err) => (store.notice = `No se pudo abrir el enlace: ${err}`));
  }

  const OUTCOMES: Record<MergeApproval['outcome'], string> = {
    merged: 'fusionado',
    queued: 'en la cola del servicio de proyectos',
    refused: 'negado',
    failed: 'ha fallado',
  };
</script>

<div class="merge" role="group" aria-label="PR de la tarea" tabindex="-1" bind:this={root}>
  <p class="moved" role="status">{moved}</p>
  {#if readiness}
    {@const r = readiness}
    {@const conflicts = conflictsFact(r)}
    <div class="head" class:ready={r.ready || r.merged}>
      <span class="badge">{r.merged ? 'Fusionado' : r.ready ? 'PR listo' : 'PR sin terminar'}</span>
      <button class="link title" onclick={() => open(r.pr_url)} title={r.pr_url}>PR #{r.pr_number} · {r.pr_title}</button>
      <span class="branch">{r.head} → {r.base} · <code>{shortSha(r.head_sha)}</code></span>
    </div>

    <ul class="facts">
      <li class:bad={r.ci === 'failure'} class:unknown={r.ci !== 'success' && r.ci !== 'failure'}>Comprobaciones del servidor <strong style:color={CI_COLORS[r.ci]}>{CI_LABELS[r.ci]}</strong></li>
      <li class:bad={conflicts.tone === 'bad'} class:unknown={conflicts.tone === 'warn'}>{conflicts.text}</li>
      <li class:bad={r.changes_requested}>{r.changes_requested ? 'Cambios pedidos' : 'Sin cambios pedidos'}</li>
      {#if r.draft}<li class="bad">Borrador</li>{/if}
    </ul>

    {#if r.request?.summary}
      <section class="summary">
        <span class="kicker">Resumen del Coordinador</span>
        <div class="md">{@html renderMarkdown(r.request.summary)}</div>
      </section>
    {:else if r.request?.state === 'open'}
      <p class="hint">El Coordinador está preparando el resumen…</p>
    {/if}

    <div class="actions">
      {#if notice && !r.merged}
        <button class="btn primary" onclick={() => (store.view = { kind: 'inbox', key: notice.key })}>Ver «PR listo» en Te necesita</button>
      {/if}
      {#if onShowDiff && task?.worktree_path}
        <button class="btn" onclick={onShowDiff}>Ver los cambios</button>
      {/if}
      <button class="btn" onclick={() => open(r.pr_url)}>Abrir PR</button>
      <button class="btn" onclick={() => refresh++} disabled={loading}>Recargar</button>
    </div>

    {#if r.approvals?.length}
      <section class="log">
        <span class="kicker">Aprobaciones</span>
        <ul>
          {#each r.approvals as a (a.id)}
            <li class:bad={a.outcome === 'refused' || a.outcome === 'failed'}>
              <code>{shortSha(a.head_sha)}</code> · {OUTCOMES[a.outcome]} · {a.approved_by} · {when(a.created_at_ms)}
              {#if a.detail}<span class="detail">{a.detail}</span>{/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {:else}
    <p class="hint" role="status">Comprobaciones del servidor · Sin datos{loading ? ' · Consultando el servicio de proyectos…' : ''}</p>
    {#if !loading && store.connected && task?.head_sha && task.pr_number}
      <button class="btn" onclick={() => refresh++}>Recargar</button>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .merge {
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-height: 0;
    overflow-y: auto;
  }
  .merge:focus-visible {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }
  .moved {
    margin: 0;
    padding: 4px 6px 0;
    font-size: 13px;
    color: var(--yellow);
  }
  /* Vacía no ocupa hueco, pero sigue ahí para que se anuncie lo que llegue. */
  .moved:empty {
    position: absolute;
  }
  .head {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border: 1px solid var(--line);
    border-radius: var(--r-3);
    padding: 14px 16px;
    background: var(--surface-2);
  }
  .head.ready {
    border-color: color-mix(in srgb, var(--green) 60%, var(--line));
  }
  .head.ready .badge {
    color: var(--green);
  }
  .badge {
    font-size: 12px;
    font-weight: 800;
    color: var(--yellow);
  }
  .title {
    text-align: left;
    font-size: 17px;
    overflow-wrap: anywhere;
    font-weight: 900;
    color: var(--text-strong);
  }
  .branch {
    font-size: 12.5px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  code {
    font-family: var(--mono);
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 13px;
  }
  .facts li {
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 4px 12px;
  }
  /* La forma acompaña al color. */
  .facts li::before {
    content: '✓' / '';
    margin-right: 6px;
    font-weight: 800;
    color: var(--green);
  }
  .facts li.bad::before {
    content: '✕' / '';
    color: var(--red);
  }
  .facts li.unknown::before {
    content: '•' / '';
    color: var(--yellow);
  }
  .bad {
    color: var(--red);
  }
  .unknown {
    color: var(--yellow);
  }
  .kicker {
    font-size: 13px;
    font-weight: 800;
    color: var(--muted);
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
  .md :global(li > :is(ul, ol)) {
    margin: 0.2em 0 0;
  }
  .md :global(> :last-child),
  .md :global(blockquote > :last-child) {
    margin-bottom: 0;
  }
  .summary .md {
    font-size: 14px;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .error {
    margin: 0;
    color: var(--red);
    overflow-wrap: anywhere;
  }
  .hint {
    margin: 0;
    color: var(--muted);
  }
  .log ul {
    margin: 6px 0 0;
    padding: 0;
    list-style: none;
    font-size: 13px;
  }
  .detail {
    display: block;
    color: var(--muted);
  }
  .link {
    border: 0;
    background: transparent;
    padding: 0;
    cursor: pointer;
  }
</style>
