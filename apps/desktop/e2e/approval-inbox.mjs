import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, extname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';

const desktop = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const fixture = resolve(desktop, 'e2e/approval-inbox.html');
const WEBDRIVER_TIMEOUT_MS = 10_000;
const PROCESS_CLOSE_TIMEOUT_MS = 3_000;
// Da margen frente a la petición en curso, DELETE y cierre del servidor.
const ANCHOR_HOLD_SECONDS = 60;

function delay(ms) {
  return new Promise((resolveDelay) => setTimeout(resolveDelay, ms));
}

async function withTimeout(promise, ms, description) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`${description} superó ${ms} ms`)), ms);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

async function closeServer(server, description) {
  if (!server?.listening) return;
  const closed = new Promise((resolveClose) => server.once('close', resolveClose));
  server.close();
  await withTimeout(closed, PROCESS_CLOSE_TIMEOUT_MS, description);
}

async function unusedPort() {
  const server = createServer();
  try {
    await withTimeout(new Promise((resolveListen, reject) => {
      server.once('error', reject);
      server.listen(0, '127.0.0.1', resolveListen);
    }), WEBDRIVER_TIMEOUT_MS, 'Abrir puerto temporal');
    return server.address().port;
  } finally {
    await closeServer(server, 'Cerrar puerto temporal');
  }
}

function createStaticServer(output) {
  const mime = new Map([
    ['.html', 'text/html; charset=utf-8'],
    ['.js', 'text/javascript; charset=utf-8'],
    ['.css', 'text/css; charset=utf-8'],
    ['.svg', 'image/svg+xml'],
  ]);
  return createServer((request, response) => {
    try {
      const path = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname);
      let file = resolve(output, `.${path}`);
      if (!file.startsWith(`${output}/`) && file !== output) {
        response.writeHead(403).end();
        return;
      }
      if (statSync(file).isDirectory()) file = join(file, 'index.html');
      response.writeHead(200, { 'content-type': mime.get(extname(file)) ?? 'application/octet-stream' });
      response.end(readFileSync(file));
    } catch {
      response.writeHead(404).end();
    }
  });
}

async function startStaticServer(server) {
  await withTimeout(new Promise((resolveListen, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolveListen);
  }), WEBDRIVER_TIMEOUT_MS, 'Abrir servidor temporal');
  return `http://127.0.0.1:${server.address().port}/e2e/approval-inbox.html`;
}

async function webdriver(port, method, path, body) {
  const response = await fetch(`http://127.0.0.1:${port}${path}`, {
    method,
    headers: body === undefined ? undefined : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(WEBDRIVER_TIMEOUT_MS),
  });
  const payload = await withTimeout(
    response.json(),
    WEBDRIVER_TIMEOUT_MS,
    `Leer respuesta WebDriver ${method} ${path}`,
  );
  if (!response.ok || payload.value?.error) {
    throw new Error(`WebDriver ${method} ${path}: ${JSON.stringify(payload.value ?? payload)}`);
  }
  return payload.value ?? payload;
}

export function spawnTracked(command, args, options) {
  let child;
  try {
    child = spawn(command, args, options);
  } catch (error) {
    throw new Error(`No se pudo iniciar ${command}: ${error.message}`, { cause: error });
  }
  let spawnError;
  child.once('error', (error) => { spawnError = error; });
  const closed = new Promise((resolveClose) => {
    child.once('close', (code, signal) => resolveClose({ code, signal }));
  });
  return {
    child,
    closed,
    get error() { return spawnError; },
  };
}

export function startAnchoredDriver(command, args, options) {
  const script = '"$@" & driver=$!; wait "$driver"; status=$?; printf "\\n__OMABOT_WEBDRIVER_EXIT__=%s\\n" "$status"; sleep "${OMABOT_ANCHOR_HOLD:-10}"; exit "$status"';
  return spawnTracked('sh', ['-c', script, 'omabot-webdriver-anchor', command, ...args], {
    cwd: options.cwd,
    env: { ...options.env, OMABOT_ANCHOR_HOLD: String(ANCHOR_HOLD_SECONDS) },
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

async function waitForDriver(attempt, port, output) {
  const deadline = Date.now() + 30_000;
  let lastError;
  while (Date.now() < deadline) {
    if (attempt.error) {
      throw new Error(`No se pudo iniciar WebKitWebDriver: ${attempt.error.message}`, { cause: attempt.error });
    }
    if (attempt.child.exitCode !== null) {
      throw new Error(`WebKitWebDriver terminó al arrancar (código ${attempt.child.exitCode}): ${output()}`);
    }
    if (output().includes('__OMABOT_WEBDRIVER_EXIT__=')) {
      throw new Error(`WebKitWebDriver terminó al arrancar: ${output()}`);
    }
    try {
      const status = await webdriver(port, 'GET', '/status');
      if (status.ready) return;
    } catch (error) {
      lastError = error;
    }
    await delay(100);
  }
  throw new Error(`WebKitWebDriver no estuvo listo: ${lastError ?? output()}`);
}

export async function stopChild(attempt) {
  if (!attempt) return;
  const pid = attempt?.child?.pid;
  const errors = [];
  if (!Number.isSafeInteger(pid) || pid <= 0) {
    errors.push('No se pudo acreditar el proceso ancla de WebKit');
  } else if (attempt.child.exitCode === null && attempt.child.signalCode === null) {
    try {
      process.kill(-pid, 'SIGKILL');
    } catch (error) {
      if (error.code !== 'ESRCH') errors.push(`No se pudo cerrar el grupo de WebKit: ${error.message}`);
    }
  } else {
    errors.push('El proceso ancla de WebKit ya había terminado; no se señalizó su grupo');
  }
  if (attempt?.closed) {
    await withTimeout(attempt.closed, PROCESS_CLOSE_TIMEOUT_MS, 'Cerrar WebKitWebDriver');
  }
  if (errors.length) throw new Error(errors.join('; '));
}

async function attemptCleanup(errors, description, action) {
  try {
    await action();
  } catch (error) {
    errors.push(`${description}: ${error}`);
  }
}

export async function cleanupRun({ tempDir, port, session, server, attempt }) {
  const errors = [];
  try {
    if (session && port !== undefined) {
      await attemptCleanup(errors, 'Eliminar sesión WebDriver', () => webdriver(port, 'DELETE', session));
    }
    if (server) {
      await attemptCleanup(errors, 'Cerrar servidor temporal', async () => {
        server.closeAllConnections();
        await closeServer(server, 'Cerrar servidor temporal');
      });
    }
    await attemptCleanup(errors, 'Cerrar WebKitWebDriver y su grupo', () => stopChild(attempt));
  } finally {
    if (tempDir) {
      try {
        rmSync(tempDir, { recursive: true, force: true });
      } catch (error) {
        errors.push(`Borrar datos temporales: ${error}`);
      }
    }
  }
  return errors;
}

async function runE2E() {
  let tempDir;
  let port;
  let session;
  let staticServer;
  let driverAttempt;
  let driverOutput = '';
  let runError;

  try {
    tempDir = mkdtempSync(join(tmpdir(), 'omabot-e2e-aprobaciones-'));
    const output = join(tempDir, 'dist');
    const profile = join(tempDir, 'perfil');
    const runtime = join(tempDir, 'runtime');
    for (const path of [output, profile, runtime, join(tempDir, 'cache'), join(tempDir, 'data'), join(tempDir, 'config')]) {
      mkdirSync(path, { recursive: true, mode: 0o700 });
    }

    const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('OMABOT_')));
    Object.assign(env, {
      HOME: profile,
      XDG_CONFIG_HOME: join(tempDir, 'config'),
      XDG_CACHE_HOME: join(tempDir, 'cache'),
      XDG_DATA_HOME: join(tempDir, 'data'),
      XDG_RUNTIME_DIR: runtime,
      TMPDIR: tempDir,
    });

    await build({
      configFile: resolve(desktop, 'vite.config.ts'),
      root: desktop,
      base: '/',
      build: { outDir: output, emptyOutDir: true, manifest: false, rollupOptions: { input: fixture } },
    });
    staticServer = createStaticServer(output);
    const page = await startStaticServer(staticServer);
    port = await unusedPort();
    driverAttempt = startAnchoredDriver('WebKitWebDriver', [`--port=${port}`], {
      cwd: desktop,
      env,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    driverAttempt.child.stdout.setEncoding('utf8').on('data', (chunk) => { driverOutput += chunk; });
    driverAttempt.child.stderr.setEncoding('utf8').on('data', (chunk) => { driverOutput += chunk; });
    await waitForDriver(driverAttempt, port, () => driverOutput);
    const created = await webdriver(port, 'POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'MiniBrowser' } },
    });
    session = `/session/${created.sessionId}`;
    await webdriver(port, 'POST', `${session}/url`, { url: page });

    let result;
    const deadline = Date.now() + 30_000;
    while (Date.now() < deadline) {
      result = await webdriver(port, 'POST', `${session}/execute/sync`, {
        script: 'return document.querySelector("#approval-test-result")?.textContent ?? "";',
        args: [],
      });
      if (result && result !== 'RUNNING') break;
      await delay(100);
    }
    assert.ok(result && result !== 'RUNNING', 'La prueba de InboxView no terminó.');
    const report = JSON.parse(result);
    assert.equal(report.pass, true, JSON.stringify(report));
    console.log('Pruebas WebKit de InboxView y de recuperación del guardado de clave en verde.');
  } catch (error) {
    runError = error;
  }

  let cleanupErrors = [];
  try {
    cleanupErrors = await cleanupRun({ tempDir, port, session, server: staticServer, attempt: driverAttempt });
  } catch (error) {
    cleanupErrors.push(`Completar limpieza: ${error}`);
  }
  if (runError) {
    if (cleanupErrors.length) console.error(`Fallos adicionales de limpieza: ${cleanupErrors.join('; ')}`);
    throw runError;
  }
  if (cleanupErrors.length) throw new Error(cleanupErrors.join('; '));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runE2E().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
