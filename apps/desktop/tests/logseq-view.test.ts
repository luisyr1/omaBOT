import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('la bandeja ofrece elegir carpeta y no muestra mensajes de ejemplo', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { default: View } = await vite.ssrLoadModule('/src/lib/WorkInboxView.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    const html = render(View).body;
    assert.match(html, /Elegir carpeta/);
    assert.match(html, /Preparando la lectura de Logseq/);
    assert.doesNotMatch(html, /demo-[0-9]/);
  } finally {
    await vite.close();
  }
});
