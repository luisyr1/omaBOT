// Desde apps/desktop: node --test tests/library-selection.browser.ts
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { build } from 'vite';

test('Biblioteca con el puente simulado', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'library-selection-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const result = await build({
    logLevel: 'error',
    build: {
      write: false, manifest: false,
      lib: { entry: 'e2e/library-selection.ts', name: 'libraryTest', formats: ['iife'] },
    },
  });
  const bundle = Array.isArray(result) ? result[0] : result;
  if (!('output' in bundle)) throw new Error('Falta la compilación de la biblioteca');
  const { output } = bundle;
  for (const asset of output) {
    await writeFile(join(dir, asset.fileName), asset.type === 'chunk' ? asset.code : asset.source);
  }
  const page = `<!doctype html><meta charset="utf-8">
    <link rel="stylesheet" href="${output.find(a => a.fileName.endsWith('.css'))!.fileName}">
    <body><main></main>
    <script src="${output[0].fileName}"></script>
    <script>
      const report = text => parent.document.querySelector('output').textContent = innerWidth + ' ' + text;
      libraryTest.checkSelection(document.querySelector('main')).then(() => report('OK'), report);
    </script>`;
  for (const width of [480, 1280]) {
    await t.test(`descarta la vista previa tardía a ${width} px`, async t => {
      // Chromium impone un mínimo de 500 px a la ventana, pero respeta el ancho del marco.
      const html = join(dir, `index-${width}.html`);
      await writeFile(html, `<!doctype html><meta charset="utf-8"><output></output>
        <iframe width="${width}" height="800" srcdoc="${page.replaceAll('"', '&quot;')}"></iframe>`);
      try {
        const { stdout } = await promisify(execFile)('chromium', [
          '--headless', '--disable-dev-shm-usage', '--disable-background-networking',
          `--user-data-dir=${join(dir, 'profile')}`,
          '--dump-dom', pathToFileURL(html).href,
        ], { timeout: 20000 });
        assert.equal(stdout.match(/<output>(.*?)<\/output>/s)?.[1], `${width} OK`);
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') return t.skip('Falta Chromium');
        if (String(error).includes('setsockopt: Operation not permitted')) {
          return t.skip('El entorno bloquea el arranque de Chromium');
        }
        throw error;
      }
    });
  }
});
