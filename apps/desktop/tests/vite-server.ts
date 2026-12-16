import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer as createViteServer, type InlineConfig, type Plugin } from 'vite';

let processCache: string | undefined;

// Varias pruebas a la vez con `node_modules/.vite` recién vaciado se quitan la carpeta unas a
// otras al renombrarla, y Vite no arranca. Cada proceso usa la suya y la borra al salir.
function ownCache() {
  if (!processCache) {
    const dir = (processCache = mkdtempSync(join(tmpdir(), 'ob-vite-')));
    process.on('exit', () => rmSync(dir, { recursive: true, force: true }));
  }
  return processCache;
}

// Vite descarta los `null` al combinar la configuración: con `watch: null` en la prueba seguía
// valiendo el `watch` de vite.config.ts. Si el arranque fallaba, nadie cerraba ese vigilante y
// Node no terminaba ni mostraba el error.
const noWatcher: Plugin = {
  name: 'omabot:test-no-watcher',
  config(config) {
    config.server = { ...config.server, watch: null };
  },
};

/** El `createServer` de Vite para pruebas: caché propia y sin vigilar ficheros. */
export function createServer(config: InlineConfig) {
  return createViteServer({
    ...config,
    cacheDir: config.cacheDir ?? ownCache(),
    plugins: [...(config.plugins ?? []), noWatcher],
  });
}
