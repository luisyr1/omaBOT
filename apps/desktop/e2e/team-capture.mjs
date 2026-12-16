#!/usr/bin/env node
// Capturas de Ajustes → equipo (#760) a 1280 y 480 px con datos ficticios, sin red ni cuota.
// Uso: node e2e/team-capture.mjs --output DIR [--screen bots,team] [--state solo,equipo,cargando,sin-conexion]
import { spawn } from 'node:child_process';
import { mkdtemp, mkdir, rm } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const options = new Map();
for (let index = 2; index < process.argv.length; index += 1) {
  if (process.argv[index].startsWith('--')) options.set(process.argv[index].slice(2), process.argv[++index]);
}
if (!options.get('output')) throw new Error('Indica --output con un directorio fuera de /tmp/ob.*');
const output = path.resolve(options.get('output'));
const screens = (options.get('screen') ?? 'bots,team').split(',');
const states = (options.get('state') ?? 'solo,equipo,cargando,sin-conexion').split(',');
const sizes = [[1280, 800], [480, 800]];
const chromium = process.env.CHROMIUM ?? 'chromium';

function run(command, args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: 'ignore', env });
    child.once('error', reject);
    child.once('exit', (code) => code === 0 ? resolve() : reject(new Error(`${command} terminó con ${code}`)));
  });
}

await mkdir(output, { recursive: true });
const privateRoot = await mkdtemp('/tmp/ob.');
// Solo escucha en 127.0.0.1; `fs.strict: false` permite node_modules enlazado desde otra copia (capturas «antes»).
const vite = await createServer({
  root: desktop,
  cacheDir: path.join(privateRoot, 'vite'),
  server: { host: '127.0.0.1', port: 0, strictPort: false, fs: { strict: false } }, logLevel: 'error' });
try {
  await vite.listen();
  const port = vite.httpServer.address().port;
  for (const screen of screens) {
    for (const state of states) {
      if (screen === 'team' && !['solo', 'equipo', 'sin-conexion', 'corte', 'fallo-alta', 'respuesta-perdida', 'recarga-antigua'].includes(state)) continue;
      for (const [width, height] of sizes) {
        const file = path.join(output, `${screen}-${state}-${width}.png`);
        await run(chromium, [
          '--headless=new', '--disable-gpu', '--hide-scrollbars', `--user-data-dir=${path.join(privateRoot, 'p')}`,
          `--window-size=${width},${height}`, '--virtual-time-budget=4000', '--run-all-compositor-stages-before-draw',
          `--screenshot=${file}`, `http://127.0.0.1:${port}/e2e/team-gallery.html?screen=${screen}&state=${state}`,
        ], { ...process.env, TMPDIR: privateRoot });
        console.log(`${screen} · ${state} · ${width}: ${file}`);
      }
    }
  }
} finally {
  await vite.close();
  await rm(privateRoot, { recursive: true, force: true });
}
