import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from './vite-server.ts';

test('el chat reúne las decisiones de su bot y no las de otros', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    store.bots = [{ id: 'principal', is_front: true }, { id: 'worker', channel_id: 'direct' }];
    store.channels = [{ id: 'general', name: 'general', members: ['principal', 'worker'] }];
    store.current = 'general';
    store.questions = [{ id: 'q', bot_id: 'worker', channel_id: 'direct', question: '¿Seguimos?',
      state: 'pending', urgency: 'normal', created_at_ms: 1 }];
    assert.deepEqual(store.channelQuestions.map((q: { id: string }) => q.id), []);
    store.channels = [...store.channels, { id: 'direct', name: 'direct', bot_id: 'worker' }];
    store.questions = [...store.questions, { ...store.questions[0], id: 'interna', audience: 'coordinator' }];
    store.current = 'direct';
    assert.deepEqual(store.channelQuestions.map((q: { id: string }) => q.id), ['q']);
    store.attention = [
      { key: 'question:q', kind: 'question', bot_id: 'worker', channel_id: 'direct', ref_id: 'q' },
      { key: 'pr:1', kind: 'pr_ready', bot_id: 'worker', channel_id: 'direct', task_id: 't', head_sha: 'a'.repeat(40) },
      { key: 'pr:short', kind: 'pr_ready', bot_id: 'worker', channel_id: 'direct', task_id: 't', head_sha: 'abc' },
      { key: 'proposal:1', kind: 'proposal', bot_id: 'worker', ref_id: 'proposal' },
      { key: 'suggestion:1', kind: 'suggestion', bot_id: 'worker', channel_id: 'direct', ref_id: 'suggestion' },
      { key: 'other', kind: 'proposal', bot_id: 'other', channel_id: 'direct' },
      { key: 'draft:1', kind: 'draft', bot_id: 'worker', channel_id: 'direct', ref_id: 'd' },
      { key: 'info', kind: 'bot_error', bot_id: 'worker', channel_id: 'direct' },
    ];
    assert.deepEqual(store.channelDecisions.map((item: { key: string }) => item.key), ['pr:1', 'proposal:1', 'suggestion:1']);
    store.answeredKeys = ['proposal:1'];
    assert.deepEqual(store.channelDecisions.map((item: { key: string }) => item.key), ['pr:1', 'suggestion:1']);
    store.attention = [...store.attention, { key: 'proposal:2', kind: 'proposal', bot_id: 'principal', ref_id: 'p2' }];
    store.current = 'general';
    assert.deepEqual(store.channelDecisions.map((item: { key: string }) => item.key), ['proposal:2']);
    // Si el principal no participa en #general, allí no se enseñan sus decisiones.
    store.channels = store.channels.map((ch: { id: string }) => ch.id === 'general' ? { ...ch, members: ['worker'] } : ch);
    assert.deepEqual(store.channelDecisions, []);
  } finally {
    await vite.close();
  }
});
