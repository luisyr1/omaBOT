import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';
import test from 'node:test';
import { createServer } from './vite-server.ts';

const root = fileURLToPath(new URL('..', import.meta.url));

test('los estilos pedidos antes que su componente llegan compilados, también tras editarlo', async () => {
  // Dentro de la app y fuera de node_modules, que el complemento de Svelte no compila.
  const dir = await mkdtemp(join(root, '.estilos-'));
  const server = await createServer({
    root,
    configFile: join(root, 'vite.config.ts'),
    cacheDir: join(dir, 'cache'),
    logLevel: 'silent',
    // Cerrar el servidor mientras busca dependencias lo deja colgado, y aquí no hacen falta.
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
  });
  try {
    const file = join(dir, 'Muestra.svelte');
    const styles = async () =>
      (await server.environments.client.transformRequest(`${file}?svelte&type=style&lang.css`))?.code ?? '';
    await writeFile(file, '<script>let a = 1;</script>\n<p>{a}</p>\n<style>p { color: red; }</style>\n');

    const first = await styles();
    assert.match(first, /color: ?red/);
    assert.doesNotMatch(first, /<script/);

    await writeFile(file, (await readFile(file, 'utf8')).replace('red', 'blue'));
    server.environments.client.moduleGraph.invalidateAll();
    const second = await styles();
    assert.match(second, /color: ?blue/);
    assert.doesNotMatch(second, /<script/);
  } finally {
    await server.close();
    await rm(dir, { recursive: true, force: true });
  }
});
