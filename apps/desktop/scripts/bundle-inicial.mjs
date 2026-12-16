import { readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';

const dist = new URL('../dist/', import.meta.url);
const chunks = JSON.parse(readFileSync(new URL('.vite/manifest.json', dist), 'utf8'));
const entry = 'index.html';

function initialView(name) {
  const key = chunks[entry].dynamicImports.find((candidate) => chunks[candidate]?.name === name);
  if (!key) throw new Error(`No se encontró la vista de arranque ${name}`);
  return key;
}

function size(roots) {
  const seen = new Set();
  const files = new Set();
  function visit(key) {
    if (seen.has(key)) return;
    seen.add(key);
    const chunk = chunks[key];
    if (!chunk) throw new Error(`No se encontró ${key} en el manifiesto`);
    files.add(chunk.file);
    for (const css of chunk.css ?? []) files.add(css);
    for (const dependency of chunk.imports ?? []) visit(dependency);
  }
  for (const root of roots) visit(root);
  return [...files].reduce((total, file) => total + gzipSync(readFileSync(new URL(file, dist))).length, 0);
}

for (const [label, roots] of [
  ['Esqueleto inicial', [entry]],
  ['Esqueleto y chat principal', [entry, initialView('App')]],
  ['Esqueleto y chat rápido', [entry, initialView('QuickChat')]],
]) {
  const bytes = size(roots);
  console.log(`${label}: ${bytes} bytes gzip (JS y CSS, sin duplicados)`);
  if (bytes >= 200_000) process.exitCode = 1;
}
