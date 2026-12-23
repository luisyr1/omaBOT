<!-- Un encargo entre bots: una línea gris y centrada (quién → a quién, qué y cómo va) que se
     despliega con lo que contó. Pulsar la línea abre la tarea. -->
<script lang="ts">
  import { linkParts } from './markdown';
  import { lookFor } from './look';
  import Mascot from './Mascot.svelte';
  import { store } from './store.svelte';
  import { when } from './tasks';
  import type { BotState, Dispatch } from './types';

  let { dispatch: d, pet }: { dispatch: Dispatch; pet: { state: BotState; animated: boolean } } = $props();

  const STATUS = {
    running: 'En curso', done: 'Terminado', blocked: 'Bloqueado', failed: 'Fallido',
    missing: 'Sin informe', cancelled: 'Cancelado',
  };
  const from = $derived(store.botById(d.dispatched_by));
  const to = $derived(store.botById(d.bot_id));
  const task = $derived(store.tasks.find((candidate) => candidate.id === d.task_id));
  const fromName = $derived(from?.name || 'Origen desconocido');
  const toName = $derived(to?.name || 'Bot desconocido');
  const taskName = $derived(task?.title ?? 'Tarea sin título');
  const stateId = $derived(`dispatch-state-${d.id}`);
  let open = $state(false);
</script>

{#snippet text(value: string)}
  {#each linkParts(value) as part, index (index)}
    {#if part.url}<a class="md-link" href={part.url}>{part.text}</a>{:else}{part.text}{/if}
  {/each}
{/snippet}

<div class="dispatch-msg">
  <div class="line">
    <button
      class="dispatch-badge"
      type="button"
      aria-describedby={stateId}
      aria-label="{fromName} encarga {d.kind === 'review' ? 'la revisión' : 'la tarea'} a {toName}: {taskName}. Abrir la actividad de la tarea."
      onclick={() => store.openTasks({ taskId: d.task_id, botId: d.bot_id })}
    >
      <span class="dispatch-kind" aria-hidden="true">{d.kind === 'review' ? 'Revisión' : 'Encargo'}</span>
      <span class="bot-pill" style:--bot-accent={lookFor(from).color}>
        {#if from}<span aria-hidden="true"><Mascot {...lookFor(from)} state="idle" size={20} pad={0} still /></span>{/if}
        {fromName}
      </span>
      <span class="arrow" aria-hidden="true">→</span>
      <!-- Una sola línea: quién, qué y estado («Redactor · Resumir… · Terminado · 01:06»). -->
      <span class="dispatch-state" id={stateId} aria-live="polite" aria-atomic="true"><span class="bot-pill" style:--bot-accent={lookFor(to).color}>{#if to}<span aria-hidden="true"><Mascot {...lookFor(to)} state={pet.state} size={20} pad={0} still={!pet.animated} /></span> {/if}{toName}</span> · {taskName}{task?.issue_number ? ` #${task.issue_number}` : ''} · <span class="status {d.state}">{STATUS[d.state]}</span>{d.ended_at_ms ? ` · ${when(d.ended_at_ms)}` : ''}</span>
    </button>
    <button class="toggle" type="button" aria-label="Detalles del encargo" title="Detalles del encargo"
      aria-expanded={open} aria-controls={open ? `${stateId}-more` : undefined} onclick={() => (open = !open)}>
      <svg class:open viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6" /></svg>
    </button>
  </div>
  {#if open}
    <div class="more" id="{stateId}-more">
      <strong>Intento {d.attempt}</strong>
      {#if d.summary}<p>{@render text(d.summary)}</p>{/if}
      {#if d.next}<p>Siguiente paso: {@render text(d.next)}</p>{/if}
      {#if !d.summary && !d.next}<p>{d.state === 'running' ? 'Aún no ha contado nada.' : 'No dejó informe.'}</p>{/if}
    </div>
  {/if}
</div>

<style>
  .dispatch-msg {
    display: flex;
    flex-direction: column;
    align-items: center;
    max-width: 100%;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.5;
  }
  .line {
    display: flex;
    align-items: center;
    max-width: 100%;
    gap: 2px;
  }
  button {
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .dispatch-badge {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 2px 7px;
    min-width: 0;
    min-height: 32px;
    padding: 4px 12px;
    border-radius: 999px;
    text-align: center;
    transition: background var(--t-1), color var(--t-1);
  }
  .dispatch-badge:hover,
  .toggle:hover {
    background: var(--surface);
    color: var(--text);
  }
  /* La línea de quién, qué y estado se parte en estrecho en vez de salirse. */
  .dispatch-state {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .dispatch-kind {
    font-size: 12px;
  }
  .bot-pill {
    color: var(--text);
    font-weight: 700;
    white-space: nowrap;
  }
  .bot-pill > span {
    display: inline-block;
    vertical-align: middle;
  }
  .arrow {
    color: var(--soft);
  }
  .status::before {
    content: '' / '';
    display: inline-block;
    width: 6px;
    height: 6px;
    margin-right: 5px;
    border-radius: 50%;
    background: currentColor;
    vertical-align: middle;
  }
  .status.running { color: var(--blue); }
  .status.done { color: var(--green); }
  .status:is(.failed, .missing) { color: var(--red); }
  .status.blocked { color: var(--yellow); }
  .toggle {
    display: grid;
    place-items: center;
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    transition: background var(--t-1), color var(--t-1);
  }
  svg {
    transition: transform var(--t-2) var(--ease-out);
  }
  svg.open {
    transform: rotate(180deg);
  }
  .more {
    width: 100%;
    max-width: 480px;
    margin-top: 6px;
    padding: 12px 16px;
    border-radius: var(--r-2);
    background: var(--bg-dark);
    color: var(--soft);
    overflow-wrap: anywhere;
    animation: unfold var(--t-2) var(--ease-out);
  }
  .more p {
    margin: 4px 0 0;
    white-space: pre-wrap;
  }
  @keyframes unfold {
    from { opacity: 0; transform: translateY(-6px); }
  }
  @media (prefers-reduced-motion: reduce) {
    .more { animation: none; }
  }
</style>
