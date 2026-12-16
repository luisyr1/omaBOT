// Desde apps/desktop: node --test tests/complement-finder.browser.ts
// Con COMPLEMENT_SHOTS=<carpeta>, guarda además una captura por ancho.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

test('Buscador de complementos en Ajustes, sin daemon', async t => {
  const bundle = await build({
    logLevel: 'error',
    build: {
      write: false, target: 'esnext',
      lib: { entry: 'e2e/complement-finder.ts', name: 'Finder', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const { output } = (Array.isArray(bundle) ? bundle[0] : bundle) as Extract<typeof bundle, { output: unknown }>;
  const css = output.find(item => item.fileName.endsWith('.css'));
  const script = output.find(item => item.type === 'chunk');
  assert.ok(css?.type === 'asset' && script?.type === 'chunk');
  const dir = await mkdtemp(join(tmpdir(), 'comp-'));
  t.after(() => rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }));
  await writeFile(join(dir, 'finder.js'), script.code);
  const frame = `<!doctype html><html lang="es"><meta charset="utf-8"><title>Ajustes</title>
    <style>${css.source} html, body { height: auto; overflow: auto; } body { display: block; }</style>
    <body><main></main><script src="finder.js"></script><script>
      Finder.checkFinder(document.querySelector('main')).then(
        () => parent.document.title = 'ok ' + innerWidth, error => parent.document.title = String(error));
    </script>`;
  for (const width of [360, 1280]) {
    await t.test(`${width} px`, async t => {
      // El marco mantiene el ancho exacto aunque Chromium amplíe la ventana mínima.
      const page = join(dir, `index-${width}.html`);
      await writeFile(page, `<!doctype html><meta charset="utf-8"><body style="margin:0">
        <iframe width="${width}" height="1900" style="border:0" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
      const chromium = (...mode: string[]) => spawnSync('chromium', [
        '--headless', '--no-sandbox', '--disable-background-networking', '--disable-dev-shm-usage',
        '--virtual-time-budget=8000', `--user-data-dir=${dir}/profile`, ...mode, pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 30000 });
      const run = chromium('--dump-dom');
      if ((run.error as NodeJS.ErrnoException | undefined)?.code === 'ENOENT'
        || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stdout.match(/<title>(.*?)<\/title>/s)?.[1], `ok ${width}`);
      const shots = process.env.COMPLEMENT_SHOTS;
      if (shots) {
        const shot = chromium(`--window-size=${Math.max(width, 500)},1900`, `--screenshot=${join(shots, `complementos-${width}.png`)}`);
        assert.equal(shot.status, 0, shot.stderr);
      }
    });
  }
});
