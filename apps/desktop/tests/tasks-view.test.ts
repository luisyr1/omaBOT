import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from './vite-server.ts';

test('Tareas distingue carga, error y vacío, y explica cuándo un PR necesita decisión', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    // Cada prueba crea y cierra su propio servidor y su almacén de idioma.
    const { languagePreference } = await vite.ssrLoadModule('/src/lib/i18n.ts');
    languagePreference.set('es');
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

    const unassigned = renderState('ready', [{
      id: 'sin-bot', title: 'Tarea personal', state: 'pending', created_at_ms: 1, updated_at_ms: 1,
    }]);
    assert.match(unassigned, /Cancelar tarea/);
    assert.match(unassigned, /conserva su historial/);
    assert.doesNotMatch(unassigned, /Asignar a un bot de desarrollo/);

    Object.assign(store, {
      bots: [{ ...bot, capabilities: ['dev'] }],
      connection: {
        state: 'connected', socket: 'simulado', capabilities: ['assign_unassigned_task'],
      },
    });
    const assignable = render(TasksView, { props: { taskId: null, botId: null } }).body;
    assert.match(assignable, /Asignar a un bot de desarrollo/);
    assert.match(assignable, /aparecerá en su bandeja/);

    const assigned = renderState('ready', [{
      id: 'con-bot', title: 'Tarea asignada', state: 'assigned', assigned_bot_id: bot.id,
      created_at_ms: 1, updated_at_ms: 1,
    }]);
    assert.doesNotMatch(assigned, /Cancelar tarea/);
    assert.doesNotMatch(assigned, /Asignar a un bot de desarrollo/);

    const failedWithPr = renderState('ready', [{
      id: 'fallida-con-pr', title: 'PR pendiente de sincronización', state: 'failed',
      pr_number: 42, created_at_ms: 1, updated_at_ms: 1,
    }]);
    assert.doesNotMatch(failedWithPr, /Cancelar tarea/);
    assert.doesNotMatch(failedWithPr, /Asignar a un bot de desarrollo/);

    const failedWithoutPr = renderState('ready', [{
      id: 'fallida', title: 'Tarea fallida', state: 'failed',
      created_at_ms: 1, updated_at_ms: 1,
    }]);
    assert.doesNotMatch(failedWithoutPr, /Asignar a un bot de desarrollo/);
  } finally {
    await vite.close();
  }
});

test('Tareas conserva el error de Tauri y oculta la cancelación en web', async () => {
  const helperServer = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const { taskActionFailureMessage } = await helperServer.ssrLoadModule('/src/lib/tasks.ts');
    assert.equal(taskActionFailureMessage('el turno sigue activo'), 'el turno sigue activo');
    assert.equal(taskActionFailureMessage(new Error('conflicto al guardar')), 'conflicto al guardar');
    assert.equal(taskActionFailureMessage(undefined), 'comprueba el estado de la tarea');
  } finally {
    await helperServer.close();
  }

  const vite = await createServer({
    mode: 'web',
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    // Cada prueba crea y cierra su propio servidor y su almacén de idioma.
    const { languagePreference } = await vite.ssrLoadModule('/src/lib/i18n.ts');
    languagePreference.set('es');
    const [{ default: TasksView }, { store }, { render }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/TasksView.svelte'),
      vite.ssrLoadModule('/src/lib/store.svelte.ts'),
      vite.ssrLoadModule('svelte/server'),
    ]);
    Object.assign(store, {
      taskLoadState: 'ready',
      tasks: [{ id: 'sin-bot-web', title: 'Tarea personal', state: 'pending', created_at_ms: 1, updated_at_ms: 1 }],
      bots: [],
      connection: { state: 'connected', socket: 'simulado' },
    });
    const body = render(TasksView, { props: { taskId: null, botId: null } }).body;
    assert.doesNotMatch(body, /Cancelar tarea/);
  } finally {
    await vite.close();
  }
});
