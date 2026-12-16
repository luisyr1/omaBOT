import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

test('el fallo del catálogo no expone detalles al salir de la guía sin reintentar', async (t) => {
  if (spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    return t.skip('Chromium no está instalado');
  }
  const dir = await mkdtemp(join(tmpdir(), 'ob-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const input = 'e2e/onboarding-notice.html';
  const outDir = join(dir, 'dist');
  await build({ base: './', logLevel: 'error', build: { outDir, rollupOptions: { input } } });
  const page = pathToFileURL(join(outDir, input));
  for (const [label, screen] of [['Saltar', 'welcome-engine'], ['Abrir el chat', 'welcome-mascot']]) {
    for (const later of [false, true]) {
      await t.test(label + (later ? ' con aviso posterior' : ''), () => {
        const html = execFileSync('chromium', [
          '--headless=new', '--no-sandbox', '--disable-gpu', '--allow-file-access-from-files',
          `--user-data-dir=${join(dir, 'profile')}`, '--virtual-time-budget=3000', '--dump-dom',
          `${page}?screen=${screen}&state=una-lista${later ? '&later' : ''}`,
        ], { encoding: 'utf8', timeout: 30000, stdio: ['ignore', 'pipe', 'pipe'] });
        assert.ok(html.includes('id="msg"'), 'se abrió el chat');
        assert.ok(!html.includes('MARCADOR_FICTICIO'), 'el detalle del error llegó al chat');
        const notice = html.match(/class="notice\b[^"]*"[^>]*>([\s\S]*?)<button/)?.[1];
        assert.ok(notice?.includes(later ? 'Aviso posterior' : 'No se pudo leer el catálogo de motores.'));
      });
    }
  }
});
