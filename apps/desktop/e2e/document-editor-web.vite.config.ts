// Compila el arnés del editor de textos como la versión web (`npm run build:web` usa `--mode web`).
// La prueba tests/document-editor-web.browser.ts lo construye con `mode: 'web'` y lo sirve con
// `vite preview`; a mano:
// `npm exec --offline -- vite build --mode web --config e2e/document-editor-web.vite.config.ts`.
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig, searchForWorkspaceRoot } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const desktop = resolve(fileURLToPath(new URL('..', import.meta.url)));

export default defineConfig({
  root: desktop,
  plugins: [svelte()],
  envPrefix: ['VITE_', 'TAURI_ENV_'],
  build: {
    target: 'safari16',
    outDir: 'dist-document-editor-web',
    emptyOutDir: true,
    rollupOptions: { input: resolve(desktop, 'e2e/document-editor-web.html') },
  },
  server: { fs: { allow: [searchForWorkspaceRoot(desktop), '../../prompts'] } },
});
