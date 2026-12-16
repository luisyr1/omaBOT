import { mount, tick, unmount } from 'svelte';
import { mockIPC } from '@tauri-apps/api/mocks';
import TasksView from '../src/lib/TasksView.svelte';
import { store } from '../src/lib/store.svelte';
import '../src/app.css';

// Página aislada tras reabrir la app. El informe solo existe en el puente, sin eventos.
export async function checkRecovery() {
  const reads: string[] = [];
  const unexpected: string[] = [];
  let pending = Promise.withResolvers<void>();
  mockIPC(async (command, args) => {
    const req = (args as { req: { type: string; task_id: string } }).req;
    switch (req?.type) {
      case 'list_plugins': return { plugins: [] };
      case 'get_task_goal': return { goal: null };
      case 'task_timeline': return { entries: [] };
      case 'list_dispatches': {
        const id = req.task_id;
        reads.push(id);
        await pending.promise;
        return { dispatches: [{
          id: 'entrega-' + id, task_id: id, bot_id: 'redactor', attempt: 1,
          state: 'done', started_at_ms: 1, ended_at_ms: 2, summary: 'Informe de ' + id,
        }] };
      }
      default: unexpected.push(req?.type ?? command);
    }
  });
  store.connection = { state: 'connected', socket: '' };
  store.tasks = ['actas', 'agenda', 'notas'].map(id => ({
    id, title: id, state: 'in_progress', assigned_bot_id: 'redactor', created_at_ms: 1, updated_at_ms: 2,
  }));
  store.taskLoadState = 'ready';
  store.openTasks({ taskId: 'actas' });
  const view = mount(TasksView, { target: document.body, props: {
    get taskId() { return store.view.kind === 'tasks' ? store.view.taskId : null; },
    botId: null,
  } });
  const panel = () => document.querySelector('.result')?.textContent?.trim() ?? '';
  const retry = () => [...document.querySelectorAll('.result button')]
    .find(button => button.textContent?.trim() === 'Volver a intentar') as HTMLButtonElement | undefined;
  const settle = async () => { await tick(); await new Promise(resolve => setTimeout(resolve, 0)); };
  try {
    await settle();
    const waiting = panel();
    pending.reject(new Error('Lectura ficticia fallida'));
    await settle();
    if (!retry() || !panel().includes('No se pudo leer')) {
      throw new Error(`Lecturas: ${reads}. Espera: «${waiting}». Tras el fallo: «${panel()}». Falta el reintento`);
    }
    if (!waiting.includes('Leyendo')) throw new Error('Falta el estado de espera');
    const box = retry()!.getBoundingClientRect();
    if (document.documentElement.clientWidth && (!box.width || box.left < 0 || box.right > innerWidth)) {
      throw new Error('El botón de reintento no cabe en la ventana');
    }
    pending = Promise.withResolvers<void>();
    retry()!.click();
    await settle();
    if (!panel().includes('Leyendo') || retry()) throw new Error('Se puede duplicar la lectura');
    pending.resolve();
    await settle();
    if (!panel().includes('Informe de actas') || retry()) throw new Error('No se recuperó el informe');

    pending = Promise.withResolvers<void>();
    document.getElementById('task-title-agenda')!.click();
    await settle();
    if (!panel().includes('Leyendo')) throw new Error('No se inició la segunda consulta');
    const late = pending;
    pending = Promise.withResolvers<void>();
    document.getElementById('task-title-notas')!.click();
    await settle();
    late.reject(new Error('Fallo tardío'));
    await settle();
    if (!panel().includes('Leyendo') || retry()) throw new Error('El fallo tardío alteró la espera');
    pending.resolve();
    await settle();
    if (!panel().includes('Informe de notas') || retry()) throw new Error('Se perdió la selección');
    if (reads.join() !== 'actas,actas,agenda,notas' || unexpected.length) {
      throw new Error(`Peticiones inesperadas: ${reads} / ${unexpected}`);
    }
  } finally {
    await unmount(view);
  }
}
