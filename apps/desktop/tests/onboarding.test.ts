import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { asksForKey, canSelectEngine, coordinatorEngine, engineLoginCommand, engineRecheckSummary, engineSetupHint, focusAfterKeySave, guideEngine, guideProgress, keyringSaveError, onboardingBot, onboardingEngines, refreshKeepingFocus, resumeGuideAt, resumeOnboardingBot, saveGuideEngine, saveGuideProgress } from '../src/lib/onboarding.ts';
import { engineOption } from '../src/lib/status.ts';
import type { Bot, EngineEntry, Status } from '../src/lib/types.ts';

test('el proveedor ausente ofrece una orden por sistema y una salida sin órdenes', () => {
  const help = keyringSaveError('no_provider');
  assert.deepEqual(help.split('\n').filter(line => line.includes('sudo')), [
    'Omarchy (Arch) → sudo pacman -S gnome-keyring seahorse',
    'Fedora con DNF → sudo dnf install gnome-keyring seahorse',
    'Ubuntu → sudo apt install gnome-keyring seahorse',
  ]);
  assert.match(help, /Silverblue, consulta la guía de tu edición/);
  assert.match(help, /consulta la guía de tu sistema/);
  assert.match(help, /cierra la sesión gráfica/);
});

test('el bloqueo y la espera agotada permiten reintentar sin reinstalar', () => {
  const locked = keyringSaveError('locked');
  const timeout = keyringSaveError('timeout');
  assert.match(locked, /clave nueva.*predeterminada/);
  assert.match(timeout, /diálogo pendiente/);
  for (const help of [locked, timeout]) {
    assert.match(help, /gestor del llavero.*Vuelve a intentarlo/);
    assert.doesNotMatch(help, /sudo|pacman|dnf|apt install/);
  }
});

const bot = { id: 'coordi', name: 'Coordi', engine: 'default', is_front: true, mascot_seed: 7,
  created_at_ms: 0, capabilities: ['coordination'] } satisfies Bot;
const status = { onboarding_bot_id: bot.id } as Status;
const engine = { id: 'fake', display_name: 'Motor de pruebas', kind: 'cli', available: true,
  status: { state: 'ready' }, models: [], needs_api_key: false, has_api_key: false } satisfies EngineEntry;

test('la sesión personal permite elegir la CLI sin presentarla como lista para el bot', () => {
  const personal = { ...engine, id: 'codex', display_name: 'Codex', personal_session_only: true };
  assert.deepEqual(onboardingEngines([personal]), [personal]);
  assert.equal(canSelectEngine(personal), true);
  assert.equal(engineOption({ ...personal, status: { state: 'unchecked' } }), 'Codex · sin probar');
  assert.equal(engineOption(personal), 'Codex · con sesión personal');
  assert.equal(engineOption({ ...personal, status: { state: 'needs_login' } }), 'Codex · sin sesión personal');
});

test('solo ofrece guía para el Coordi que el daemon marcó al sembrar', () => {
  assert.equal(onboardingBot(status, [bot]), bot);
  assert.equal(onboardingBot(undefined, [bot]), undefined);
  assert.equal(onboardingBot(status, [{ ...bot, engine: 'fake' }]), undefined);
  assert.equal(onboardingBot(status, [bot, { ...bot, id: 'otro' }]), undefined);
});

test('el motor falso no pide clave y reutiliza la configuración de Coordi', () => {
  assert.deepEqual(onboardingEngines([engine], 'fake'), [engine]);
  assert.deepEqual(onboardingEngines([engine], 'codex'), []);
  assert.equal(asksForKey(engine), false);
  assert.deepEqual(coordinatorEngine(bot, engine.id).capabilities, ['coordination']);
  assert.equal(coordinatorEngine(bot, engine.id).keep_mascot, true);
  const mascot = { kind: 'estrella', material: 'trazo', color: '#7aa2f7' };
  assert.deepEqual(coordinatorEngine(bot, engine.id, mascot).mascot, mascot);
  assert.equal(coordinatorEngine(bot, engine.id, mascot).keep_mascot, false);
});

test('el catálogo conserva motores no listos y solo deja elegir los que pueden arrancar', () => {
  const missing = { ...engine, id: 'codex', display_name: 'Codex', status: { state: 'not_installed' as const },
    install: { action: 'install' as const, method: 'npm' as const, command: 'npm install -g codex' } };
  const login = { ...engine, id: 'claude', display_name: 'Claude Code', status: { state: 'needs_login' as const } };
  const provider: EngineEntry = { ...engine, id: 'openai', kind: 'api', status: { state: 'needs_api_key' },
    available: false, needs_api_key: true, default_base_url: 'https://ejemplo.test/v1' };
  assert.deepEqual(onboardingEngines([missing, login, provider]), [missing, login, provider]);
  assert.equal(canSelectEngine(missing), false);
  assert.equal(canSelectEngine(login), false);
  assert.equal(canSelectEngine(provider), true);
  assert.match(engineSetupHint(missing), /copia este comando/);
  assert.match(engineSetupHint({ ...missing, install: undefined }), /Consulta cómo instalarlo con su proveedor/);
  assert.equal(engineSetupHint({ ...missing, install: undefined, next_step: 'Instala antes curl.' }), 'Instala antes curl.');
  assert.match(engineSetupHint(login), /Inicia sesión/);
  assert.match(engineSetupHint({ ...engine, id: 'codex' }), /no puede confirmar si has iniciado sesión/);
  assert.equal(canSelectEngine({ ...engine, kind: 'api', status: { state: 'broken', detail: 'error' } }), false);
});

test('la guía prioriza los motores utilizables o con un paso pendiente y no duplica Codex', () => {
  const missing: EngineEntry = { ...engine, id: 'grok', status: { state: 'not_installed' } };
  const codex: EngineEntry = { ...engine, id: 'codex' };
  const app = { ...codex, id: 'codex-app' };
  const claude: EngineEntry = { ...engine, id: 'claude', status: { state: 'needs_login' } };
  assert.deepEqual(onboardingEngines([missing, app, claude, codex]), [codex, claude, missing]);
  assert.ok(onboardingEngines([codex, app], 'codex-app').includes(app));
  assert.match(engineSetupHint(engine), /No es una IA real/);
});

test('la nueva comprobación cuenta qué cambió y ofrece la orden para iniciar sesión', () => {
  const missing: EngineEntry = { ...engine, id: 'claude', display_name: 'Claude Code', status: { state: 'not_installed' } };
  const login: EngineEntry = { ...missing, status: { state: 'needs_login' } };
  const ready: EngineEntry = { ...login, status: { state: 'ready' } };
  assert.equal(engineLoginCommand(missing), undefined);
  assert.equal(engineLoginCommand(login), 'claude auth login');
  assert.equal(engineLoginCommand({ ...login, id: 'codex' }), 'codex login');
  assert.equal(engineLoginCommand({ ...ready, id: 'grok' }), 'grok login');
  assert.equal(engineLoginCommand({ ...ready, id: 'hermes' }), 'hermes setup');
  assert.equal(engineRecheckSummary([missing], [login]), 'Claude Code está instalado y falta iniciar sesión.');
  assert.equal(engineRecheckSummary([login], [ready]), 'Claude Code ya se puede elegir.');
  assert.equal(engineRecheckSummary([login], [ready], true), 'Claude Code ya se puede elegir.');
  assert.equal(engineRecheckSummary([ready], [ready], true), '');
  assert.match(engineRecheckSummary([ready], [ready]), /No ha cambiado/);
});

test('la recarga al recuperar el foco respeta el Tab hecho durante una respuesta diferida', async () => {
  // Página ficticia: dos controles de la guía y el foco que la persona mueve con Tab.
  const primero = { name: 'primero', isConnected: true };
  const segundo = { name: 'segundo', isConnected: true };
  let active: { name: string; isConnected: boolean } | null = primero;
  let lastFocused = primero;
  let recovered = 0;
  const view = {
    settle: async () => {},
    active: () => active,
    lastFocused: () => lastFocused,
    recover: () => { recovered += 1; },
  };
  let respond!: (catalog: string) => void;
  const pending = refreshKeepingFocus(() => new Promise<string>((resolve) => { respond = resolve; }), view);
  // Tab mientras el catálogo sigue sin responder.
  active = segundo;
  lastFocused = segundo;
  respond('catálogo nuevo');
  assert.equal(await pending, 'catálogo nuevo');
  assert.equal(active, segundo, 'el foco sigue donde lo dejó la persona');
  assert.equal(recovered, 0, 'no vuelve al control anterior');

  // Si la respuesta retira el control enfocado, el foco cae al cuerpo y se recupera una vez.
  const removing = refreshKeepingFocus(async () => {
    segundo.isConnected = false;
    active = null;
    return 'sin el control';
  }, view);
  await removing;
  assert.equal(recovered, 1);

  // Con el foco fuera de la guía (por ejemplo, en la barra lateral), no se mueve.
  active = { name: 'barra lateral', isConnected: true };
  await refreshKeepingFocus(async () => 'igual', view);
  assert.equal(recovered, 1);
});

test('tras fallar el llavero, el foco que soltó el campo desactivado vuelve al campo de la clave', async () => {
  // Página ficticia: el campo de la clave, desactivado mientras se guardaba, y el foco perdido.
  let active: unknown = null;
  let recovered = 0;
  const field = { isConnected: true, disabled: true, focus: () => { active = field; } };
  let settled = false;
  const view = {
    settle: async () => { settled = true; field.disabled = false; },
    active: () => active,
    field: () => field,
    recover: () => { recovered += 1; },
  };
  // El fallo reactiva el campo al asentarse la vista: Intro desde él reintenta.
  await focusAfterKeySave(view);
  assert.ok(settled, 'decide antes de que la vista refleje el fallo');
  assert.equal(active, field, 'el foco no vuelve al campo de la clave');
  assert.equal(recovered, 0);

  // Si la persona ya movió el foco (por ejemplo, con Tab a «Elegir otra IA»), no se toca.
  const elsewhere = { name: 'Elegir otra IA' };
  active = elsewhere;
  await focusAfterKeySave(view);
  assert.equal(active, elsewhere);
  assert.equal(recovered, 0);

  // Con el guardado sin confirmar (campo desactivado) o ya sin campo, el foco va al título del paso.
  active = null;
  field.disabled = true;
  await focusAfterKeySave({ ...view, settle: async () => {} });
  assert.equal(recovered, 1, 'con el campo desactivado, el foco no va al título');
  await focusAfterKeySave({ ...view, settle: async () => {}, field: () => undefined });
  assert.equal(recovered, 2, 'sin campo, el foco no va al título');
  await focusAfterKeySave({ ...view, settle: async () => {}, field: () => ({ ...field, disabled: false, isConnected: false }) });
  assert.equal(recovered, 3, 'con el campo retirado, el foco no va al título');
});

test('Grok y Hermes se pueden preparar y elegir tras verificar la CLI, no si la sonda se agota', () => {
  for (const [id, display_name, command] of [
    ['grok', 'Grok', 'grok login'],
    ['hermes', 'Hermes', 'hermes setup'],
  ]) {
    const installed: EngineEntry = { ...engine, id, display_name, version: '1.2.3', status: { state: 'unchecked' } };
    const missing: EngineEntry = { ...installed, available: false, status: { state: 'not_installed' } };
    const timedOut: EngineEntry = { ...installed, available: false };
    assert.equal(canSelectEngine(missing), false);
    assert.equal(engineLoginCommand(missing), undefined);
    assert.equal(canSelectEngine(installed), true);
    assert.equal(engineLoginCommand(installed), command);
    assert.match(engineSetupHint(installed), /no puede confirmar la sesión/);
    assert.match(engineRecheckSummary([missing], [installed]), /se puede elegir.*no se ha comprobado/);
    assert.equal(canSelectEngine(timedOut), false);
    assert.equal(engineLoginCommand(timedOut), undefined);
    assert.equal(engineOption(timedOut), `${display_name} · sin probar`);
    assert.match(engineRecheckSummary([timedOut], [installed]), /se puede elegir/);
  }
});

test('Ajustes puede retomar la guía con el bot principal configurado y un equipo existente', () => {
  const configured = { ...bot, engine: 'fake' };
  const teammate = { ...bot, id: 'otro', is_front: false };
  assert.equal(onboardingBot(undefined, [teammate, configured]), undefined);
  assert.equal(resumeOnboardingBot(true, [teammate, configured]), configured);
  assert.equal(resumeOnboardingBot(false, [teammate, configured]), undefined);
  assert.equal(resumeOnboardingBot(true, [teammate]), undefined);
});

test('la guía en Ajustes no ofrece acciones entre los dos eventos de cambio de principal', () => {
  const former = { ...bot, is_front: false };
  const incoming = { ...bot, id: 'relevo', is_front: false };
  const promoted = { ...incoming, is_front: true };
  assert.equal(resumeOnboardingBot(true, [bot, incoming]), bot);
  assert.equal(resumeOnboardingBot(true, [bot, promoted]), undefined);
  assert.equal(resumeOnboardingBot(true, [promoted, bot]), undefined);
  assert.equal(resumeOnboardingBot(true, [former, promoted]), promoted);
});

test('al volver tras guardar la clave, el catálogo permite continuar sin pedirla otra vez', () => {
  const provider: EngineEntry = { ...engine, id: 'openai', kind: 'api', status: { state: 'needs_api_key' },
    available: false, needs_api_key: true, default_base_url: 'https://ejemplo.test/v1' };
  assert.deepEqual(onboardingEngines([provider]), [provider]);
  assert.equal(asksForKey(provider), true);
  const stored: EngineEntry = { ...provider, has_api_key: true, status: { state: 'unchecked' } };
  assert.deepEqual(onboardingEngines([stored]), [stored]);
  assert.equal(asksForKey(stored), false);
});

test('la salida local está en el pie común y no confirma un guardado sin acuse', () => {
  const guide = readFileSync(new URL('../src/lib/Onboarding.svelte', import.meta.url), 'utf8');
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  assert.match(guide, /<footer>\s*<button[^>]+onclick=\{skip\}>Saltar<\/button>\s*\{#if onLeaveLocally\}\s*<button[^>]+onclick=\{leaveGuideLocally\}/);
  assert.match(guide, /function leaveGuideLocally\(\) \{\s+if \(keyField\) keyField.value = '';\s+left = true;\s+onLeaveLocally\?\.\(\);\s+\}/);
  assert.match(app, /onLeaveLocally=\{\(\) => \{ dismissedGuide = bot.id; \}\}/);
  assert.doesNotMatch(app.slice(app.indexOf('const guideBot'), app.indexOf('let localGuide')), /store.connected/);
});

test('el paso y el motor elegido se conservan al cerrar y retomar la guía', () => {
  const entries = new Map<string, string>();
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => entries.set(key, value),
  } });
  saveGuideEngine('coordi', 'codex');
  saveGuideProgress('coordi', 'team');
  assert.equal(guideEngine('coordi'), 'codex');
  assert.equal(guideProgress('coordi'), 'team');
  saveGuideProgress('coordi', 'forge');
  assert.equal(guideProgress('coordi'), 'forge');
  assert.equal(resumeGuideAt(guideProgress('coordi'), true), 'forge');
  // Al volver de la forja se guarda el equipo como destino de la guía.
  saveGuideProgress('coordi', 'team');
  assert.equal(guideProgress('coordi'), 'team');
  assert.equal(resumeGuideAt(guideProgress('coordi'), false), 'team');
  saveGuideProgress('coordi', 'complete');
  assert.equal(guideEngine('coordi'), 'codex');
  assert.equal(guideProgress('coordi'), 'complete');
});
