import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';
import type { Brief } from '../src/lib/types.ts';

const emptySection = { total: 0 };

function brief(approvals?: Brief['content']['approvals_yesterday']): Brief {
  return {
    day: '2026-12-10',
    bot_id: 'bot-ficticio',
    channel_id: 'canal-ficticio',
    message_id: 'mensaje-ficticio',
    since_ms: 1_797_000_000_000,
    created_at_ms: 1_797_000_000_000,
    updated_at_ms: 1_797_000_000_000,
    content: {
      needs_you: emptySection,
      ready_prs: emptySection,
      done: emptySection,
      failed: emptySection,
      in_progress: emptySection,
      routine_runs: {},
      routine_trouble: emptySection,
      suggestions: emptySection,
      usage_waits: emptySection,
      ...(approvals ? { approvals_yesterday: approvals } : {}),
    },
  };
}

test('BriefCard oculta permisos automáticos cero y explica en lenguaje sencillo los positivos', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const { default: Card } = await vite.ssrLoadModule('/src/lib/BriefCard.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const html = (data: Brief) => render(Card, { props: { brief: data } }).body;

    const singular = html(brief({
      rules: 4, judge: 0, reads: 1, commands: 1, edits: 1, other: 1,
    }));
    assert.match(singular, /Ayer, el equipo permitió automáticamente 4 acciones\./);
    assert.doesNotMatch(singular, /por regla|por juez|Por tipo:/);

    const plural = html(brief({
      rules: 0, judge: 8, reads: 2, commands: 2, edits: 2, other: 2,
    }));
    assert.match(plural, /Ayer, el equipo permitió automáticamente 8 acciones\./);

    const old = html(brief({ rules: 3, judge: 2, reads: 0, commands: 0, edits: 0, other: 0 }));
    assert.match(old, /Ayer, el equipo permitió automáticamente 5 acciones\./);

    const zero = html(brief({ rules: 0, judge: 0, reads: 0, commands: 0, edits: 0, other: 0 }));
    assert.match(zero, /Todo tranquilo: nada te espera y no ha pasado nada desde el parte anterior\./);
    assert.doesNotMatch(zero, /permitió automáticamente|permisos automáticos/i);

    const previousDaemon = html(brief({ rules: 3, judge: 2 }));
    assert.match(previousDaemon, /Ayer, el equipo permitió automáticamente 5 acciones\./);
  } finally {
    await vite.close();
  }
});
