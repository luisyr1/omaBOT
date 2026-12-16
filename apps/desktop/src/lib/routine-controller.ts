import type { createRoutineApi } from './api';
import {
  expectedRoutineVersion, invalidateRoutine, isCurrentRoutine, isRoutineVersionConflict,
  readSchedule, reconcilingRoutineIds, routineSpec, routineState, selectRoutine, triggerFor,
} from './routine-editor.ts';
import type { RoutineSelection } from './routine-editor';
import type { DaemonEvent, Routine } from './types';

type Action = 'run' | 'delete';
type Confirmation = { routine: Routine; action: Action; stale?: boolean };

export function createRoutineDraft(routine?: Routine, botId = '') {
  return {
    botId: routine?.bot_id ?? botId,
    name: routine?.name ?? '',
    instruction: routine?.instruction ?? '',
    schedule: readSchedule(routine),
  };
}
export type RoutineDraft = ReturnType<typeof createRoutineDraft>;

export function routineControllerState() {
  return {
    rows: null as Routine[] | null,
    error: '',
    pendingIds: [] as string[],
    editor: undefined as (RoutineSelection & { draft: RoutineDraft }) | undefined,
    confirmation: undefined as Confirmation | undefined,
    conflict: false,
    conflictLoaded: false,
  };
}

export function createRoutineController(
  state: ReturnType<typeof routineControllerState>,
  api: ReturnType<typeof createRoutineApi>,
  connection: () => { connected: boolean; capabilities?: readonly string[] },
) {
  let generation = 0;
  const resetConflict = () => { state.conflict = false; state.conflictLoaded = false; };
  const conflictRoutine = () => {
    const id = (state.editor ?? state.confirmation)?.routine?.id;
    return state.conflictLoaded ? state.rows?.find((row) => row.id === id) : undefined;
  };
  function disconnect() {
    generation++;
    state.rows = null;
    state.conflictLoaded = false;
  }
  async function refresh() {
    if (!connection().connected) return;
    const request = ++generation;
    state.error = '';
    try {
      const rows = await api.listRoutines();
      if (request !== generation) return;
      state.rows = rows;
      state.pendingIds = [];
      state.conflictLoaded = state.conflict;
    } catch (reason) {
      if (request === generation) state.error = `No se pudieron leer las rutinas. ${String(reason)}`;
    }
  }
  async function onEvent(event: DaemonEvent) {
    if (event.type !== 'routine_changed' && event.type !== 'routine_deleted') return;
    state.pendingIds = reconcilingRoutineIds(state.pendingIds, event, state.rows);
    for (const selection of [state.editor, state.confirmation]) {
      if (selection && invalidateRoutine(selection, event)?.stale) selection.stale = true;
    }
    await refresh();
  }
  async function mutate<T>(selection: RoutineSelection, previous: Routine | undefined, send: (version?: number) => Promise<T>) {
    try {
      return await send(expectedRoutineVersion(previous, connection().capabilities));
    } catch (reason) {
      const id = selection.routine?.id;
      if (id && isRoutineVersionConflict(reason)) {
        if (!state.pendingIds.includes(id)) state.pendingIds = [...state.pendingIds, id];
        if (state.editor === selection || state.confirmation === selection) {
          selection.stale = true;
          state.conflict = true;
          state.conflictLoaded = false;
        }
        void refresh();
      }
      throw reason;
    }
  }
  function edit(routine?: Routine, botId?: string) {
    if (!selectRoutine({ routine }, state.pendingIds)) return false;
    resetConflict();
    state.editor = { routine, draft: createRoutineDraft(routine, botId) };
    return true;
  }
  function ask(routine: Routine, action: Action) {
    if (!selectRoutine({ routine }, state.pendingIds)) return false;
    resetConflict();
    state.confirmation = { routine, action };
    return true;
  }
  async function save(overwrite: boolean) {
    const editor = state.editor;
    const current = editor && routineState(editor, state);
    const previous = overwrite && current === 'changed' ? conflictRoutine() : editor?.routine;
    if (!editor || !connection().connected || (overwrite
      ? current !== 'changed' || !previous
      : current !== 'current')) {
      throw new Error('La rutina cambió. Cancela y vuelve a abrirla para ver la versión actual.');
    }
    const { botId, name, instruction, schedule } = editor.draft;
    const opened = editor.routine;
    const unchanged = !!opened && JSON.stringify(schedule) === JSON.stringify(readSchedule(opened));
    const spec = routineSpec(previous, {
      bot_id: botId, name: name.trim(), instruction: instruction.trim(),
      trigger: unchanged ? opened.trigger : triggerFor(schedule, opened?.trigger),
    });
    await mutate(editor, previous, (version) => api.saveRoutine(spec, previous?.id, version));
  }
  async function perform() {
    const selection = state.confirmation;
    if (!selection || !connection().connected || !isCurrentRoutine(selection, state.rows, state.pendingIds)) return;
    const { action, routine: { id } } = selection;
    if (action === 'delete') {
      await mutate(selection, selection.routine, (version) => api.deleteRoutine(id, version));
      return { action, id };
    }
    const { run } = await mutate(selection, selection.routine, (version) => api.runRoutineNow(id, version));
    return { action, run };
  }
  return {
    edit, ask, save, perform, refresh, disconnect, onEvent, conflictRoutine,
    closeEditor() { state.editor = undefined; resetConflict(); },
    closeConfirmation() { state.confirmation = undefined; resetConflict(); },
  };
}
