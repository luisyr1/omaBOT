import assert from 'node:assert/strict';
import { test } from 'node:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { createServer } from './vite-server.ts';
import {
  bytesToBase64,
  createWebTransport,
  invoke,
  isWeb,
  listen,
  setTransport,
  takeWebToken,
  webSocketUrl,
  type SocketLike,
  type TransportEvent,
} from '../src/lib/transport.ts';

const AUTH = 'clave-de-prueba';

/** Servidor falso: cada conexión es un socket que guarda lo enviado y deja responder. */
function fakeServer() {
  const sockets: FakeSocket[] = [];
  const timers: { run: () => void; ms: number }[] = [];
  class FakeSocket implements SocketLike {
    readyState = 0;
    sent: unknown[] = [];
    onopen: ((event: unknown) => void) | null = null;
    onmessage: ((event: { data: unknown }) => void) | null = null;
    onclose: ((event: unknown) => void) | null = null;
    onerror: ((event: unknown) => void) | null = null;
    url: string;
    constructor(url: string) {
      this.url = url;
    }
    send(data: string) {
      this.sent.push(JSON.parse(data));
    }
    close() {
      this.drop();
    }
    accept() {
      this.readyState = 1;
      this.onopen?.({});
    }
    reply(message: unknown) {
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    drop() {
      if (this.readyState === 3) return;
      this.readyState = 3;
      this.onclose?.({});
    }
  }
  const opened: string[] = [];
  const transport = createWebTransport({
    url: 'ws://127.0.0.1:4321/ws',
    auth: AUTH,
    socket: (url) => {
      opened.push(url);
      const socket = new FakeSocket(url);
      sockets.push(socket);
      return socket;
    },
    setTimer: (run, ms) => timers.push({ run, ms }),
    clearTimer: () => {},
    openUrl: (url) => opened.push(`abrir:${url}`),
    maxAttachmentBytes: 8,
  });
  return { transport, sockets, timers, opened, last: () => sockets[sockets.length - 1] };
}

test('fuera de la compilación web se usa Tauri tal cual', async (t) => {
  Object.defineProperty(globalThis, 'window', { value: { crypto }, configurable: true });
  t.after(() => {
    clearMocks();
    Reflect.deleteProperty(globalThis, 'window');
  });
  assert.equal(isWeb(), false);
  const calls: [string, unknown][] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    return cmd === 'list_bots' ? [{ id: 'b1' }] : null;
  });
  assert.deepEqual(await invoke('list_bots'), [{ id: 'b1' }]);
  await invoke('request', { req: { type: 'status' } });
  assert.deepEqual(calls.map(([cmd]) => cmd), ['list_bots', 'request']);
  assert.deepEqual(calls[1][1], { req: { type: 'status' } });
});

test('autentica primero y manda las llamadas que esperaban a la conexión', async () => {
  const server = fakeServer();
  const socket = server.last();
  assert.equal(socket.url, 'ws://127.0.0.1:4321/ws');
  const bots = server.transport.invoke('list_bots');
  const status = server.transport.invoke('request', { req: { type: 'status' } });
  assert.deepEqual(socket.sent, []);
  socket.accept();
  assert.deepEqual(socket.sent, [
    { auth: AUTH },
    { id: 1, cmd: 'list_bots', args: {} },
    { id: 2, cmd: 'request', args: { req: { type: 'status' } } },
  ]);
  socket.reply({ id: 2, err: 'omabotd no responde' });
  socket.reply({ id: 1, ok: [{ id: 'b1' }] });
  assert.deepEqual(await bots, [{ id: 'b1' }]);
  await assert.rejects(status, (e) => e === 'omabotd no responde');

  // Ya abierto, la llamada sale enseguida; el error estructurado llega intacto.
  const structured = server.transport.invoke('request_structured', { req: { type: 'x' } });
  assert.deepEqual(socket.sent.at(-1), { id: 3, cmd: 'request_structured', args: { req: { type: 'x' } } });
  const error = { kind: 'daemon', code: 'internal', message: 'Fallo' };
  socket.reply({ id: 3, err: error });
  await assert.rejects(structured, (e) => assert.deepEqual(e, error) === undefined);
});

test('api.sendMessage manda por el WebSocket el send_message del escritorio y devuelve su Accepted', async (t) => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  // El mismo grafo de módulos: `api.ts` usa el transporte que se fija aquí.
  const [{ api }, transport] = await Promise.all([
    vite.ssrLoadModule('/src/lib/api.ts'),
    vite.ssrLoadModule('/src/lib/transport.ts'),
  ]);
  const server = fakeServer();
  transport.setTransport(server.transport);
  t.after(() => transport.setTransport(null));
  const socket = server.last();
  socket.accept();

  const sent = api.sendMessage('canal-1', 'Hola', ['adj1'], 'steer', {
    inReplyTo: 'msg-0', clientId: 'envio-1', effort: 'high',
  });
  assert.deepEqual(socket.sent.at(-1), {
    id: 1,
    cmd: 'send_message',
    args: {
      channel: 'canal-1', text: 'Hola', attachments: ['adj1'], mode: 'steer',
      inReplyTo: 'msg-0', clientId: 'envio-1', effort: 'high',
    },
  });
  const accepted = {
    message_id: 'msg-1', channel_id: 'canal-1', bot_id: 'b1', reply_id: 'msg-2',
    responders: [], delivery: 'started',
  };
  socket.reply({ id: 1, ok: accepted });
  assert.deepEqual(await sent, accepted);

  // Sin opciones, los campos opcionales no viajan (JSON omite `undefined`).
  const plain = api.sendMessage('canal-1', 'Otra');
  assert.deepEqual(socket.sent.at(-1), {
    id: 2, cmd: 'send_message', args: { channel: 'canal-1', text: 'Otra', attachments: [], mode: 'queue' },
  });
  socket.reply({ id: 2, err: 'sin conexión con omabotd' });
  await assert.rejects(plain, (e) => e === 'sin conexión con omabotd');
});

test('reparte los eventos del servidor y deja de avisar al quitar la escucha', async () => {
  const server = fakeServer();
  const socket = server.last();
  socket.accept();
  const events: unknown[] = [];
  const connections: TransportEvent<{ state: string }>[] = [];
  const stop = await server.transport.listen('omabot:event', (e) => events.push(e.payload));
  await server.transport.listen<{ state: string }>('omabot:connection', (e) => connections.push(e));
  socket.reply({ event: 'omabot:event', payload: { type: 'bot_state', bot_id: 'b1' } });
  socket.reply({ event: 'omabot:connection', payload: { state: 'connected', socket: 'web' } });
  socket.reply('no es un objeto');
  stop();
  socket.reply({ event: 'omabot:event', payload: { type: 'otro' } });
  assert.deepEqual(events, [{ type: 'bot_state', bot_id: 'b1' }]);
  assert.equal(connections.length, 1);
  assert.equal(connections[0].event, 'omabot:connection');
  assert.equal(connections[0].payload.state, 'connected');
});

test('los adjuntos viajan en base64 y respetan el límite', async () => {
  const server = fakeServer();
  const socket = server.last();
  socket.accept();
  const bytes = new Uint8Array([0, 1, 2, 250, 255]);
  const upload = server.transport.invoke('upload_attachment', bytes, {
    headers: { 'x-name': encodeURIComponent('captura ñ.png'), 'x-mime': encodeURIComponent('image/png') },
  });
  assert.deepEqual(socket.sent.at(-1), {
    id: 1,
    cmd: 'upload_attachment',
    args: { name: 'captura ñ.png', mime: 'image/png', data: bytesToBase64(bytes) },
  });
  socket.reply({ id: 1, ok: { id: 'adj1', name: 'captura ñ.png', size: 5 } });
  assert.deepEqual(await upload, { id: 'adj1', name: 'captura ñ.png', size: 5 });

  const sent = socket.sent.length;
  await assert.rejects(
    server.transport.invoke('upload_attachment', new Uint8Array(9), { headers: { 'x-name': 'grande' } }),
    /supera el tamaño máximo/,
  );
  assert.equal(socket.sent.length, sent, 'un fichero demasiado grande no sale de la página');

  const read = server.transport.invoke<ArrayBuffer>('attachment_bytes', { id: 'adj1' });
  socket.reply({ id: 2, ok: bytesToBase64(bytes) });
  assert.deepEqual(new Uint8Array(await read), bytes);
});

test('al cerrarse, falla lo pendiente, avisa y reconecta autenticando otra vez', async () => {
  const server = fakeServer();
  const first = server.last();
  first.accept();
  const connections: unknown[] = [];
  await server.transport.listen('omabot:connection', (e) => connections.push(e.payload));
  const pending = server.transport.invoke('status');
  first.drop();
  await assert.rejects(pending, /Se ha cerrado la conexión/);
  assert.deepEqual(connections, [
    { state: 'disconnected', socket: 'web', error: 'Se ha cerrado la conexión con omaBOT web.', retry_in_ms: 500 },
  ]);
  assert.equal(server.timers.length, 1);
  server.timers[0].run();
  const second = server.last();
  assert.notEqual(second, first);
  const again = server.transport.invoke('status');
  second.accept();
  assert.deepEqual(second.sent, [{ auth: AUTH }, { id: 2, cmd: 'status', args: {} }]);
  second.reply({ id: 2, ok: { type: 'status' } });
  assert.deepEqual(await again, { type: 'status' });

  // La espera crece mientras siga cayéndose.
  second.drop();
  server.timers[1].run();
  server.last().drop();
  assert.deepEqual(server.timers.map((timer) => timer.ms), [500, 500, 1000]);

  server.transport.close();
  await assert.rejects(server.transport.invoke('status'), /Se ha cerrado la conexión/);
});

test('lo que solo existe en el escritorio se resuelve en la página', async () => {
  const server = fakeServer();
  const socket = server.last();
  socket.accept();
  assert.equal(await server.transport.invoke('visibility'), true);
  assert.equal(await server.transport.invoke('notify', { title: 'Aviso' }), null);
  await server.transport.invoke('open_url', { url: 'https://example.invalid/pr/1' });
  assert.ok(server.opened.includes('abrir:https://example.invalid/pr/1'));
  await assert.rejects(server.transport.invoke('open_url', { url: 'file:///etc/passwd' }), /http\(s\)/);
  assert.deepEqual(socket.sent, [{ auth: AUTH }], 'nada de esto llega al servidor');

  // Lo demás lo decide el servidor (p. ej., «no disponible en la versión web»).
  const terminal = server.transport.invoke('open_terminal', { botId: 'b1' });
  socket.reply({ id: 1, err: 'no disponible en la versión web' });
  await assert.rejects(terminal, (e) => e === 'no disponible en la versión web');
});

test('el token sale del fragmento, no se queda en la barra y vale al recargar', () => {
  const values = new Map<string, string>();
  const storage = { getItem: (k: string) => values.get(k) ?? null, setItem: (k: string, v: string) => void values.set(k, v) };
  const replaced: string[] = [];
  const auth = takeWebToken({ hash: '#t=abc123', pathname: '/', search: '' }, storage, (url) => replaced.push(url));
  assert.equal(auth, 'abc123');
  assert.deepEqual(replaced, ['/']);
  assert.equal(takeWebToken({ hash: '', pathname: '/', search: '' }, storage, (url) => replaced.push(url)), 'abc123');
  assert.equal(replaced.length, 1);
  assert.equal(webSocketUrl({ protocol: 'http:', host: '127.0.0.1:4321' }), 'ws://127.0.0.1:4321/ws');
});

test('con un transporte fijado, invoke y listen pasan por él', async () => {
  const server = fakeServer();
  setTransport(server.transport);
  try {
    await listen('omabot:event', () => {});
    const call = invoke('list_channels');
    server.last().accept();
    server.last().reply({ id: 1, ok: [] });
    assert.deepEqual(await call, []);
  } finally {
    setTransport(null);
  }
});
