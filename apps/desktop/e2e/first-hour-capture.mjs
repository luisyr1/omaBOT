#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { mkdtemp, mkdir, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const options = new Map();
for (let index = 2; index < process.argv.length; index += 1) {
  if (process.argv[index].startsWith('--')) options.set(process.argv[index].slice(2), process.argv[++index]);
}
const screenshots = path.resolve(options.get('output') ?? path.join(tmpdir(), 'omabot-first-hour-captures'));
const chromium = process.env.CHROMIUM ?? 'chromium';
const port = 1421;
const serverUrl = `http://127.0.0.1:${port}/e2e/first-hour-gallery.html`;
const screens = (options.get('screen') ?? 'welcome-engine,welcome-key,welcome-mascot').split(',');
const states = (options.get('state') ?? 'nada-instalado,falta-sesion,una-lista,varias-listas').split(',');
const sizes = [[1280, 800], [480, 800]];
const screenLabels = {
  'welcome-engine': 'paso-1-elige-ia',
  'welcome-key': 'paso-2-prepara-acceso',
  'welcome-mascot': 'paso-3-prepara-coordi',
};

function run(command, args, options = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: 'inherit', ...options });
    child.once('error', reject);
    child.once('exit', (code, signal) => code === 0 ? resolve() : reject(new Error(`${command} terminó con ${code ?? signal ?? 'señal desconocida'}`)));
  });
}

async function waitForServer(child) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`Vite terminó con ${child.exitCode}`);
    try {
      const response = await fetch(serverUrl);
      if (response.ok) return;
    } catch { /* Vite todavía está arrancando. */ }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error('Vite no respondió en 30 segundos');
}

async function findGalleryHtml(directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const fullPath = path.join(directory, entry.name);
    if (entry.isFile() && entry.name.endsWith('.html')) return fullPath;
    if (entry.isDirectory()) {
      const nested = await findGalleryHtml(fullPath);
      if (nested) return nested;
    }
  }
  return undefined;
}

await mkdir(screenshots, { recursive: true });
const privateRoot = await mkdtemp('/tmp/ob.');
const profileRoot = path.join(privateRoot, 'p');
const buildRoot = path.join(privateRoot, 'b');
let vite;
let pageUrl;

try {
  const relativeOutput = path.relative(privateRoot, screenshots);
  if (relativeOutput === '' || (!relativeOutput.startsWith(`..${path.sep}`) && relativeOutput !== '..' && !path.isAbsolute(relativeOutput))) {
    throw new Error('El directorio de capturas debe quedar fuera del directorio temporal privado');
  }
  await mkdir(profileRoot);
  vite = spawn('npm', ['run', 'dev', '--', '--host', '127.0.0.1', '--port', String(port), '--strictPort'], {
    cwd: desktop,
    env: { ...process.env, OMABOT_VITE_PORT: String(port) },
    stdio: 'inherit',
  });
  try {
    await waitForServer(vite);
    pageUrl = serverUrl;
  } catch (error) {
    if (!String(error).includes('EPERM') && !String(error).includes('terminó con')) throw error;
    vite.kill('SIGTERM');
    console.log('El entorno no permite abrir localhost; se usará la galería estática temporal.');
    await run(process.execPath, [
      path.join(desktop, 'node_modules/vite/bin/vite.js'), 'build',
      '--config', path.join(desktop, 'e2e/first-hour-gallery.vite.config.ts'),
      '--base=./', '--outDir', buildRoot,
    ], { cwd: desktop });
    const galleryHtml = await findGalleryHtml(buildRoot);
    if (!galleryHtml) throw new Error('Vite no generó el HTML temporal de la galería');
    pageUrl = pathToFileURL(galleryHtml).href;
  }

  for (const screen of screens) {
    for (const state of states) {
      for (const [width, height] of sizes) {
        const label = screenLabels[screen] ?? screen;
        const output = path.join(screenshots, `${label}-${state}-${width}x${height}.png`);
        const url = `${pageUrl}?screen=${screen}&state=${state}`;
        await run(chromium, [
          '--headless=new', '--disable-gpu', '--hide-scrollbars',
          `--user-data-dir=${profileRoot}`, `--window-size=${width},${height}`,
          '--virtual-time-budget=1600', '--run-all-compositor-stages-before-draw',
          `--screenshot=${output}`, url,
        ], { env: { ...process.env, TMPDIR: privateRoot } });
        console.log(`${label} · ${state} · ${width}×${height}: ${output}`);
      }
    }
  }
} finally {
  vite?.kill('SIGTERM');
  await rm(privateRoot, { recursive: true, force: true });
}
