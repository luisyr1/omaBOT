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
    rollupOptions: { input: resolve(desktop, 'e2e/first-hour-gallery.html') },
  },
  server: { fs: { allow: [searchForWorkspaceRoot(desktop), '../../prompts'] } },
});
