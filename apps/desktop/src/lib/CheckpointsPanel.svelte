<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import type { Checkpoint, CheckpointPreview } from './types';

  let { taskId }: { taskId: string } = $props();
  let points = $state<Checkpoint[]>([]);
  let pending = $state<{ point: Checkpoint; preview: CheckpointPreview }>();
  let busy = $state(false);
  let error = $state('');
  let message = $state('');

  async function run(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = '';
    message = '';
    try {
      await action();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function reload() {
    pending = undefined;
    return run(async () => { points = await api.checkpoints(taskId); });
  }

  function preview(point: Checkpoint) {
    pending = undefined;
    return run(async () => { pending = { point, preview: await api.previewCheckpoint(taskId, point.id) }; });
  }

  function restore() {
    const chosen = pending;
    if (!chosen) return;
    pending = undefined;
    return run(async () => {
      await api.restoreCheckpoint(taskId, chosen.point.id, chosen.preview.token);
      message = 'Worktree restaurado.';
      points = await api.checkpoints(taskId);
    });
  }

  onMount(() => { void reload(); });
</script>

<section aria-label="Puntos de control">
  <button onclick={reload} disabled={busy}>Actualizar</button>
  {#if busy}<p role="status">Comprobando la carpeta de trabajo de la tarea…</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if message}<p role="status">{message}</p>{/if}
  {#if points.length}
    <ul>
      {#each points as point, index (point.id)}
        <li>
          {new Date(point.created_at_ms).toLocaleString()} · {point.kind === 'btrfs' ? 'btrfs' : 'Git'}
          {#if index === 0} · Último turno{/if}
          <button onclick={() => preview(point)} disabled={busy}>Deshacer hasta aquí…</button>
        </li>
      {/each}
    </ul>
  {:else if !busy && !error}
    <p>No hay puntos de control disponibles.</p>
  {/if}
  {#if pending}
    <div class="preview">
      <h3>Cambios que aplicará la restauración</h3>
      <p>Se reemplazará el contenido de la carpeta de trabajo de la tarea. La rama y el índice de Git no cambian.</p>
      {#if pending.preview.diff}
        <pre>{pending.preview.diff}</pre>
      {:else}
        <p>Sin diferencias de Git visibles. Pueden cambiar metadatos o directorios vacíos.</p>
      {/if}
      {#if pending.preview.truncated}<p>La vista previa se ha recortado.</p>{/if}
      <button onclick={() => { pending = undefined; }}>Cancelar</button>
      <button onclick={restore}>Confirmar restauración</button>
    </div>
  {/if}
</section>

<style>
  section { padding: .8rem; overflow: auto; }
  li { margin-block: .4rem; }
  .preview { margin-block: 1rem; }
  pre { max-height: 45vh; overflow: auto; user-select: text; }
</style>
