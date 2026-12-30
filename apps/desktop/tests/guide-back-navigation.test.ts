import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';
import { chromiumFailure, chromiumTitle, chromiumUnavailable } from './chromium-process.ts';

test('Atrás conserva el paso visible, el foco y Coordi al reabrir la guía', async t => {
  const bundle = await build({
    logLevel: 'error',
    build: {
      write: false, target: 'esnext',
      lib: { entry: 'e2e/guide-back-navigation.ts', name: 'Guide', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const css = output.find(item => item.fileName.endsWith('.css'))!.source;
  const dir = await mkdtemp(join(tmpdir(), 'guia-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, 'guide.js'), output.find(item => item.type === 'chunk')!.code);
  const frame = `<!doctype html><style>${css} body { display: grid; grid-template-rows: minmax(0, 1fr); }</style>
    <body><script src="guide.js"></script><script>
      (async () => {
        const errors = [];
        for (const route of ['equipo', 'directa', 'forja', 'opcional', 'bienvenida']) {
          const variants = ['directa', 'forja', 'opcional'].includes(route) ? [undefined, 'onboarding', 'chat'] : [undefined];
          for (const reopen of variants) {
            try { await Guide.checkNavigation(route, reopen); }
            catch (error) { errors.push(route + (reopen ? ' al reabrir en ' + reopen + ' ' : ' ') + error); }
          }
        }
        parent.document.title = errors.join(' / ') || 'ok ' + innerWidth;
      })();
    </script>`;
  for (const width of [480, 1280]) {
    await t.test(`${width} px`, async t => {
      // El marco mantiene el ancho exacto aunque Chromium amplíe la ventana mínima.
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><meta charset="utf-8">
        <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
      const run = spawnSync('chromium', [
        '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
        '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 30000 });
      if (chromiumUnavailable(run)) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      const title = chromiumTitle(run.stdout);
      assert.equal(run.status, 0, chromiumFailure(run));
      assert.equal(title, 'ok ' + width);
    });
  }
});
