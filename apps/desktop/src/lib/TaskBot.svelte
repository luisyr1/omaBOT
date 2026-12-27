<!-- Dónde está el bot de la tarea: en ella, en otra, en cola o parado, desde cuándo y en qué carpeta. -->
<script lang="ts">
  import { language, t } from './i18n';
  import { api } from './api';
  import { store } from './store.svelte';
  import { taskBotLine } from './tasks';
  import type { Task, TaskBot } from './types';

  let { task }: { task: Task } = $props();
  let at = $state<TaskBot>();
  let now = $state(Date.now());
  const bot = $derived(store.botById(task.assigned_bot_id));
  const line = $derived(at && taskBotLine(
    at, bot?.name ?? t('tasks.assistant', {}, $language),
    store.taskById(at.other_task_id ?? '')?.title, now, $language,
  ));

  $effect(() => {
    const id = task.id;
    // Un turno que empieza o acaba cambia la mascota; un encargo o un aviso, la tarea.
    void task.updated_at_ms;
    void task.state;
    void (task.assigned_bot_id && store.states[task.assigned_bot_id]);
    if (store.connection.state !== 'connected') return;
    let active = true;
    const read = async () => {
      // Un daemon anterior no lo sabe: no se enseña nada.
      const all = await api.listTaskBots().catch(() => undefined);
      if (!active) return;
      at = all?.find((t) => t.task_id === id);
      now = Date.now();
    };
    void read();
    const timer = setInterval(read, 30_000);
    return () => { active = false; clearInterval(timer); };
  });
</script>

{#if at && line && store.connected}
  <div class="where {line.tone}">
    <p>{line.text}</p>
    {#if at.folder}<p class="folder" title={at.folder}>{t('tasks.where.folder', {}, $language)} <span>{at.folder}</span></p>{/if}
  </div>
{/if}

<style>
  .where { position: relative; padding-left: 14px; font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
  .where::before { content: ''; position: absolute; left: 0; top: 0.5em; width: 7px; height: 7px; border-radius: 50%; background: var(--control-line); }
  .where.ok::before { background: var(--green); }
  .where.wait::before { background: var(--yellow); }
  .where.bad::before { background: var(--red); }
  p { margin: 0; }
  .folder { margin-top: 2px; font-size: 12px; }
  .folder span { font-family: var(--mono, monospace); }
</style>
