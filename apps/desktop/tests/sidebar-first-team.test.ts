import assert from 'node:assert/strict';
import test from 'node:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { createServer } from './vite-server.ts';

test('Equipo muestra una sola fila por integrante confirmado al conectar y reconectar', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const [{ default: Sidebar }, { store }, { render }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/Sidebar.svelte'),
      vite.ssrLoadModule('/src/lib/store.svelte.ts'),
      vite.ssrLoadModule('svelte/server'),
    ]);
    const north = { id: 'n', name: 'Norte', is_front: true, engine: 'fake', mascot_seed: 1 };
    const pen = { ...north, id: 'p', name: 'Pluma', is_front: false, channel_id: 'dm-p' };
    function team(names: string[]) {
      const html = render(Sidebar).body.split('</section>')[0];
      assert.doesNotMatch(html, /\bCoordi\b/);
      assert.deepEqual(Array.from(html.matchAll(/title="Hablar con (\w+)/g), (m) => m[1]), names);
      const visible = html.replace(/<[^>]*>/g, '');
      assert.deepEqual(visible.match(/Norte|Pluma/g) ?? [], names);
      return visible;
    }

    Object.assign(globalThis, {
      window: { crypto, addEventListener() {} },
      document: { addEventListener() {}, visibilityState: 'hidden', documentElement: { classList: { toggle() {} } } },
    });
    let bots = Promise.withResolvers<unknown[]>();
    mockIPC((cmd) => {
      if (cmd === 'connection') return { state: 'connecting', socket: 'simulado' };
      if (cmd === 'visibility') return false;
      if (cmd === 'status') return { default_engine: 'fake' };
      if (cmd === 'list_bots') return bots.promise;
      if (cmd === 'take_link') return null;
      if (cmd === 'request') throw new Error('Solicitud opcional no simulada');
      return [];
    }, { shouldMockEvents: true });
    const connection = (state: string) => emit('omabot:connection', { state, socket: 'simulado' });
    const reload = store.reload.bind(store);
    let pending = Promise.resolve();
    store.reload = () => (pending = reload());
    await store.start();
    assert.match(team([]), /Cargando el equipo/);
    await connection('connected');
    assert.match(team([]), /Cargando el equipo/);
    bots.resolve([]);
    await pending;
    assert.ok(store.status, store.notice);
    assert.match(team([]), /Ajustes.*Bots y permisos/);

    // El corte y la reconexión pueden llegar sin un render intermedio.
    bots = Promise.withResolvers();
    await connection('disconnected');
    await connection('connected');
    assert.match(team([]), /Cargando el equipo/);
    bots.reject(new Error('lectura fallida'));
    await pending;
    assert.match(team([]), /No se pudo cargar el equipo/);

    bots = Promise.withResolvers();
    await connection('disconnected');
    assert.match(team([]), /Sin conexión/);
    await connection('connected');
    assert.match(team([]), /Cargando el equipo/);
    bots.resolve([pen]);
    await pending;
    assert.doesNotMatch(team(['Pluma']), /Norte|Preparar el equipo/);

    bots = Promise.withResolvers();
    await connection('disconnected');
    team(['Pluma']);
    await connection('connected');
    await emit('omabot:event', { type: 'bot_deleted', bot_id: pen.id });
    assert.match(team([]), /Cargando el equipo/);
    // La lista anterior a los eventos aún incluye a Pluma y no conoce a Norte.
    await emit('omabot:event', { type: 'bot_created', bot: north });
    assert.match(team(['Norte']), /Cargando el equipo/);
    bots.resolve([pen]);
    await pending;
    assert.match(team(['Norte']), /Preparar el equipo/);

    // El alta de Pluma también debe sobrevivir a una lectura anterior.
    bots = Promise.withResolvers();
    const refresh = store.reload();
    await emit('omabot:event', { type: 'bot_created', bot: pen });
    team(['Norte', 'Pluma']);
    bots.resolve([north]);
    await refresh;
    assert.doesNotMatch(team(['Norte', 'Pluma']), /Preparar el equipo/);
    await emit('omabot:event', { type: 'bot_deleted', bot_id: pen.id });
    assert.match(team(['Norte']), /Preparar el equipo/);

    // Dos lecturas en la misma conexión. La más antigua falla mientras espera la nueva.
    const previous = Promise.withResolvers<unknown[]>();
    bots = previous;
    const stale = store.reload();
    bots = Promise.withResolvers();
    const latest = store.reload();
    previous.reject(new Error('lectura caducada'));
    await stale;
    assert.match(team(['Norte']), /Cargando el equipo/);
    bots.resolve([pen, north]);
    await latest;
    assert.doesNotMatch(team(['Norte', 'Pluma']), /Preparar el equipo/);
  } finally {
    clearMocks();
    Reflect.deleteProperty(globalThis, 'window');
    Reflect.deleteProperty(globalThis, 'document');
    await vite.close();
  }
});
