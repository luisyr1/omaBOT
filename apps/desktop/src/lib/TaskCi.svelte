<script module lang="ts">
  // `merge_readiness` consulta la forja. Serializa las lecturas del tablero.
  let queue = Promise.resolve();
</script>

<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import { taskCiLabel, taskReadiness } from './tasks';
  import type { MergeReadiness, Task } from './types';

  let { task }: { task: Task } = $props();
  let result = $state<'loading' | 'error' | MergeReadiness>('loading');
  let retry = $state(0);
  const status = $derived.by(() => {
    if (!store.connected) return { label: 'Sin conexión. Se consultarán los controles al reconectar.' };
    if (!task.head_sha) return { label: 'Esperando la versión del PR' };
    if (result === 'loading') return { label: 'Consultando controles…' };
    if (result === 'error') return { label: 'No se pudieron consultar los controles', canRetry: true };
    const current = taskReadiness(task, result);
    if (!current || current.ci === 'unknown') return { label: 'Sin datos para esta versión', canRetry: true };
    return { label: taskCiLabel(task, current) };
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
  <span role="status">Comprobaciones · {status.label}</span>
  {#if status.canRetry}
    <button type="button" class="btn" aria-label={`Reintentar consulta de controles del PR #${task.pr_number}`}
      onclick={() => retry++}>Reintentar</button>
  {/if}
{/if}

<style>
  span { font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
  button.btn { align-self: flex-start; max-width: 100%; white-space: normal; overflow-wrap: anywhere; }
</style>
