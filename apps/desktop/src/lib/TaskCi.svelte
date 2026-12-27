<script module lang="ts">
  // `merge_readiness` consulta la forja. Serializa las lecturas del tablero.
  let queue = Promise.resolve();
</script>

<script lang="ts">
  import { language, t } from './i18n';
  import { api } from './api';
  import { store } from './store.svelte';
  import { taskCiLabel, taskReadiness } from './tasks';
  import type { MergeReadiness, Task } from './types';

  let { task }: { task: Task } = $props();
  let result = $state<'loading' | 'error' | MergeReadiness>('loading');
  let retry = $state(0);
  const status = $derived.by((): { label: string; canRetry?: boolean; tone?: string } => {
    if (!store.connected) return { label: t('tasks.checks.offline', {}, $language) };
    if (!task.head_sha) return { label: t('tasks.checks.waiting', {}, $language) };
    if (result === 'loading') return { label: t('tasks.checks.loading', {}, $language) };
    if (result === 'error') return { label: t('tasks.checks.error', {}, $language), canRetry: true };
    const current = taskReadiness(task, result);
    if (!current || current.ci === 'unknown') return { label: t('tasks.checks.missing', {}, $language), canRetry: true };
    return { label: taskCiLabel(task, current, $language), tone: { success: 'ok', failure: 'bad', pending: 'wait' }[current.ci as string] };
  });

  $effect(() => {
    const { id, pr_number, head_sha } = task;
    void store.mergeVersion[id];
    void retry;
    result = 'loading';
    // Si se reconecta antes de renderizar, el booleano derivado sigue
    // siendo true. Observar la conexión invalida también esa lectura.
    if (store.connection.state !== 'connected' || !pr_number || !head_sha) return;
    let active = true;
    queue = queue.then(async () => {
      if (!active) return;
      try {
        const reply = await api.mergeReadiness(id);
        if (active) result = reply;
      } catch {
        if (active) result = 'error';
      }
    });
    return () => { active = false; };
  });
</script>

{#if task.pr_number}
  <span class="ci {status.tone ?? ''}" role="status">{t('tasks.checks.title', { status: status.label }, $language)}</span>
  {#if status.canRetry}
    <button type="button" class="btn" aria-label={t('tasks.checks.retry', { number: task.pr_number }, $language)}
      onclick={() => retry++}>{t('activity.retry', {}, $language)}</button>
  {/if}
{/if}

<style>
  .ci { display: flex; align-items: baseline; gap: 7px; font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
  .ci::before { content: ''; flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--control-line); }
  .ci.ok::before { background: var(--green); }
  .ci.bad::before { background: var(--red); }
  .ci.wait::before { background: var(--yellow); }
  .ci.bad { color: var(--red); }
  button.btn { align-self: flex-start; max-width: 100%; white-space: normal; overflow-wrap: anywhere; }
</style>
