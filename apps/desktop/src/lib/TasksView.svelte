<!--
  Tareas: el tablero del equipo por estado (con issue, PR, bot y rama, y enlaces a la forja si
  hay un complemento con URL base) y, al lado, la actividad de la tarea o del bot elegido. Si la
  tarea tiene worktree, el lateral muestra ficheros, cambios, notas por línea y terminal.
  La pestaña «PR» informa. La aprobación se hace en «PR listo» de Te necesita.
  Se pone al día en vivo con `task_created`, `task_updated`, `timeline_entry` y `merge_changed`;
  si la tarea elegida termina, «Terminadas» se abre para que su tarjeta siga a la vista.
-->
<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import CheckpointsPanel from './CheckpointsPanel.svelte';
  import DiffPanel from './DiffPanel.svelte';
  import GoalPanel from './GoalPanel.svelte';
  import TerminalPanel from './TerminalPanel.svelte';
  import WorktreeFiles from './WorktreeFiles.svelte';
  import MergePanel from './MergePanel.svelte';
  import Mascot from './Mascot.svelte';
  import TaskBot from './TaskBot.svelte';
  import TaskCi from './TaskCi.svelte';
  import { language, t as tr } from './i18n';
  import { api } from './api';
  import { isWeb } from './transport';
  import { lookFor } from './look';
  import { STATE_COLORS } from './mascot';
  import { store } from './store.svelte';
  import { CLOSED_PAGE, COLUMNS, countFinishedToday, localDayBounds, nextTaskPage, runningTaskForBot, taskActionFailureMessage, taskBoardColumn, taskColumn, taskLinks, taskPage, taskPageWithUnseen, taskStatus, when } from './tasks';
  import { flipList, reveal } from './work-motion';
  import './work-views.css';
  import { CAP_ASSIGN_UNASSIGNED_TASK, CAP_DEV, type Bot, type Task } from './types';

  const nameOf = (bot?: Bot) => bot?.name ?? tr('tasks.assistant', {}, $language);

  interface Props {
    taskId: string | null;
    botId: string | null;
    /** Pestaña con la que se abre (la bandeja abre «PR» en los PR listos). */
    openTab?: 'merge' | null;
    /** Lleva el foco al «Resultado» de `taskId` cuando se pinte («Ver el informe en Tareas»). */
    focusResult?: boolean;
  }
  let { taskId, botId, openTab = null, focusResult = false }: Props = $props();

  onMount(() => {
    if (!store.plugins.length) void store.loadPlugins();
    // «Ver cambios» de «PR listo»: el botón pulsado ya no está; el foco va a la pestaña del PR.
    if (openTab === 'merge') void tick().then(() => {
      if (document.activeElement === document.body) {
        document.querySelector<HTMLElement>('.tasks aside [role="tab"][aria-selected="true"]')?.focus();
      }
    });
  });
  let showClosed = $state(false);
  let showOther = $state(false);
  let otherLimit = $state(CLOSED_PAGE);
  let cancellation = $state.raw<{ title: string; error?: unknown } | null>(null);
  let assignment = $state.raw<{ title: string; bot: string; error?: unknown } | null>(null);
  let linkError = $state<string | null>(null);
  let taskActionBusy = $state(false);
  let closedLimit = $state(CLOSED_PAGE);
  const unseenDelivered = $derived(new Set(store.taskCounts.results));
  const closedTasks = $derived(store.tasks.filter(task => taskColumn(task, store.workDispatchOf(task.id)) === 'done'));
  const closed = $derived(taskPageWithUnseen(closedTasks, closedLimit, taskId, unseenDelivered));
  let knownUnseen = new Set<string>();
  $effect(() => {
    const unseen = unseenDelivered;
    if ([...unseen].some(id => !knownUnseen.has(id))) showClosed = true;
    knownUnseen = new Set(unseen);
  });

  // La tarea que se sigue no desaparece al terminar: se abren «Terminadas» y se lleva a la vista.
  let followed = '';
  $effect(() => {
    const task = store.taskById(taskId);
    const key = task && columnOf(task) === 'done' ? task.id : '';
    if (key && key !== followed) {
      showClosed = true;
      // Se lleva a la vista la propia tarjeta, aunque tenga otras terminadas por delante: mueve
      // la sección (si tiene alto máximo) y el tablero. Sin desplazamiento lateral, porque el
      // tablero apila columnas antes de desbordar a lo ancho.
      void tick().then(() => reveal(document.getElementById(`task-title-${key}`)?.closest('article')));
    }
    followed = key;
  });
  const unknown = $derived(store.tasks.filter((task) => taskBoardColumn(task.state) === 'other'));
  const other = $derived(taskPage(unknown, otherLimit, taskId));
  function showMore(section: 'done' | 'other', event: MouseEvent) {
    const button = event.currentTarget as HTMLButtonElement;
    const restoreFocus = document.activeElement === button;
    const next = section === 'done'
      ? nextTaskPage(closedLimit, closedTasks, closed.items)
      : nextTaskPage(otherLimit, unknown, other.items);
    if (section === 'done') closedLimit = next.limit;
    else otherLimit = next.limit;
    if (restoreFocus) void tick().then(() => {
      if (document.activeElement !== button && document.activeElement !== document.body) return;
      const target = next.firstAdded ? document.getElementById(`task-title-${next.firstAdded}`) : null;
      (target ?? document.getElementById(`tasks-${section}-summary`))?.focus();
    });
  }
  $effect(() => {
    if (taskId && unknown.some(t => t.id === taskId)) showOther = true;
  });

  async function cancelUnassignedTask(task: Task) {
    if (
      isWeb() || task.assigned_bot_id || task.pr_number
      || !['pending', 'failed', 'stopped'].includes(task.state)
      || taskActionBusy || !store.connected
    ) return;
    if (!window.confirm(tr('tasks.confirm', { title: task.title }, $language))) return;
    taskActionBusy = true;
    cancellation = null;
    try {
      await api.cancelUnassignedTask(task.id);
      cancellation = { title: task.title };
      await store.loadTasks();
    } catch (error) {
      cancellation = { title: task.title, error };
    } finally {
      taskActionBusy = false;
    }
  }

  const assignableBots = $derived(store.bots.filter(bot => bot.capabilities?.includes(CAP_DEV)));
  const canAssignUnassignedTask = $derived(
    !isWeb() && !!store.connection.capabilities?.includes(CAP_ASSIGN_UNASSIGNED_TASK),
  );
  async function assignUnassignedTask(task: Task, botId: string, select: HTMLSelectElement) {
    select.value = '';
    const bot = assignableBots.find(candidate => candidate.id === botId);
    if (
      !bot || !canAssignUnassignedTask || task.state !== 'pending' || task.assigned_bot_id
      || task.pr_number || taskActionBusy || !store.connected
    ) return;
    if (!window.confirm(tr('tasks.assignConfirm', { title: task.title, bot: nameOf(bot) }, $language))) return;
    taskActionBusy = true;
    assignment = null;
    try {
      await api.assignUnassignedTask(task.id, bot.id, task.updated_at_ms);
      assignment = { title: task.title, bot: nameOf(bot) };
      await store.loadTasks();
    } catch (error) {
      assignment = { title: task.title, bot: nameOf(bot), error };
    } finally {
      taskActionBusy = false;
    }
  }

  let resumable = $state<Record<string, boolean>>({});
  $effect(() => {
    const candidates = (showOther ? other.items : [])
      .filter((t) => t.state === 'failed' && t.pr_number && t.worktree_path);
    resumable = {};
    if (!store.connected) return;
    let active = true;
    for (const t of candidates) {
      void api.checkTaskResume(t.id).then(() => {
        if (active) resumable[t.id] = true;
      }).catch(() => { /* Sin confirmar que el PR siga abierto, no se ofrece retomar. */ });
    }
    return () => { active = false; };
  });

  const selectedTask = $derived(store.taskById(taskId));
  const selectedBot = $derived(store.botById(botId));
  const frontBot = $derived(store.bots.find((bot) => bot.is_front));

  /** Estado de la tarjeta teniendo en cuenta el último informe del bot (tareas sin PR). */
  function statusOf(t: Task) {
    const work = store.workDispatchOf(t.id);
    return taskStatus(t.state, work && { state: work.state, pr: !!t.pr_number, seen: store.seenResults.includes(work.id) }, $language);
  }
  /** Columna de la tarjeta: las entregadas sin PR salen de «En curso» (solo presentación). */
  const columnOf = (t: Task) => taskColumn(t, store.workDispatchOf(t.id));
  let todayStart = $state(localDayBounds().start);
  let finishedToday = $state<number | null>(null);
  let todayIncomplete = $state(true);
  let todayGeneration = 0;
  const todayKey = $derived(`${store.connected}:${store.taskLoadState}:${todayStart}:${store.tasks.map(t => {
    const work = store.workDispatchOf(t.id);
    return `${t.id}:${t.state}:${t.updated_at_ms}:${work?.id ?? ''}:${work?.state ?? ''}:${work?.ended_at_ms ?? ''}`;
  }).join('|')}`);
  $effect(() => {
    void todayKey;
    const generation = ++todayGeneration;
    const start = todayStart;
    const end = localDayBounds(new Date(start)).end;
    const tasks = store.tasks.slice();
    finishedToday = null;
    todayIncomplete = true;
    if (!store.connected || store.taskLoadState !== 'ready') return;
    void countFinishedToday(tasks, start, end, {
      current: () => generation === todayGeneration,
      timeline: (id, before) => api.taskTimeline(id, 100, before),
      work: async (id) => {
        if (!store.taskDispatchesFresh[id] && !await store.loadTaskDispatches(id)) return undefined;
        return store.workDispatchOf(id);
      },
    }).then(result => {
      if (result && generation === todayGeneration) { finishedToday = result.count; todayIncomplete = result.incomplete; }
    });
    return () => { todayGeneration++; };
  });
  onMount(() => {
    let timer: ReturnType<typeof setTimeout>;
    const refreshDay = () => {
      const day = localDayBounds();
      todayStart = day.start;
      clearTimeout(timer);
      timer = setTimeout(refreshDay, day.end - Date.now() + 50);
    };
    const visible = () => { if (!document.hidden) refreshDay(); };
    refreshDay();
    document.addEventListener('visibilitychange', visible);
    return () => { clearTimeout(timer); document.removeEventListener('visibilitychange', visible); todayGeneration++; };
  });
  const activeCount = $derived(store.tasks.filter(t => columnOf(t) === 'doing' && t.state !== 'stopped' && store.workDispatchOf(t.id)?.state !== 'blocked').length);
  const approvalCount = $derived(store.tasks.filter(t => t.state === 'awaiting_merge').length);
  const activeIncomplete = $derived(!store.connected || store.taskLoadState !== 'ready' || store.tasks.some(t =>
    !t.pr_number && (t.state === 'assigned' || t.state === 'in_progress') && !store.taskDispatchesFresh[t.id]));
  function runningTask(botId: string) {
    return runningTaskForBot(store.tasks, botId, id => store.workDispatchOf(id),
      (taskId, dispatchId) => !!store.taskDispatchesFresh[taskId] || !!store.liveDispatchesFresh[dispatchId]);
  }
  function shortTaskId(task: Task) {
    const short = task.id.slice(-8);
    return store.tasks.filter(t => t.id.endsWith(short)).length === 1 ? short : task.id;
  }
  // La tarjeta que cambia de columna viaja hasta la nueva (FLIP); el foco lo recoloca el efecto de abajo.
  let board = $state<HTMLElement | null>(null);
  let page = $state<HTMLElement | null>(null);
  const flip = flipList(() => board, { item: 'article.card', key: (el) => el.dataset.task, stage: () => page });
  /** Lo vacío ocupa menos: el sitio es para las columnas con tarjetas. */
  const widths = $derived(COLUMNS
    .map((col) => ({ id: col.id, count: store.tasks.filter((t) => columnOf(t) === col.id).length }))
    .map(({ count }) => count ? 'minmax(150px, 1fr)' : 'minmax(104px, 0.45fr)').join(' '));
  const layout = $derived(`${store.tasks.map((t) => `${t.id}:${columnOf(t)}`).join()}|${showClosed}|${closedLimit}|${store.taskLoadState === 'ready'}`);
  $effect.pre(() => {
    void layout;
    untrack(flip.before);
  });
  $effect(() => {
    void layout;
    untrack(flip.after);
  });

  /** Recorrido de una tarea. Sin PR no hay revisión ni aprobación: se entrega y ya está. */
  const STEPS = $derived([
    tr('tasks.column.todo', {}, $language), tr('tasks.column.doing', {}, $language),
    tr('tasks.step.review', {}, $language), tr('tasks.step.approval', {}, $language), tr('tasks.step.done', {}, $language),
  ]);
  function progressOf(t: Task): { step: number; of: string[]; tone: 'go' | 'you' | 'fix' | 'bad' | 'done' } {
    const column = columnOf(t);
    if (column === 'done' && t.state !== 'merged' && t.state !== 'failed' && t.state !== 'cancelled') return { step: 3, of: [STEPS[0], STEPS[1], tr('tasks.step.delivered', {}, $language)], tone: 'done' };
    if (t.state === 'merged') return { step: 5, of: STEPS, tone: 'done' };
    if (t.state === 'failed' || t.state === 'cancelled') return { step: t.pr_number ? 3 : 2, of: STEPS, tone: 'bad' };
    const step = { todo: 1, doing: t.state === 'in_review' || t.state === 'pr_open' || t.state === 'changes_requested' ? 3 : 2, merge: 4 }[column] ?? 1;
    const blocked = !t.pr_number && store.workDispatchOf(t.id)?.state === 'blocked';
    return { step, of: STEPS, tone: column === 'merge' || t.state === 'stopped' || blocked ? 'you' : t.state === 'changes_requested' ? 'fix' : 'go' };
  }
  /** Explicación en la tarjeta solo cuando pide algo o es la elegida; si no, queda para el lector. */
  const explains = (t: Task) => taskId === t.id || unseenDelivered.has(t.id)
    || ['awaiting_merge', 'changes_requested', 'stopped', 'failed'].includes(t.state)
    || (!t.pr_number && store.workDispatchOf(t.id)?.state === 'blocked');

  type TaskAnnouncement = { id: number; text: string };
  let announcements = $state<TaskAnnouncement[]>([]);
  // Tarjeta con el foco y cuál de sus controles: si la tarjeta cambia de columna se vuelve a
  // pintar, y el foco vuelve a ese mismo control, no a otro que la persona no eligió.
  let focusedTaskId = '';
  let focusedControl = 0;
  const CARD_CONTROLS = 'button:not([disabled]), a[href]';
  const cardOf = (el: Element | null) => el?.closest('article.card')?.querySelector('.title')?.id ?? '';
  function cardFocusIn(id: string, e: FocusEvent) {
    focusedTaskId = id;
    const card = e.currentTarget as HTMLElement;
    focusedControl = Math.max(0, [...card.querySelectorAll(CARD_CONTROLS)].indexOf(e.target as Element));
  }
  function cardFocusOut(id: string) {
    window.setTimeout(() => {
      // Fuera de la tarjeta (o sin dueño, ya restaurado si hacía falta), se olvida.
      if (focusedTaskId === id && cardOf(document.activeElement) !== `task-title-${id}`) focusedTaskId = '';
    });
  }
  let announcementId = 0;
  let pendingAnnouncementTaskIds = new Set<string>();
  let announcementTimer: ReturnType<typeof setTimeout> | null = null;
  let previousTaskStates = new Map<string, { signature: string; column: string }>();
  let hasTaskSnapshot = false;
  $effect(() => {
    const current = store.tasks.map((task) => {
      const work = store.workDispatchOf(task.id);
      // Cambiar de idioma no debe anunciar otra vez todas las tarjetas.
      return {
        task,
        column: columnOf(task),
        signature: `${task.state}:${work?.state ?? ''}:${statusOf(task).key}`,
      };
    });
    const nextStates = new Map(current.map(({ task, signature, column }) => [task.id, { signature, column }]));
    const movedFocusedTask = hasTaskSnapshot && current.find(({ task, column }) =>
      task.id === focusedTaskId && previousTaskStates.get(task.id)?.column !== column);

    if (hasTaskSnapshot) {
      const changed = current.filter(({ task, signature }) => {
        const previous = previousTaskStates.get(task.id);
        return previous && previous.signature !== signature;
      });
      if (changed.length) {
        for (const { task } of changed) pendingAnnouncementTaskIds.add(task.id);
        if (announcementTimer === null) {
          announcementTimer = setTimeout(() => {
            announcementTimer = null;
            const pending = pendingAnnouncementTaskIds;
            pendingAnnouncementTaskIds = new Set();
            const latest = store.tasks
              .filter((task) => pending.has(task.id))
              .map((task) => ({ task, status: statusOf(task) }));
            if (latest.length) {
              announcements = [...announcements, ...latest.map(({ task, status }) => ({
                id: ++announcementId,
                text: `${task.title}. ${status.label}. ${status.guidance}`,
              }))].slice(-12);
            }
          });
        }
      }
    }
    previousTaskStates = nextStates;
    hasTaskSnapshot = true;

    if (movedFocusedTask) {
      const id = movedFocusedTask.task.id;
      void tick().then(() => {
        if (focusedTaskId === id && document.activeElement === document.body) {
          // El mismo control que tenía el foco en la tarjeta (el título si ya no está).
          const title = document.getElementById(`task-title-${id}`);
          const controls = [...(title?.closest('article')?.querySelectorAll<HTMLElement>(CARD_CONTROLS) ?? [])];
          const fallback = movedFocusedTask.column === 'done' ? 'tasks-done-summary' : 'tasks-other-summary';
          (controls[focusedControl] ?? title ?? document.getElementById(fallback))?.focus();
        }
      });
    }
  });
  onDestroy(() => {
    if (announcementTimer !== null) clearTimeout(announcementTimer);
  });
  // Si la tarea seguida cambia de columna (p. ej. al entregar), su tarjeta vuelve a la vista.
  let followedColumn = '';
  $effect(() => {
    const task = store.taskById(taskId);
    const key = task ? `${task.id}:${columnOf(task)}` : '';
    if (key && key !== followedColumn && followedColumn.startsWith(`${task?.id}:`)) {
      void tick().then(() => reveal(document.getElementById(`task-title-${task?.id}`)?.closest('article')));
    }
    followedColumn = key;
  });
  // Los intentos de la tarea elegida traen el informe aunque se abra Tareas después de que llegue.
  let resultRead = $state<Promise<boolean> | null>(null);
  $effect(() => {
    resultRead = taskId && store.connected ? store.loadTaskDispatches(taskId) : null;
  });
  const result = $derived(selectedTask ? store.workDispatchOf(selectedTask.id) : undefined);
  const resultReady = $derived(!!result && result.state !== 'running');
  // Ver el «Resultado» es lo que quedaba por hacer: deja de contar en el globo y en el pie.
  $effect(() => {
    if (result?.state === 'done') store.markResultSeen(result.id);
  });
  // «Ver el informe en Tareas» y «Volver a intentar»: el foco va al «Resultado» de esa tarea en
  // cuanto se pinta, una sola vez. Mientras se lee tras reintentar, espera en el aviso «Leyendo el
  // informe…» para no quedarse sin dueño. La petición se olvida si la persona elige otra tarea o
  // pulsa una tecla o el ratón (el foco es suyo), y no se cumple si el foco ya está en otro sitio.
  let resultFocusFor = $state<string | null>(null);
  let resultSection = $state<HTMLElement>();
  let readingSection = $state<HTMLElement>();
  let errorSection = $state<HTMLElement>();
  $effect(() => {
    if (focusResult && taskId) resultFocusFor = taskId;
  });
  // Si el informe llega (p. ej. en una actualización) cuando el aviso de error tenía el foco, el
  // aviso desaparece con él: antes de pintar, se pide el foco para el «Resultado» de la misma tarea.
  // Solo si el aviso es de la tarea elegida: al abrir otra tarea, el aviso aún en pantalla es de la
  // anterior y su foco no se transfiere a un informe ajeno.
  $effect.pre(() => {
    if (!resultReady) return;
    untrack(() => {
      const id = selectedTask?.id;
      const section = errorSection;
      if (!id || !section?.isConnected || section.dataset.taskId !== id) return;
      if (section.contains(document.activeElement)) resultFocusFor = id;
    });
  });
  $effect(() => {
    if (resultFocusFor && resultFocusFor !== taskId) resultFocusFor = null;
  });
  function forgetResultFocus() {
    if (resultFocusFor) resultFocusFor = null;
  }
  function retryResult(id: string) {
    resultFocusFor = id;
    resultRead = store.loadTaskDispatches(id);
  }
  function applyResultFocus() {
    // Una sección que acaba de desmontarse (el error, al reintentar) puede seguir referenciada.
    const section = [resultSection, errorSection, readingSection].find((el) => el?.isConnected);
    if (!section || !resultFocusFor || resultFocusFor !== taskId) return;
    const final = section !== readingSection;
    if (final) resultFocusFor = null;
    const active = document.activeElement;
    if (active && active !== document.body && active !== readingSection) return;
    section.focus({ preventScroll: true });
    section.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }
  $effect(() => {
    if (!resultFocusFor || !(resultSection || errorSection || readingSection)) return;
    // Tras pintar: al cambiar de aviso a informe, el anterior ya no está en el documento.
    void tick().then(applyResultFocus);
  });
  // Columna de la tarea elegida: el efecto siguiente se repite solo si cambia de verdad, no en cada evento.
  const selectedColumn = $derived(taskId ? taskBoardColumn(store.taskById(taskId)?.state ?? '') : '');
  // Al elegir una tarea, o al cambiar de columna, su tarjeta se lleva a la vista: en estrecho el tablero tiene poco alto.
  $effect(() => {
    const id = taskId;
    void selectedColumn;
    if (id) void tick().then(() => reveal(document.getElementById(`task-title-${id}`)?.closest('article')));
  });
  const target = $derived(
    taskId ? ({ kind: 'task', id: taskId } as const) : botId ? ({ kind: 'bot', id: botId } as const) : null,
  );

  type Tab = 'activity' | 'files' | 'diff' | 'checkpoints' | 'terminal' | 'merge';
  let tab = $state<Tab>('activity');
  $effect(() => {
    if (openTab && taskId) tab = openTab;
  });
  const panel = $derived(
    (tab === 'files' || tab === 'diff' || tab === 'checkpoints') && !selectedTask?.worktree_path ? 'activity' :
    tab === 'merge' && !selectedTask?.pr_number ? 'activity' :
    tab === 'terminal' && (isWeb() || !(selectedTask?.worktree_path || selectedBot)) ? 'activity' : tab,
  );

  /** Abre la tarjeta «PR listo» de la tarea. */
  function openMerge(id: string, e: Event) {
    e.stopPropagation();
    const item = store.attention.find((a) => a.kind === 'pr_ready' && a.task_id === id);
    store.view = { kind: 'inbox', key: item?.key };
  }

  function open(url: string | undefined, e: Event) {
    e.preventDefault();
    linkError = null;
    if (url) api.openUrl(url).catch((err) => { linkError = String(err); });
  }

  function pickBot(id: string | undefined, e?: Event) {
    e?.stopPropagation();
    if (id) store.openTasks({ botId: id });
  }
</script>

<svelte:document onkeydowncapture={forgetResultFocus} onpointerdowncapture={forgetResultFocus} />

{#snippet steps(t: Task, named = false)}
  {@const p = progressOf(t)}
  <span class="steps {p.tone}" class:named aria-hidden="true">
    {#each p.of as name, i (name)}
      <span class:on={i < p.step} class:now={i === p.step - 1}><i></i>{#if named}{name}{/if}</span>
    {/each}
  </span>
{/snippet}

<main class="tasks wv" class:wide={panel !== 'activity'} bind:this={page}>
  <div class="board-wrap">
    <div class="task-announcements" aria-live="polite" aria-relevant="additions" aria-atomic="false">
      {#each announcements as announcement (announcement.id)}
        <p>{announcement.text}</p>
      {/each}
    </div>
    <header>
      <div>
        <h1>{tr('tasks.title', {}, $language)}</h1>
        <p class="lede">{tr('tasks.lede', {}, $language)}</p>
      </div>
      <div class="actions">
        <button class="btn quiet" onclick={() => store.loadTasks()} disabled={!store.connected || store.taskLoadState === 'loading'}>
          {store.taskLoadState === 'loading' ? tr('tasks.updating', {}, $language) : tr('tasks.reload', {}, $language)}
        </button>
        <button class="btn quiet" type="button" onclick={() => { store.view = { kind: 'minutes' }; }}>{tr('tasks.minutes', {}, $language)}</button>
      </div>
    </header>

    <p class="connection" role="status">{store.connected ? tr('tasks.connectionOnline', {}, $language) : tr('tasks.connectionOffline', {}, $language)}</p>

    <section class="metrics" aria-label={tr('tasks.metrics', {}, $language)}>
      <div><strong>{finishedToday ?? '—'}</strong> {tr('tasks.finishedToday', {}, $language)} <small>({Intl.DateTimeFormat().resolvedOptions().timeZone}){todayIncomplete ? ` · ${tr('tasks.incomplete', {}, $language)}` : ''}</small></div>
      <div><strong>{store.taskLoadState === 'ready' ? activeCount : '—'}</strong> {tr('tasks.activeCount', {}, $language)}{#if activeIncomplete}<small>{tr('tasks.incomplete', {}, $language)}</small>{/if}</div>
      <div><strong>{store.taskLoadState === 'ready' && store.connected ? approvalCount : '—'}</strong> {tr('tasks.approvalCount', {}, $language)}</div>
    </section>

    <div class="team" role="group" aria-label={tr('tasks.byBot', {}, $language)}>
      {#each store.bots as b (b.id)}
        {@const st = store.states[b.id]}
        {@const running = store.connected ? runningTask(b.id) : null}
        <button class="chip" aria-pressed={botId === b.id} onclick={() => pickBot(b.id)} title={tr('tasks.botTitle', { name: nameOf(b) }, $language)}>
          <span aria-hidden="true"><Mascot {...lookFor(b)} state={store.connected && st ? st : 'idle'} size={30} pad={0} still /></span>
          <span>{nameOf(b)}</span>
          <span class="st" style:color={st && store.connected ? STATE_COLORS[st] : 'var(--muted)'}>{store.connected && st ? tr(`tasks.bot.${st}`, {}, $language) : tr('tasks.botUnknown', {}, $language)}</span>
          {#if running}<span>{running.issue_number ? `#${running.issue_number}` : running.pr_number ? tr('tasks.prNumber', { number: running.pr_number }, $language) : `${tr('tasks.shortId', {}, $language)} ${shortTaskId(running)}`}</span>{/if}
        </button>
      {/each}
    </div>
    {#if linkError !== null}
      <p class="board-message" role="alert">{tr('tasks.linkError', { error: linkError }, $language)}</p>
    {/if}
    {#if cancellation}
      <p class="board-message" role="status">
        {'error' in cancellation
          ? tr('tasks.cancelError', { title: cancellation.title, error: taskActionFailureMessage(cancellation.error, $language) }, $language)
          : tr('tasks.cancelled', { title: cancellation.title }, $language)}
      </p>
    {/if}
    {#if assignment}
      <p class="board-message" role="status">
        {'error' in assignment
          ? tr('tasks.assignError', { title: assignment.title, error: taskActionFailureMessage(assignment.error, $language) }, $language)
          : tr('tasks.assigned', { title: assignment.title, bot: assignment.bot }, $language)}
      </p>
    {/if}

    {#snippet cards(items: Task[])}
          {#each items as t (t.id)}
            {@const links = taskLinks(store.plugins, t)}
            {@const bot = store.botById(t.assigned_bot_id)}
            {@const status = statusOf(t)}
            {@const work = store.workDispatchOf(t.id)}
            <article class="card" class:current={taskId === t.id} data-task={t.id} style:--tone={status.color} aria-labelledby={`task-title-${t.id}`}
              onfocusin={(e) => cardFocusIn(t.id, e)} onfocusout={() => cardFocusOut(t.id)}>
              <span class="task-status">
                <span class="state">{status.label}</span>
                <span class="guidance" class:unseen={!explains(t)}>{status.guidance}</span>
              </span>
              <button type="button" class="title" id={`task-title-${t.id}`} aria-pressed={taskId === t.id}
                onclick={() => store.openTasks({ taskId: t.id })}>{t.title}</button>
              <span class="refs">{t.pr_number ? tr('tasks.typePr', {}, $language) : t.issue_number ? tr('tasks.typeIssue', {}, $language) : tr('tasks.typeNoPr', {}, $language)}{!t.issue_number && !t.pr_number ? ` · ${tr('tasks.shortId', {}, $language)} ${shortTaskId(t)}` : ''}</span>
              {@render steps(t)}
              {#if t.issue_number || t.pr_number || t.repo}
              <div class="refs">
                {#if t.issue_number}
                  {#if links.issue}
                    <a href={links.issue} aria-label={tr('tasks.issue', { number: t.issue_number }, $language)} onclick={(e) => open(links.issue, e)}>#{t.issue_number}</a>
                  {:else}<span>#{t.issue_number}</span>{/if}
                {/if}
                {#if t.pr_number}
                  {#if links.pr}
                    <a href={links.pr} onclick={(e) => open(links.pr, e)}>{tr('tasks.prNumber', { number: t.pr_number }, $language)}</a>
                  {:else}<span>{tr('tasks.prNumber', { number: t.pr_number }, $language)}</span>{/if}
                {/if}
                {#if t.repo}<span class="repo">{t.repo}</span>{/if}
              </div>
              {/if}
              <TaskCi task={t} />
              {#if t.branch && taskId === t.id}<span class="branch" title={t.branch}>{t.branch}</span>{/if}
              {#if t.waiting_for_check}
                <span class="check-wait" role="status">{tr('tasks.waiting', {}, $language)}</span>
              {/if}
              {#if t.note}
                <!-- Nota de progreso (#363): la deja el bot sin despertar a nadie. -->
                <span class="note" title={tr('tasks.note', { time: when(t.note.at_ms, $language) }, $language)}>{t.note.text} · {when(t.note.at_ms, $language)}</span>
              {/if}
              {#if t.state === 'awaiting_merge' && t.pr_number}
                <button class="ready" onclick={(e) => openMerge(t.id, e)}>{tr('tasks.ready', {}, $language)}</button>
              {/if}
              {#if t.state === 'stopped' || (t.state === 'failed' && resumable[t.id])}
                <!-- Parada por la persona (#358): el worktree sigue como estaba. -->
                <button
                  class="ready"
                  title={t.state === 'failed'
                    ? tr('tasks.resumeFailed', {}, $language)
                    : tr('tasks.resumeStopped', {}, $language)}
                  disabled={!store.connected}
                  onclick={(e) => {
                    e.stopPropagation();
                    void store.resumeTask(t);
                  }}>{tr('tasks.resume', {}, $language)}</button
                >
              {/if}
              <div class="foot">
                {#if bot}
                  <button class="who" onclick={(e) => pickBot(bot.id, e)} title={tr('tasks.botTitle', { name: nameOf(bot) }, $language)}>
                    <Mascot {...lookFor(bot)} state={work?.state === 'running' && work.bot_id === bot.id && store.connected ? store.stateOf(bot.id) : 'idle'} size={24} pad={0} still />
                    {nameOf(bot)}
                  </button>
                {:else}
                  <span class="nobody">{tr('tasks.noBot', {}, $language)}</span>
                {/if}
                <time>{when(t.updated_at_ms, $language)}</time>
              </div>
              {#if !isWeb() && !t.assigned_bot_id && !t.pr_number && ['pending', 'failed', 'stopped'].includes(t.state)}
                <button
                  class="ready"
                  type="button"
                  title={tr('tasks.cancelHint', {}, $language)}
                  disabled={!store.connected || taskActionBusy}
                  onclick={(e) => { e.stopPropagation(); void cancelUnassignedTask(t); }}
                >{tr('tasks.cancel', {}, $language)}</button>
              {/if}
              {#if canAssignUnassignedTask && !t.assigned_bot_id && !t.pr_number && t.state === 'pending' && assignableBots.length}
                <select
                  class="ready"
                  aria-label={tr('tasks.assignTo', {}, $language)}
                  title={tr('tasks.assignHint', {}, $language)}
                  disabled={!store.connected || taskActionBusy}
                  onchange={(event) => assignUnassignedTask(t, event.currentTarget.value, event.currentTarget)}
                >
                  <option value="">{tr('tasks.assign', {}, $language)}</option>
                  {#each assignableBots as candidate (candidate.id)}
                    <option value={candidate.id}>{nameOf(candidate)}</option>
                  {/each}
                </select>
              {/if}
            </article>
          {:else}
            {#if store.tasks.length}<p class="none">{tr('tasks.none', {}, $language)}</p>{/if}
          {/each}
    {/snippet}
    {#if !store.connected && !store.tasks.length}
      <p class="board-message" role="status">{tr('tasks.offline', {}, $language)}</p>
    {:else if (store.taskLoadState === 'loading' || (store.taskLoadState === 'idle' && store.connected)) && !store.tasks.length}
      <p class="board-message plain" role="status">{tr('tasks.loading', {}, $language)}</p>
      <div class="skeleton ghosts" aria-hidden="true"><span></span><span></span><span></span></div>
    {:else if store.taskLoadState === 'error' && !store.tasks.length}
      <div class="board-message" role="alert">
        <p>{tr('tasks.loadError', {}, $language)}</p>
        <button class="btn" type="button" disabled={!store.connected} onclick={() => store.loadTasks()}>{tr('tasks.retry', {}, $language)}</button>
      </div>
    {:else}
      {#if store.taskLoadState === 'error'}
        <div class="board-message" role="alert">
          {tr('tasks.refreshError', {}, $language)}
          <button class="btn" type="button" disabled={!store.connected} onclick={() => store.loadTasks()}>{tr('tasks.retry', {}, $language)}</button>
        </div>
      {/if}
      {#if store.taskLoadState === 'ready' && !store.tasks.length}
        <section class="calm empty-state" aria-labelledby="tasks-empty-title">
          <Mascot {...lookFor(frontBot)} state={store.connected ? 'idle' : 'sleeping'} size={96} pad={10} />
          <h2 id="tasks-empty-title">{tr('tasks.empty', {}, $language)}</h2>
          <p>{tr('tasks.emptyHint', {}, $language)}</p>
          {#if frontBot}
            <button class="btn" type="button" onclick={() => store.openBot(frontBot)}>{tr('tasks.goChat', { name: nameOf(frontBot) }, $language)}</button>
          {/if}
        </section>
      {/if}
    <div class="board" class:bare={!store.tasks.length} style:--columns={widths} bind:this={board}>
      {#each COLUMNS as col (col.id)}
        {#if col.closed}
          <details class="col closed" bind:open={showClosed}>
            <summary id="tasks-done-summary">{tr(`tasks.column.${col.id}`, {}, $language)} <span class="count">{closed.total}</span>{#if unseenDelivered.size}{' · '}{tr('tasks.unseen', { count: unseenDelivered.size }, $language)}{/if}</summary>
            {#if showClosed}
              {@render cards(closed.items)}
              {#if closed.items.length < closed.total}
                <button class="btn" type="button" onclick={(event) => showMore('done', event)}>
                  {tr('tasks.more', { count: closed.total - closed.items.length }, $language)}
                </button>
              {/if}
            {/if}
          </details>
        {:else}
          {@const items = store.tasks.filter((task) => columnOf(task) === col.id)}
            <section class="col" aria-labelledby={`tasks-${col.id}`}>
              <h2 id={`tasks-${col.id}`}>{tr(`tasks.column.${col.id}`, {}, $language)} <span class="count">{items.length}</span></h2>
              {@render cards(items)}
            </section>
        {/if}
      {/each}
      {#if unknown.length}
        <details class="col closed" bind:open={showOther}>
          <summary id="tasks-other-summary">{tr('tasks.other', {}, $language)} <span class="count">{other.total}</span></summary>
          {#if showOther}
            {@render cards(other.items)}
            {#if other.items.length < other.total}
              <button class="btn" type="button" onclick={(event) => showMore('other', event)}>{tr('tasks.more', { count: other.total - other.items.length }, $language)}</button>
            {/if}
          {/if}
        </details>
      {/if}
    </div>
    {/if}
  </div>

  <!-- Al cambiar de tarea, ni el panel ni el informe deben heredar el desplazamiento anterior. -->
  {#key taskId}
  <aside aria-label={tr('tasks.panel', {}, $language)}>
    {#if target}
      <div class="ahead">
        {#if selectedTask}
          <span class="kicker"
            >{tr(`tasks.panel.${panel}`, {}, $language)}</span
          >
          <span class="atitle">{selectedTask.title}</span>
          {@render steps(selectedTask, true)}
          <span class="asub">
            <span class="state" style:--tone={statusOf(selectedTask).color}>{statusOf(selectedTask).label}</span>
            {#if selectedTask.assigned_bot_id}
              · <button class="link" onclick={() => pickBot(selectedTask.assigned_bot_id)}
                >{nameOf(store.botById(selectedTask.assigned_bot_id))}</button
              >
            {/if}
          </span>
          {#if selectedTask.assigned_bot_id}<TaskBot task={selectedTask} />{/if}
          {#if selectedTask.state === 'merged' && selectedTask.assigned_bot_id}
            <button
              class="btn"
              disabled={!store.connected || !!store.learningSkill}
              onclick={() => store.learnSkill({ kind: 'task', task_id: selectedTask.id })}
            >{store.learningSkill === selectedTask.id ? tr('tasks.drafting', {}, $language) : tr('tasks.saveSkill', {}, $language)}</button>
          {/if}
          {#if store.notice}<p role="status">{store.notice}</p>{/if}
        {:else if selectedBot}
          <span class="kicker">{panel === 'terminal' ? tr('tasks.botTerminal', {}, $language) : tr('tasks.botActivity', {}, $language)}</span>
          <span class="atitle">{nameOf(selectedBot)}</span>
          <span class="asub">
            <button class="link" onclick={() => store.openBot(selectedBot)}>{tr('tasks.openChat', {}, $language)}</button>
          </span>
        {:else}
          <span class="kicker">{tr('tasks.activity', {}, $language)}</span>
        {/if}
      </div>
      {#if selectedTask && result && resultReady}
        <!-- El informe del último intento: lo que la persona viene a buscar al terminar. -->
        <section class="result" aria-labelledby="task-result-title" tabindex="-1" bind:this={resultSection}>
          <h2 id="task-result-title">{tr('tasks.result', {}, $language)}</h2>
          <p class="rmeta">
            {nameOf(store.botById(result.bot_id))} · {tr(`tasks.dispatch.${result.state}`, {}, $language)}{result.attempt > 1 ? ` · ${tr('tasks.attempt', { count: result.attempt }, $language)}` : ''}{result.ended_at_ms ? ` · ${when(result.ended_at_ms, $language)}` : ''}
          </p>
          {#if result.summary}
            <p class="rtext">{result.summary}</p>
          {:else}
            <p class="rtext">{tr('tasks.noReport', {}, $language)}</p>
          {/if}
          {#if result.next}<p class="rtext next">{tr('tasks.next', { next: result.next }, $language)}</p>{/if}
          {#if frontBot}
            <button class="link" type="button" onclick={() => store.openBot(frontBot)}>{tr('tasks.chat', { name: nameOf(frontBot) }, $language)}</button>
          {/if}
        </section>
      {:else if selectedTask && resultRead}
        {#await resultRead}
          <section class="result" role="status" tabindex="-1" bind:this={readingSection}>
            <h2>{tr('tasks.result', {}, $language)}</h2>
            <p class="rmeta">{tr('tasks.reading', {}, $language)}</p>
          </section>
        {:then loaded}
          {#if !loaded}
            <section class="result" aria-labelledby="task-result-title" tabindex="-1" bind:this={errorSection}
              data-task-id={selectedTask.id}>
              <h2 id="task-result-title">{tr('tasks.result', {}, $language)}</h2>
              <p class="rtext" role="alert">{tr('tasks.readError', {}, $language)}</p>
              <button class="btn" type="button" onclick={() => retryResult(selectedTask.id)}>
                {tr('tasks.retryRead', {}, $language)}
              </button>
            </section>
          {/if}
        {/await}
      {/if}
      {#if selectedTask?.worktree_path || selectedTask?.pr_number || selectedBot}
        <div class="tabs" role="tablist">
          <button role="tab" aria-selected={panel === 'activity'} onclick={() => (tab = 'activity')}>{tr('tasks.activity', {}, $language)}</button>
          {#if selectedTask?.worktree_path}
            <button role="tab" aria-selected={panel === 'files'} onclick={() => (tab = 'files')}>{tr('tasks.files', {}, $language)}</button>
            <button role="tab" aria-selected={panel === 'diff'} onclick={() => (tab = 'diff')}>{tr('tasks.diff', {}, $language)}</button>
            <button role="tab" aria-selected={panel === 'checkpoints'} onclick={() => (tab = 'checkpoints')}>{tr('tasks.checkpoints', {}, $language)}</button>
          {/if}
          {#if (selectedTask?.worktree_path || selectedBot) && !isWeb()}
            <button role="tab" aria-selected={panel === 'terminal'} onclick={() => (tab = 'terminal')}>{tr('tasks.terminal', {}, $language)}</button>
          {/if}
          {#if selectedTask?.pr_number}
            <button role="tab" aria-selected={panel === 'merge'} onclick={() => (tab = 'merge')}
              >{selectedTask.state === 'awaiting_merge' ? tr('tasks.prReady', {}, $language) : tr('tasks.pr', {}, $language)}</button
            >
          {/if}
        </div>
      {/if}
      {#if panel === 'merge' && selectedTask}
        {#key selectedTask.id}
          <MergePanel taskId={selectedTask.id} onShowDiff={() => (tab = 'diff')} />
        {/key}
      {:else if panel === 'diff' && selectedTask}
        {#key selectedTask.id}
          <DiffPanel taskId={selectedTask.id} />
        {/key}
      {:else if panel === 'checkpoints' && selectedTask}
        {#key selectedTask.id}
          <CheckpointsPanel taskId={selectedTask.id} />
        {/key}
      {:else if panel === 'files' && selectedTask}
        {#key selectedTask.id}
          <WorktreeFiles taskId={selectedTask.id} />
        {/key}
      {:else if panel === 'terminal'}
        {#key `${target.kind}:${target.id}`}
          <TerminalPanel {target} botId={selectedTask?.assigned_bot_id ?? selectedBot?.id} />
        {/key}
      {:else}
        {#if selectedTask}
          {#key selectedTask.id}
            <GoalPanel task={selectedTask} />
          {/key}
        {/if}
        {#key `${target.kind}:${target.id}`}
          {#await import('./ActivityPanel.svelte') then { default: ActivityPanel }}
            <ActivityPanel {target} />
          {:catch}
            <p role="alert">{tr('tasks.timelineError', {}, $language)}</p>
          {/await}
        {/key}
      {/if}
    {:else}
      <div class="calm">
      <Mascot {...lookFor(frontBot)} state={store.connected ? 'idle' : 'sleeping'} size={64} pad={6} />
      <p class="hint">{tr('tasks.hint', {}, $language)}</p>
      </div>
    {/if}
  </aside>
  {/key}
</main>

<style>
  .tasks {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .tasks:has(aside) { grid-template-columns: minmax(0, 1fr) minmax(300px, 400px); }
  /* Sin nada elegido, el panel solo lo explica: el sitio es del tablero. */
  @media (min-width: 1051px) {
    .tasks:not(.wide):not(:has(aside > .ahead)) { grid-template-columns: minmax(0, 1fr) 270px; }
  }
  .tasks.wide {
    grid-template-columns: minmax(0, 1fr) minmax(420px, 55%);
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    align-self: flex-start;
    padding: 3px;
    border-radius: 12px;
    background: var(--neutral-wash);
  }
  .tabs button {
    min-height: 32px;
    border: 0;
    background: transparent;
    color: var(--muted);
    border-radius: 9px;
    padding: 4px 12px;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: background-color var(--t-2), color var(--t-1);
  }
  .tabs button:hover {
    color: var(--text-strong);
  }
  .tabs button[aria-selected='true'] {
    background: var(--surface);
    color: var(--text-strong);
    box-shadow: var(--edge), var(--lift-1);
  }
  .ready {
    align-self: flex-start;
    min-height: 32px;
    border: 0;
    background: var(--warning-wash);
    color: var(--yellow);
    border-radius: 9px;
    padding: 5px 11px;
    font-size: 12.5px;
    font-weight: 700;
    text-align: start;
    cursor: pointer;
    transition: background-color var(--t-1);
  }
  .ready:hover {
    background: var(--warning-tint);
  }
  .board-wrap {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 26px 24px 20px;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    /* Las columnas se apilan según el sitio del tablero, no el de la ventana: con el panel
       lateral abierto, cinco columnas no caben aunque la ventana sea ancha. */
    container: board-wrap / inline-size;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
  }
  header .actions {
    flex: none;
  }
  h1 {
    margin: 0;
    font-size: 28px;
    font-weight: 800;
    letter-spacing: -0.01em;
    color: var(--text-strong);
  }
  .lede {
    margin: 4px 0 0;
    color: var(--muted);
    font-size: 14px;
    font-weight: 500;
  }
  .team {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .connection { margin: 0; color: var(--muted); font-size: 12px; }
  .metrics { display: flex; flex-wrap: wrap; gap: 8px; }
  .metrics > div { flex: 1 1 150px; padding: 10px 12px; border-radius: var(--r-2); background: var(--surface); color: var(--text-strong); }
  .metrics strong { font-size: 20px; }
  .metrics small { display: block; color: var(--muted); }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-height: 36px;
    border: 0;
    background: transparent;
    border-radius: 999px;
    padding: 2px 12px 2px 4px;
    font-weight: 600;
    font-size: 13.5px;
    cursor: pointer;
    transition: background-color var(--t-1);
  }
  .chip:hover {
    background: var(--neutral-wash);
  }
  .chip[aria-pressed='true'] {
    background: var(--surface);
    box-shadow: var(--edge), var(--lift-1);
    color: var(--text-strong);
  }
  .chip .st {
    font-size: 12px;
  }
  .chip { min-width: 0; }
  .chip span { overflow-wrap: anywhere; }
  .board {
    display: grid;
    grid-template-columns: var(--columns);
    grid-template-rows: minmax(0, 1fr) auto;
    gap: 12px;
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-height: 0;
    overflow-y: auto;
    border-radius: var(--r-3);
    padding: 10px 8px;
    background: var(--neutral-wash);
  }
  .board.bare {
    display: none;
  }
  .ghosts {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
  .ghosts span {
    height: 132px;
  }
  .col.closed {
    max-height: 100%;
  }
  .closed article { margin-top: 8px; }
  h2, summary {
    margin: 0 4px 4px;
    font-size: 13px;
    font-weight: 700;
    color: var(--soft);
  }
  summary {
    min-height: 24px;
    cursor: pointer;
  }
  .count {
    color: var(--muted);
    font-weight: 500;
    margin-left: 3px;
  }
  .review {
    color: var(--green);
    font-weight: 600;
    white-space: nowrap;
  }
  .review.pending { color: var(--yellow); }
  .card {
    display: flex;
    flex-direction: column;
    gap: 7px;
    background: var(--surface-2);
    border-radius: 14px;
    padding: 12px 13px;
    box-shadow: var(--edge), var(--lift-1);
    transition: box-shadow var(--t-2), background-color var(--t-2);
  }
  .card:hover {
    box-shadow: var(--edge), var(--lift-2);
  }
  .card.current {
    box-shadow: inset 0 0 0 2px var(--blue), var(--lift-2);
  }
  .state {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--tone);
    font-size: 12.5px;
    font-weight: 600;
  }
  .state::before {
    content: '';
    width: 7px;
    height: 7px;
    flex: none;
    border-radius: 50%;
    background: currentColor;
  }
  /* Avance: un tramo por etapa. Al cambiar, el tramo nuevo se llena. */
  .steps {
    --step: var(--blue);
    display: flex;
    gap: 3px;
    margin-block: 2px;
  }
  .steps.you { --step: var(--yellow); }
  .steps.fix { --step: var(--orange); }
  .steps.bad { --step: var(--red); }
  .steps.done { --step: var(--green); }
  .steps > span { flex: 1; min-width: 0; }
  .steps i {
    display: block;
    height: 3px;
    border-radius: 2px;
    background: var(--neutral-tint);
    overflow: hidden;
  }
  .steps i::after {
    content: '';
    display: block;
    height: 100%;
    border-radius: inherit;
    background: color-mix(in srgb, var(--step) 55%, transparent);
    transform: scaleX(0);
    transform-origin: left;
    transition: transform var(--t-4) var(--ease-out), background-color var(--t-3);
  }
  .steps .on i::after { transform: none; }
  .steps .now i::after { background: var(--step); }
  .steps.named { gap: 5px; margin-block: 8px 4px; }
  .steps.named > span {
    font-size: 11.5px;
    font-weight: 500;
    line-height: 1.3;
    color: var(--muted);
  }
  .steps.named .now { color: var(--text-strong); font-weight: 700; }
  .steps.named i { height: 4px; margin-bottom: 5px; }
  .task-status {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .task-announcements {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
  .guidance {
    color: var(--muted);
    font-size: 12.5px;
    font-weight: 500;
    line-height: 1.4;
  }
  .guidance.unseen {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
  }
  .board-message {
    margin: 0;
    padding: 14px 18px;
    border-radius: var(--r-3);
    background: var(--surface);
    box-shadow: var(--edge), var(--lift-1);
    color: var(--text);
    font-weight: 500;
  }
  .board-message.plain { padding: 0; background: none; box-shadow: none; color: var(--muted); font-size: 14px; }
  .board-message .btn { margin-top: 8px; }
  .title {
    background: transparent;
    border: 0;
    padding: 0;
    text-align: start;
    cursor: pointer;
    font-size: 14.5px;
    font-weight: 700;
    color: var(--text-strong);
    line-height: 1.35;
    overflow-wrap: anywhere;
  }
  .board :is(button, a, summary):focus-visible {
    outline: 2px solid var(--text-strong);
    outline-offset: 2px;
  }
  .board .refs { overflow-wrap: anywhere; }
  @media (max-width: 1050px) {
    .tasks:has(aside), .tasks.wide { grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 3fr) minmax(0, 2fr); }
    /* En estrecho baja la página, no el tablero: la tarjeta elegida se lleva a la vista con 16 px
       libres hasta el borde, sin quedar pegada al panel de actividad. */
    .board-wrap { padding: 16px 12px; overflow-y: auto; scroll-padding-block: 16px; }
    /* Con una tarea o un bot elegido, el tablero solo tiene medio alto: sin la entradilla cabe
       el estado y el título de la tarjeta seguida encima de su actividad. */
    .tasks:has(.ahead) .lede { display: none; }
    /* Y al lado, el resultado tiene que verse sin bajar: menos aire y las etapas, sin nombre. */
    .tasks > aside { gap: 10px; padding: 14px 16px 10px; }
    .tasks .result { gap: 4px; padding: 10px 13px; }
    .result .rtext { font-size: 14px; line-height: 1.4; }
    .result .rtext.next { padding: 6px 10px; }
    .ahead .atitle { font-size: 17px; line-height: 1.25; }
    .tasks .ahead { gap: 0; }
    .ahead .steps.named > span { font-size: 0; }
    .ahead .steps.named i { margin-bottom: 0; }
  }
  @media (max-width: 1050px) and (max-height: 700px) {
    .tasks:has(aside .ahead) .board-wrap { gap: 8px; padding-block: 8px; }
    .tasks:has(aside .ahead) .team { flex-wrap: nowrap; overflow-x: auto; }
  }
  /* Menos sitio que cinco columnas de 180 px y sus huecos. */
  @container board-wrap (max-width: 947px) {
    /* Filas a la altura de su contenido: con `min-height: 0` en `.col` se encogían al alto
       del tablero y las tarjetas se montaban sobre la columna siguiente. */
    .board { grid-template-columns: repeat(auto-fit, minmax(min(100%, 210px), 1fr)); grid-template-rows: none; grid-auto-rows: max-content; align-content: start; overflow: auto; }
    .board:has(#tasks-delivered) { grid-template-columns: repeat(auto-fit, minmax(min(100%, 210px), 1fr)); grid-template-rows: none; grid-auto-rows: max-content; align-content: start; overflow: auto; }
    .board:has(#tasks-delivered) .col:has(.card.current) { grid-column: 1; grid-row: 1; }
    .col { overflow: visible; }
    .col.closed { max-height: none; }
  }
  /* Solo en viewport estrecho: el tablero no se desplaza por dentro y baja con la página, que
     desplaza `.board-wrap`. En escritorio, con el panel de actividad, el tablero conserva su scroll. */
  @media (max-width: 1050px) {
    .board, .board:has(#tasks-delivered) { flex: none; overflow: visible; }
  }
  @media (max-width: 600px) {
    .board, .board:has(#tasks-delivered) { grid-template-columns: minmax(0, 1fr); }
  }
  .refs {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 10px;
    font-size: 12.5px;
    font-weight: 500;
    color: var(--muted);
  }
  .refs a {
    color: var(--blue);
    font-weight: 800;
    text-decoration: none;
  }
  .refs a:hover {
    text-decoration: underline;
  }
  .repo {
    color: var(--muted);
  }
  .branch {
    font-family: var(--mono);
    font-size: 11.5px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .foot {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .who {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 28px;
    border: 0;
    background: transparent;
    padding: 0;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }
  .who:hover {
    color: var(--text-strong);
  }
  .nobody {
    font-size: 12.5px;
    color: var(--muted);
  }
  time {
    margin-left: auto;
    font-size: 12px;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    color: var(--muted);
  }
  .none {
    margin: 0 4px;
    color: var(--muted);
    font-size: 13px;
    font-weight: 500;
  }
  aside {
    background: var(--bg-dark);
    padding: 26px 20px 12px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    min-height: 0;
    overflow: hidden;
  }
  .calm .hint { font-size: 13.5px; }
  aside:has(> .result) {
    overflow-y: auto;
  }
  /* El informe puede ocupar todo el alto. Deja espacio para el contenido de la pestaña. */
  .tasks.wide .result ~ :global(:last-child) {
    min-height: 15rem;
  }
  .ahead {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .kicker {
    font-size: 13px;
    font-weight: 500;
    color: var(--muted);
  }
  .atitle {
    font-size: 19px;
    font-weight: 900;
    color: var(--text-strong);
    overflow-wrap: anywhere;
  }
  .asub {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    font-size: 13.5px;
    font-weight: 500;
    color: var(--soft);
  }
  .asub .state { font-size: 13.5px; align-self: center; }
  .link {
    border: 0;
    background: transparent;
    padding: 0;
    color: var(--blue);
    font-weight: 800;
    cursor: pointer;
  }
  .result {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    padding: 16px 18px;
    border-radius: var(--r-3);
    background: var(--surface);
    box-shadow: var(--edge), var(--lift-2);
    animation: wv-rise var(--t-3) var(--ease-out) backwards;
  }
  .result h2 {
    margin: 0;
    font-size: 16px;
    color: var(--text-strong);
  }
  .result:focus-visible {
    outline: 2px solid var(--text-strong);
    outline-offset: 2px;
  }
  .rmeta {
    margin: -6px 0 0;
    font-size: 12.5px;
    font-weight: 500;
    color: var(--muted);
  }
  .rtext {
    margin: 0;
    color: var(--text-strong);
    font-size: 14.5px;
    font-weight: 500;
    line-height: 1.55;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 30vh;
    overflow: auto;
  }
  .rtext.next {
    align-self: stretch;
    flex: none;
    padding: 10px 13px;
    border-radius: var(--r-2);
    background: var(--success-wash);
    font-weight: 600;
  }
  .hint {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }
  .check-wait {
    color: var(--soft);
    font-size: 12px;
  }
  .note {
    padding-inline-start: 9px;
    border-inline-start: 2px solid var(--neutral-tint);
    font-size: 12.5px;
    font-weight: 500;
    line-height: 1.4;
    color: var(--soft);
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  @media (prefers-reduced-motion: reduce) {
    .result { animation: none; }
  }
</style>
