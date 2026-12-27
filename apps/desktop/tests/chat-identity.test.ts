import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from './vite-server.ts';

test('la cancelación sin fragmentos descarta el texto del intento anterior', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    store.messages = {};
    store.apply({ type: 'message_delta', message_id: 'r', channel_id: 'c', bot_id: 'b',
      delta: 'texto anterior', engine: 'principal', model: 'modelo-a', attempt_id: 'a' });
    store.apply({ type: 'turn_cancelled', message_id: 'r', channel_id: 'c', bot_id: 'b',
      text: '', engine: 'respaldo' });
    const message = store.messages.c[0];
    assert.equal(message.text, '');
    assert.equal(message.engine, 'respaldo');
    assert.equal(message.model, undefined);
    assert.equal(message.streaming, false);
  } finally {
    await vite.close();
  }
});

test('un fragmento tardío no cambia texto ni identidad de la respuesta del historial', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const [{ store }, { api }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/store.svelte.ts'), vite.ssrLoadModule('/src/lib/api.ts'),
    ]);
    store.messages = {};
    store.channels = [{ id: 'c', name: 'general', created_at_ms: 1 }];
    api.channelHistory = async () => ({ messages: [{ id: 'r', channel_id: 'c',
      author: { kind: 'bot', bot_id: 'b' }, text: 'respuesta final', engine: 'respaldo',
      model: 'modelo-b', created_at_ms: 1 }] });
    api.listReactions = async () => [];
    await store.loadHistory('general');
    store.apply({ type: 'message_delta', message_id: 'r', channel_id: 'c', bot_id: 'b',
      delta: 'antiguo', engine: 'principal', model: 'modelo-a', attempt_id: 'a' });
    const message = store.messages.c[0];
    assert.equal(message.text, 'respuesta final');
    assert.equal(message.engine, 'respaldo');
    assert.equal(message.model, 'modelo-b');
    assert.equal(message.attempt_id, undefined);
  } finally {
    await vite.close();
  }
});
