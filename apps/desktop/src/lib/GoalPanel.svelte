<script lang="ts">
  import { watchGoal } from './goal-watch';
  import { language, t } from './i18n';
  import { api } from './api';
  import { store } from './store.svelte';
  import type { GoalState, Task, TaskGoal } from './types';

  let { task }: { task: Task } = $props();
  let goal = $state<TaskGoal | null>(null);
  let editing = $state(false);
  let busy = $state(false);
  let error = $state('');
  let objective = $state('');
  let criteria = $state('');
  let iterations = $state<number | undefined>(4);
  let seconds = $state<number | undefined>(120);
  let dollars = $state<number | undefined>(1);
  let generation = $state(0);
  let eligible = $derived(!!task.assigned_bot_id && !['stopped', 'failed', 'merged', 'cancelled'].includes(task.state));

  const labels: Record<GoalState, string> = $derived({
    running: t('tasks.goal.running', {}, $language),
    done: t('tasks.goal.done', {}, $language),
    stopped: t('tasks.goal.stopped', {}, $language),
    blocked: t('tasks.goal.blocked', {}, $language),
    iteration_limit: t('tasks.goal.iteration_limit', {}, $language),
    time_limit: t('tasks.goal.time_limit', {}, $language),
    cost_limit: t('tasks.goal.cost_limit', {}, $language),
    interrupted: t('tasks.goal.interrupted', {}, $language),
  });

  function usd(micros: number) {
    return (micros / 1_000_000).toLocaleString($language, { maximumFractionDigits: 6 }) + ' USD';
  }

  $effect(() => {
    const id = task.id;
    if (!store.visible || !store.connected || busy) return;
    const before = generation;
    return watchGoal(
      () => api.taskGoal(id),
      value => { if (before === generation) goal = value; },
      e => { if (before === generation) error = String(e); },
    );
  });

  function configure() {
    if (goal) {
      objective = goal.spec.objective;
      criteria = goal.spec.criteria;
      iterations = goal.spec.max_iterations;
      seconds = goal.spec.timeout_s;
      dollars = goal.spec.max_cost_micros / 1_000_000;
    }
    editing = true;
    error = '';
  }

  async function start(e: SubmitEvent) {
    e.preventDefault();
    if (!iterations || !seconds || !dollars || busy || !eligible) return;
    busy = true;
    generation++;
    error = '';
    try {
      goal = await api.startTaskGoal(task.id, {
        objective, criteria, max_iterations: iterations, timeout_s: seconds,
        max_cost_micros: Math.round(dollars * 1_000_000),
      });
      editing = false;
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function stop() {
    if (goal?.state !== 'running' || busy) return;
    busy = true;
    generation++;
    error = '';
    try {
      await api.stop(goal.bot_id);
      goal = await api.taskGoal(task.id);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="goal" aria-label={t('tasks.goal.title', {}, $language)}>
  <div class="heading">
    <strong>{t('tasks.goal.title', {}, $language)}</strong>
    {#if goal?.state === 'running'}
      <button class="btn" onclick={stop} disabled={!store.connected || busy}>{t('tasks.goal.stop', {}, $language)}</button>
    {:else if eligible && !editing}
      <button class="btn" onclick={configure} disabled={!store.connected || busy}>{t('tasks.goal.continue', {}, $language)}</button>
    {/if}
  </div>
  {#if goal}
    <div class="meter" aria-hidden="true"><span style:transform="scaleX({Math.min(goal.iteration / goal.spec.max_iterations, 1)})"></span></div>
    <p aria-live="polite">
      <strong>{labels[goal.state]}</strong> · {t('tasks.goal.progress', {
        current: goal.iteration, limit: goal.spec.max_iterations,
        cost: usd(goal.cost_micros), budget: usd(goal.spec.max_cost_micros),
      }, $language)}
    </p>
    <p class="reason">{goal.reason}</p>
    {#if goal.verdict_reason && goal.verdict_reason !== goal.reason}
      <p class="reason">{goal.verdict ? t('tasks.goal.complete', {}, $language) : t('tasks.goal.incomplete', {}, $language)} {goal.verdict_reason}</p>
    {/if}
    {#if !editing}
      <details>
        <summary>{t('tasks.goal.details', {}, $language)}</summary>
        <p class="reason">{goal.spec.objective}</p>
        <p class="reason">{goal.spec.criteria}</p>
        <p>{t('tasks.goal.timeout', { seconds: goal.spec.timeout_s }, $language)}</p>
      </details>
    {/if}
  {:else if !editing}
    <p>{eligible ? t('tasks.goal.help', {}, $language) : t('tasks.goal.unavailable', {}, $language)}</p>
  {/if}
  {#if editing && goal?.state !== 'running'}
    <form onsubmit={start}>
      <label>{t('tasks.goal.objective', {}, $language)} <textarea class="textarea" bind:value={objective} maxlength="4000" rows="2" required></textarea></label>
      <label>{t('tasks.goal.criteria', {}, $language)} <textarea class="textarea" bind:value={criteria} maxlength="4000" rows="3" required placeholder={t('tasks.goal.placeholder', {}, $language)}></textarea></label>
      <div class="limits">
        <label>{t('tasks.goal.iterations', {}, $language)} <input class="input" type="number" bind:value={iterations} min="1" max="20" required /></label>
        <label>{t('tasks.goal.seconds', {}, $language)} <input class="input" type="number" bind:value={seconds} min="1" max="3600" required /></label>
        <label>{t('tasks.goal.cost', {}, $language)} <input class="input" type="number" bind:value={dollars} min="0.000001" max="20" step="0.000001" required /></label>
      </div>
      <div class="actions">
        <button type="submit" class="btn primary" aria-busy={busy} disabled={!store.connected || !eligible || busy}>{t('tasks.goal.start', {}, $language)}</button>
        <button type="button" class="btn" onclick={() => (editing = false)} disabled={busy}>{t('tasks.goal.cancel', {}, $language)}</button>
      </div>
    </form>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
</section>

<style>
  .goal { padding: .8rem 0; border-bottom: 1px solid var(--line); overflow-wrap: anywhere; }
  .heading, .actions { display: flex; align-items: center; gap: .5rem; flex-wrap: wrap; }
  .heading { justify-content: space-between; }
  .heading strong { color: var(--text-strong); font-size: 14px; font-weight: 700; }
  p { color: var(--soft); }
  p[role='alert'] { color: var(--red); }
  .meter { height: 5px; margin-block: .55rem .1rem; border-radius: 999px; background: var(--line); overflow: hidden; }
  .meter span { display: block; height: 100%; border-radius: inherit; background: var(--blue); transform-origin: 0 50%; transition: transform var(--t-3) var(--ease-out); }
  summary { min-height: 32px; align-content: center; cursor: pointer; color: var(--soft); font-weight: 700; }
  p, details { margin: .35rem 0; font-size: 13.5px; line-height: 1.45; }
  .reason { white-space: pre-wrap; }
  form, label { display: grid; gap: .3rem; }
  form { margin-top: .5rem; gap: .5rem; }
  label { font-size: 13px; font-weight: 800; color: var(--soft); }
  .input, .textarea { min-width: 0; padding: 8px 12px; font-size: 14px; font-weight: 600; }
  .textarea { min-height: 60px; }
  .limits { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: .4rem; }
</style>
