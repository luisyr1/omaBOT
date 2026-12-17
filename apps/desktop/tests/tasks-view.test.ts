import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from './vite-server.ts';

test('Tareas distingue carga, error y vacío, y explica cuándo un PR necesita decisión', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const [{ default: TasksView }, { store }, { render }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/TasksView.svelte'),
      vite.ssrLoadModule('/src/lib/store.svelte.ts'),
      vite.ssrLoadModule('svelte/server'),
    ]);
    const bot = {
      id: 'bot-ficticio', name: 'Lupa', is_front: true, engine: 'fake', mascot_seed: 1,
      created_at_ms: 1, channel_id: 'canal-ficticio',
    };
    const renderState = (state: 'loading' | 'error' | 'ready', tasks: object[] = [], connected = true) => {
      Object.assign(store, {
        taskLoadState: state,
        tasks,
        bots: [bot],
        connection: { state: connected ? 'connected' : 'disconnected', socket: 'simulado' },
      });
      return render(TasksView, { props: { taskId: null, botId: null } }).body;
    };

    const loading = renderState('loading');
    assert.match(loading, /Cargando las tareas del equipo/);
    assert.doesNotMatch(loading, /Todavía no hay tareas/);

    const offline = renderState('loading', [], false);
    assert.match(offline, /Conéctate con el servicio de omaBOT/);
    assert.doesNotMatch(offline, /Cargando las tareas del equipo/);

    const error = renderState('error');
    assert.match(error, /No se pudieron cargar las tareas/);
    assert.match(error, /Volver a intentarlo/);
    assert.doesNotMatch(error, /Sin tareas/);

    const empty = renderState('ready');
    assert.match(empty, /Todavía no hay tareas/);
    assert.match(empty, /Ir al chat de Lupa/);

    const pr = renderState('ready', [{
      id: 'tarea-ficticia', title: 'Revisar el PR', state: 'awaiting_merge',
      created_at_ms: 1, updated_at_ms: 1,
    }]);
    assert.match(pr, /El PR está listo; te toca decidir si se integra\./);
  } finally {
    await vite.close();
  }
});
