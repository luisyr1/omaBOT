import { lstatSync } from 'node:fs';
import path from 'node:path';
import { defineConfig, searchForWorkspaceRoot, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// Tauri espera un puerto fijo en desarrollo (ver src-tauri/tauri.conf.json → devUrl).
const port = Number(process.env.OMABOT_VITE_PORT ?? 1420);

// Los estilos de un componente salen de compilarlo. Si la ventana los pide antes (WebKit adelanta
// los de la carga anterior), Vite servía el fichero .svelte entero como si fuera CSS y lo guardaba:
// la app se quedaba sin estilos hasta reiniciar Vite. Aquí se compila antes el componente.
function componentBeforeStyles(): Plugin {
  return {
    name: 'omabot:component-before-styles',
    apply: 'serve',
    enforce: 'pre',
    async load(id) {
      const [file, query] = id.split('?', 2);
      if (!file.endsWith('.svelte') || !new URLSearchParams(query).has('svelte')) return;
      if (this.environment.mode === 'dev') await this.environment.transformRequest(file);
    },
  };
}

// Vite vacía la carpeta de salida antes de escribir. Si es un enlace, borraría lo que hay al otro lado.
function realOutDir(): Plugin {
  return {
    name: 'omabot:real-out-dir',
    apply: 'build',
    configResolved(config) {
      const out = path.resolve(config.root, config.build.outDir);
      const stat = lstatSync(out, { throwIfNoEntry: false });
      if (stat && !stat.isDirectory()) {
        throw new Error(`${out} no es una carpeta normal. Quítalo y repite la compilación; no se ha borrado nada.`);
      }
    },
  };
}

export default defineConfig({
  plugins: [componentBeforeStyles(), realOutDir(), svelte()],
  clearScreen: false,
  server: {
    port,
    strictPort: true,
    host: '127.0.0.1',
    // Sin caché en la ventana: al reiniciar, WebKit vuelve a pedir por adelantado los estilos de
    // la carga anterior, antes de que Svelte compile su componente, y la app sale sin estilos.
    headers: { 'Cache-Control': 'no-store' },
    // Los cambios de Rust los vigila `tauri dev`, no Vite.
    // Espera a que cada fichero esté escrito del todo: si git lo reescribe al integrar cambios,
    // leerlo a medias dejaba un componente vacío y la ventana en negro.
    watch: {
      ignored: ['**/src-tauri/**'],
      awaitWriteFinish: { stabilityThreshold: 200, pollInterval: 50 },
    },
    // Las plantillas importan los prompts de la raíz del repo (`prompts/`, ver templates.ts).
    fs: { allow: [searchForWorkspaceRoot(process.cwd()), '../../prompts'] },
  },
  envPrefix: ['VITE_', 'TAURI_ENV_'],
  build: {
    manifest: true,
    target: 'safari16',
    minify: !process.env.TAURI_ENV_DEBUG ? 'esbuild' : false,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
  },
});
