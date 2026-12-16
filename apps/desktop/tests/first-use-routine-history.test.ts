import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Doble de Tauri: escuchar eventos responde al momento y cualquier otra orden
// queda pendiente, así que la prueba nunca llega a un daemon real.
const tauriDouble = `
  window.__TAURI_INTERNALS__ = {
    transformCallback: () => 1,
    invoke: cmd => cmd === 'plugin:event|listen' || cmd === 'plugin:event|unlisten' ? Promise.resolve(1) : new Promise(() => {}),
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
`;

const entry = `
  import '/src/app.css';
  import { mount, tick } from 'svelte';
  import RoutinesView from '/src/lib/RoutinesView.svelte';
  import { api } from '/src/lib/api.ts';
  import { store } from '/src/lib/store.svelte.ts';
  const settle = () => new Promise(resolve => setTimeout(resolve, 0)).then(() => tick());
  export async function check() {
    const calls = [];
    const replies = [];
    const rows = [
      { id: 'a', bot_id: 'bot', name: 'Faro', instruction: 'Resume', trigger: { kind: 'event', on: { kind: 'pr_merged' } }, enabled: true, catch_up: false, updated_at_ms: 1, tools: [], precheck: { kind: 'changed' }, max_runs: 3, session: 'fresh' },
      { id: 'b', bot_id: 'bot', name: 'Nube', instruction: 'Organiza', trigger: { kind: 'event', on: { kind: 'pr_merged' } }, enabled: true, catch_up: false, updated_at_ms: 2, tools: [], precheck: { kind: 'changed' }, max_runs: 3, session: 'fresh' },
    ];
    api.listRoutines = async () => rows;
    api.listRoutineRuns = id => {
      calls.push(id);
      return new Promise((resolve, reject) => replies.push({ id, resolve, reject }));
    };
    const changes = [];
    for (const name of ['runRoutineNow', 'deleteRoutine', 'saveRoutine', 'setRoutineEnabled']) {
      api[name] = async (...args) => { changes.push(name); throw Error('no debería llamarse: ' + name + args); };
    }
    const online = () => { store.connection = { state: 'connected', socket: '', capabilities: [] }; };
    online();
    store.bots = [{ id: 'bot', name: 'Bot de prueba' }];
    mount(RoutinesView, { target: document.body });
    await settle();
    const history = name => [...document.querySelectorAll('button')].find(button => button.getAttribute('aria-label') === 'Historial de ' + name);
    const section = () => document.querySelector('[aria-labelledby="routine-history-title"]');
    const title = () => section()?.querySelector('#routine-history-title');
    const status = () => section()?.querySelector('[role="status"]')?.textContent ?? '';
    const retry = () => [...(section()?.querySelectorAll('button') ?? [])].find(button => button.textContent.trim() === 'Reintentar');
    const fail = message => { throw Error(message + ' · consultas: ' + calls.join() + ' · historial: ' + (section()?.textContent ?? 'sin sección')); };
    if (!history('Faro')) fail('la lista de rutinas no se pintó');

    // Espera y deduplicación: volver a pulsar Historial con la lectura en curso no repite la consulta.
    history('Faro').click();
    await settle();
    if (calls.join() !== 'a' || !status().includes('Cargando')) fail('la primera lectura no aparece como espera');
    if (document.activeElement !== title()) fail('Historial no llevó el foco al título');
    history('Faro').click();
    await settle();
    if (calls.length !== 1) fail('Historial duplicó una consulta pendiente');

    // Error: aviso y Reintentar. Pulsar otra vez Historial de la misma rutina también reintenta.
    replies[0].reject(Error('fallo simulado'));
    await settle();
    if (!section().querySelector('[role="alert"]')?.textContent.includes('fallo simulado') || !retry()) fail('la lectura fallida no ofrece un reintento');
    history('Faro').click();
    await settle();
    if (calls.join() !== 'a,a' || !status().includes('Cargando') || retry()) fail('Historial de la misma rutina no reintentó tras el error');
    if (document.activeElement !== title()) fail('el foco no volvió al título al reintentar desde Historial');
    replies[1].reject(Error('fallo simulado otra vez'));
    await settle();

    // Reintentar con teclado: es un botón nativo, así que Intro o Espacio lo activan como un clic.
    const button = retry();
    if (!button || button.type !== 'button' || button.tabIndex < 0) fail('Reintentar no es alcanzable con teclado');
    button.focus();
    if (document.activeElement !== button) fail('Reintentar no recibe el foco');
    button.click();
    await settle();
    if (calls.join() !== 'a,a,a' || !status().includes('Cargando')) fail('Reintentar no repitió la lectura fallida');
    if (retry() || button.isConnected) fail('Reintentar sigue visible durante la espera');
    if (document.activeElement !== title()) fail('el foco se perdió al retirar Reintentar');

    // Corte y reconexión sin render intermedio con la lectura pendiente: la respuesta
    // anterior al corte se descarta y hay exactamente una lectura nueva.
    store.connection = { state: 'disconnected', socket: '', capabilities: [] };
    online();
    await settle();
    await settle();
    if (calls.join() !== 'a,a,a,a') fail('la reconexión rápida no inició exactamente una lectura');
    replies[2].resolve([{ id: 'old-a', routine_id: 'a', status: 'ok', started_at_ms: 1, finished_at_ms: 2, note: 'DATO ANTIGUO' }]);
    await settle();
    if (section().textContent.includes('DATO ANTIGUO') || !status().includes('Cargando')) fail('se mostró una respuesta anterior al corte');

    // Vacío distinto de espera y error.
    replies[3].resolve([]);
    await settle();
    if (!section().textContent.includes('Todavía no hay ejecuciones') || status() || section().querySelector('[role="alert"]')) fail('una respuesta vacía no se distingue');

    // Desconexión visible y reconexión: una sola lectura nueva.
    store.connection = { state: 'disconnected', socket: '', capabilities: [] };
    await settle();
    if (!section().textContent.includes('Sin conexión') || retry()) fail('el corte no se distingue en el historial');
    online();
    await settle();
    await settle();
    if (calls.join() !== 'a,a,a,a,a') fail('la reconexión no inició exactamente una lectura');

    // Descarte tardío: la respuesta de Faro que llega tras elegir Nube no se mezcla.
    history('Nube').click();
    await settle();
    if (calls.join() !== 'a,a,a,a,a,b' || !title()?.textContent.includes('Nube')) fail('no se consultó la rutina seleccionada');
    replies[4].resolve([{ id: 'late-a', routine_id: 'a', status: 'ok', started_at_ms: 1, finished_at_ms: 2, note: 'respuesta tardía Faro' }]);
    await settle();
    if (section().textContent.includes('respuesta tardía Faro') || !status().includes('Cargando')) fail('se mezcló una respuesta tardía de otra rutina');
    replies[5].resolve([{ id: 'run-b', routine_id: 'b', status: 'ok', started_at_ms: 2, finished_at_ms: 3, note: 'resultado Nube' }]);
    await settle();
    if (!section().textContent.includes('resultado Nube')) fail('no se mostró la respuesta de la rutina actual');
    if (changes.length) fail('el historial llamó a ' + changes.join());
    if (document.documentElement.scrollWidth > innerWidth) fail('el recorrido desborda el ancho de pantalla');
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'first-use-routine-history',
    load(id) {
      if (id === import.meta.filename) return entry;
      // El editor no interviene en el historial: un doble evita cargar sus dependencias.
      if (id.endsWith('/src/lib/RoutineEditor.svelte')) return '<p>Editor de prueba</p>';
      return null;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, formats: ['iife'], name: 'RoutineHistory' },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source ?? '';

test('el bundle exporta check y no conserva runas sin compilar', () => {
  assert.match(script, /\bRoutineHistory\b/);
  assert.doesNotMatch(script, /\$state\(/);
  assert.match(script, /check/);
});

for (const width of [480, 1280]) {
  test(`Historial de rutinas con dobles a ${width} px`, async t => {
    const dir = await mkdtemp(join(tmpdir(), 'routine-history-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const page = join(dir, 'index.html');
    // Chromium sin interfaz no baja de 500 px de ventana: el ancho exacto lo da un iframe.
    await writeFile(join(dir, 'panel.css'), css);
    await writeFile(join(dir, 'doubles.js'), `window.onerror = message => { parent.document.title = 'error al cargar: ' + message; };${tauriDouble}`);
    await writeFile(join(dir, 'panel.js'), script + `
      if (parent.document.title === 'esperando') {
        parent.document.title = 'iniciado';
        Promise.resolve().then(() => RoutineHistory.check()).then(() => parent.document.title = 'ok ' + innerWidth,
          error => parent.document.title = String(error));
      }`);
    await writeFile(page, `<!doctype html><meta charset="utf-8"><title>esperando</title><body style="margin:0">
      <iframe width="${width}" height="800" style="border:0" srcdoc='<link rel="stylesheet" href="panel.css"><body>
        <script src="doubles.js"></script><script src="panel.js"></script>'></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=15000', '--window-size=' + width + ',800',
      '--user-data-dir=' + join(dir, 'profile'), pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/s)?.[1], 'ok ' + width,
      `stdout: ${run.stdout.slice(-4000)}\nstderr: ${run.stderr.slice(-2000)}`);
  });
}
