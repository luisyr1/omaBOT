import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createServer } from './vite-server.ts';
import type { Bot, EngineEntry, Status } from '../src/lib/types.ts';

const bot = {
  id: 'bot-ficticio', name: 'Coordi', engine: 'default', is_front: true, mascot_seed: 7,
  created_at_ms: 1, capabilities: ['coordination'],
} as Bot;

function engine(id: string, name: string, state: EngineEntry['status']['state'], extra: Partial<EngineEntry> = {}): EngineEntry {
  return {
    id, display_name: name, kind: 'cli', available: state !== 'not_installed', status: { state },
    models: [], has_api_key: false, needs_api_key: false, ...extra,
  };
}

const engines = [
  engine('claude', 'Claude Code', 'ready', { personal_session_only: true }),
  engine('codex', 'Codex', 'needs_login'),
  engine('grok', 'Grok', 'not_installed', {
    install: { action: 'install', method: 'npm', command: "printf 'Instalación ficticia'" },
  }),
  engine('openai-ficticio', 'Proveedor ficticio', 'needs_api_key', {
    kind: 'api', available: true, needs_api_key: true, default_base_url: 'https://ejemplo.invalid/v1',
  }),
  engine('otro', 'Otro motor', 'broken', { detail: 'Necesita un servicio de usuario activo.' }),
];

async function renderGuide(savedEngine?: string, catalog = engines, confirmedAccess?: string, failed = false) {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const [{ default: Onboarding }, { store }, { render }, { setLanguagePreference }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/Onboarding.svelte'),
      vite.ssrLoadModule('/src/lib/store.svelte.ts'),
      vite.ssrLoadModule('svelte/server'),
      vite.ssrLoadModule('/src/lib/i18n.ts'),
    ]);
    // Los textos que se comprueban son los españoles, sea cual sea el idioma del equipo.
    setLanguagePreference('es');
    Object.assign(store, {
      status: { onboarding_bot_id: bot.id, default_engine: 'claude' } as Status,
      bots: [bot],
      engines: { engines: catalog, default_engine: 'claude', checked_at_ms: 1 },
      enginesLoading: false,
      enginesError: failed ? 'No se pudo leer el catálogo de motores.' : null,
    });
    return render(Onboarding, {
      props: { bot, savedEngine, confirmedAccess, onSkip: async () => {}, onComplete: () => {} },
    }).body;
  } finally {
    await vite.close();
  }
}

test('la bienvenida ordena IA listas, pasos pendientes y opciones restantes con texto de estado', async () => {
  const html = await renderGuide();
  assert.match(html, /¿Con qué IA quieres trabajar\?/);
  assert.match(html, /Después prepararás el acceso/);
  assert.match(html, /aria-label="Pasos de la bienvenida"/);
  assert.match(html, /aria-current="step"/);
  assert.ok(html.indexOf('Listas para usar') < html.indexOf('Necesitan un paso'));
  assert.ok(html.indexOf('Claude Code') < html.indexOf('Codex'));
  const readyCard = html.slice(html.indexOf('Claude Code'), html.indexOf('Codex'));
  assert.match(readyCard, /Lista/);
  assert.doesNotMatch(readyCard, /Cómo iniciar sesión/);
  assert.match(html, /Lista/);
  assert.match(html, /Falta iniciar sesión/);
  assert.match(html, /Sin instalar/);
  assert.match(html, /Propuesta/);
  assert.match(html, /Otras opciones/);
  assert.equal((html.match(/Para instalar una IA o iniciar sesión/g) ?? []).length, 1);
  assert.match(html, /<summary[^>]*>Cómo iniciar sesión<\/summary>[\s\S]*?<pre[^>]*><code[^>]*>codex login<\/code><\/pre>[\s\S]*?>Copiar<\/button>/);
  assert.match(html, /<summary[^>]*>Cómo instalarla<\/summary>[\s\S]*?<pre[^>]*><code[^>]*>printf 'Instalación ficticia'<\/code><\/pre>[\s\S]*?>Copiar<\/button>/);
});

test('los pasos de acceso y nombre conservan el indicador y terminan abriendo el chat', async () => {
  const access = await renderGuide('openai-ficticio');
  assert.match(access, /Prepara el acceso/);
  assert.match(access, /Clave de API/);
  assert.match(access, /aria-current="step"/);

  const ready = engines.map((entry) => entry.id === 'openai-ficticio'
    ? { ...entry, status: { state: 'ready' as const }, has_api_key: true }
    : entry);
  // Con la clave ya guardada, el paso 2 confirma el acceso antes de pasar al nombre.
  const savedKey = await renderGuide('openai-ficticio', ready);
  assert.match(savedKey, /Prepara el acceso/);
  assert.match(savedKey, /Proveedor ficticio ya tiene acceso\./);
  assert.match(savedKey, /Ya tienes la clave guardada\./);
  assert.doesNotMatch(savedKey, /no necesita ninguna clave/);
  assert.doesNotMatch(savedKey, /Clave de API/);
  const step3 = await renderGuide('openai-ficticio', ready, 'openai-ficticio');
  assert.match(step3, /Ponle nombre a tu asistente/);
  assert.doesNotMatch(step3, /Coordi/, 'el nombre de serie se cuela en la guía');
  assert.match(step3, /Abrir el chat/);
  assert.equal((step3.match(/btn primary/g) ?? []).length, 1, 'un solo botón principal en el paso 3');
  assert.ok(step3.indexOf('id="guide-mascot"') < step3.indexOf('Abrir el chat'), '«Abrir el chat» va debajo del desplegable');
  assert.match(step3, /Elegir otra IA/);
  assert.doesNotMatch(step3, /Cambiar motor/);
  const guide = readFileSync(new URL('../src/lib/Onboarding.svelte', import.meta.url), 'utf8');
  const app = readFileSync(new URL('../src/App.svelte', import.meta.url), 'utf8');
  const chat = readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
  assert.doesNotMatch(guide.replace(/<(script|style)[\s\S]*?<\/\1>/g, ''), /\bCoordi\b/, 'un texto de la guía da el nombre por hecho');
  assert.match(guide, /Al terminar se abrirá el chat con una idea para tu primer encargo/);
  assert.match(guide, /onclick=\{\(\) => finish\(engine\)\}>Abrir el chat<\/button>/);
  assert.match(app, /async function openGuidedChat\(bot: Bot, team = false\)[\s\S]*?await openChat\(bot\)/);
  assert.match(chat, /Prueba tu primer encargo/);
  assert.match(chat, /const SUGGESTIONS = \$derived/);
  assert.match(guide, /window\.addEventListener\('focus', onWindowFocus\)/);
  assert.match(guide, /refreshKeepingFocus\(async \(\) => \{\s*const snapshot = await store\.loadEngines\(true\)/);
  assert.match(guide, /onfocusin=\{\(event\) => \{ if \(event\.target instanceof HTMLElement\) lastFocused = event\.target; \}\}/);
  assert.doesNotMatch(guide, /scrollTop/, 'la recarga en segundo plano no restaura un desplazamiento antiguo');
  // Guardar o comprobar la clave desactiva el campo y suelta el foco: al terminar, se recupera.
  assert.equal((guide.match(/finally \{\s*busy = false;\s*keepKeyFocus\(\);\s*\}/g) ?? []).length, 2,
    'guardar o comprobar la clave no recupera el foco al terminar');
  assert.match(guide, /focusAfterKeySave\(\{[\s\S]*?field: \(\) => keyField,[\s\S]*?recover: \(\) => heading\?\.focus/);
  // El título recibe el foco por programa sin contorno; los controles conservan el foco visible.
  assert.match(guide, /id="guide-title" bind:this=\{heading\} tabindex="-1"/);
  assert.match(guide, /\n  h1:focus \{ outline: none; \}/);
  assert.match(guide, /:is\(button, input, select, summary\):focus-visible \{ outline: 2px solid var\(--blue\);/);
  assert.match(guide, /onclick=\{leaveGuideLocally\}>Salir de la guía<\/button>/);
  assert.match(guide, /copied === command \? 'Copiada' : 'Copiar'/);
  assert.match(guide, /\.command-block pre \{[^}]*overflow-wrap: anywhere;/);
  assert.match(guide, /@media \(max-width: 520px\) \{[\s\S]*?\.command-block \{ grid-template-columns: minmax\(0, 1fr\); \}/);
});

test('sin IA lista se puede comprobar la instalación y recuperar la selección tras un fallo de lectura', async () => {
  const missing = engine('codex', 'Codex', 'not_installed', {
    install: { action: 'install', method: 'npm', command: "printf 'Instalación ficticia'" },
  });
  const start = await renderGuide(undefined, [missing]);
  assert.match(start, /Con una sola IA basta[\s\S]*?<ol>[\s\S]*?Volver a comprobar\s*<\/button>[\s\S]*?Cómo instalarla/);
  assert.doesNotMatch(start, /Listas para usar|>Usar esta IA<|Añadir clave/);

  const login = engine('codex', 'Codex', 'needs_login');
  const pending = await renderGuide(undefined, [login]);
  assert.match(pending, /Falta iniciar sesión[\s\S]*?codex login/);
  assert.doesNotMatch(pending, />Usar esta IA<|Añadir clave|type="password"/);

  const empty = await renderGuide(undefined, [], undefined, true);
  assert.match(empty, /role="alert"[^>]*>No se pudo leer[\s\S]*?Volver a comprobar/);
  assert.doesNotMatch(empty, /últimos datos/);

  const ready = engine('codex', 'Codex', 'ready', { personal_session_only: true });
  const stale = await renderGuide('codex', [ready], 'codex', true);
  assert.match(stale, /Volver a comprobar\s*<\/button>[\s\S]*?últimos datos disponibles/);
  assert.match(stale, /<strong>Codex<\/strong>[\s\S]*?Abrir el chat/);
  const expired = await renderGuide('codex', [login], 'codex');
  assert.match(expired, /Conservamos tu elección de Codex/);
  assert.doesNotMatch(expired, /Abrir el chat|type="password"/);
  const retry = await renderGuide('codex', [ready], 'codex');
  assert.match(retry, /<strong>Codex<\/strong>[\s\S]*?Abrir el chat/);
  assert.doesNotMatch(retry, /No se pudo leer|type="password"/);
});

test('el catálogo descarta el detalle del fallo y al recuperarse solo retira su propio aviso', async (t) => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
  const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
  const catalog = { engines, default_engine: 'claude', checked_at_ms: 1 };
  for (const later of [null, 'Aviso posterior']) {
    api.listEngines = async () => { throw new Error('MARCADOR_FICTICIO'); };
    await store.loadEngines(false);
    assert.equal(store.notice, 'No se pudo leer el catálogo de motores.');
    assert.equal(store.enginesError, store.notice);
    api.listEngines = async () => {
      if (later) store.notice = later;
      return catalog;
    };
    await store.loadEngines(true);
    assert.equal(store.enginesError, null);
    assert.equal(store.notice, later);
  }
});

test('una CLI lista indica qué sesión se comprobó y ofrece «Siguiente» sin pedir clave', async () => {
  const access = await renderGuide('claude');
  assert.match(access, /Prepara el acceso/);
  assert.match(access, /Tu sesión personal de Claude Code está activa\. El acceso de tu asistente aún no se ha comprobado\./);
  assert.match(access, /Esta IA no necesita ninguna clave\./);
  assert.match(access, />Siguiente<\/button>/);
  assert.doesNotMatch(access, /Clave de API|type="password"/);
  assert.doesNotMatch(access, /guide-mascot/);

  const step3 = await renderGuide('claude', engines, 'claude');
  assert.match(step3, /Ponle nombre a tu asistente/);
  assert.doesNotMatch(step3, /Coordi/, 'el nombre de serie se cuela en la guía');
  assert.match(step3, /<strong>Claude Code<\/strong>/);
  assert.doesNotMatch(step3, /Clave de API/);

  // Grok y Hermes sin comprobación de sesión no prometen acceso.
  const grok = engine('grok', 'Grok', 'unchecked', { available: true });
  const unchecked = await renderGuide('grok', [grok]);
  assert.match(unchecked, /Grok está instalado\. omaBOT no puede confirmar la sesión/);
  assert.doesNotMatch(unchecked, /ya tiene acceso/);
});

test('el texto de los estados supera contraste AA en las tres pieles oscuras', () => {
  const guide = readFileSync(new URL('../src/lib/Onboarding.svelte', import.meta.url), 'utf8');
  const css = readFileSync(new URL('../src/app.css', import.meta.url), 'utf8');
  assert.match(guide, /\.state-badge \{[^}]*background: var\(--bg\); color: var\(--text-strong\);/);
  const luminance = (hex: string) => {
    const [r, g, b] = hex.match(/[a-f0-9]{2}/gi)!.map((part) => parseInt(part, 16) / 255)
      .map((value) => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const ratio = (foreground: string, background: string) => {
    const a = luminance(foreground);
    const b = luminance(background);
    return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  };
  for (const selector of [":root", ":root[data-skin='grafito']", ":root[data-skin='calido']"]) {
    const start = css.indexOf(`${selector} {`);
    assert.notEqual(start, -1, `falta la piel ${selector}`);
    const end = css.indexOf('}', start);
    const declarations = css.slice(start, end);
    const foreground = declarations.match(/--text-strong:\s*(#[a-f0-9]{6})/i)?.[1];
    const background = declarations.match(/--bg:\s*(#[a-f0-9]{6})/i)?.[1];
    assert.ok(foreground && background, `faltan colores de ${selector}`);
    assert.ok(ratio(foreground, background) >= 4.5, `${selector} no alcanza 4.5:1`);
  }
});

test('una IA instalada que tarda en contestar no se esconde: sale comprobándose (#1668)', async () => {
  const slow = engine('claude', 'Claude Code', 'unchecked', { available: false, checking: true });
  const html = await renderGuide(undefined, [slow, ...engines.slice(2)]);
  assert.ok(html.includes('Otras opciones'));
  assert.ok(html.indexOf('Claude Code') < html.indexOf('Otras opciones'));
  assert.match(html, /Comprobando…/);
});

test('el catálogo se vuelve a leer solo mientras un motor se comprueba', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
    const asked: boolean[] = [];
    api.listEngines = async (refresh: boolean) => {
      asked.push(refresh);
      const checking = asked.length < 3;
      return { engines: [engine('claude', 'Claude Code', checking ? 'unchecked' : 'ready', { checking })], default_engine: 'claude', checked_at_ms: 1 };
    };
    await store.loadEngines(true);
    assert.equal(store.enginesLoading, false, 'la guía no se queda esperando');
    await new Promise((resolve) => setTimeout(resolve, 3500));
    assert.deepEqual(asked, [true, false, false]);
    assert.equal(store.engines.engines[0].status.state, 'ready');
  } finally {
    await vite.close();
  }
});
