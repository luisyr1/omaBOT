/** App real con un puente Tauri ficticio: bienvenida, equipo y ajustes (#545). Sin red ni cuota. */
import '@fontsource/nunito/latin-500.css';
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-500.css';
import '../../src/startup.css';
import { mount } from 'svelte';
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import App from '../../src/App.svelte';
import Onboarding from '../../src/lib/Onboarding.svelte';
import { initSkin } from '../../src/lib/skin';
import { store, type View } from '../../src/lib/store.svelte';
import { setLanguagePreference } from '../../src/lib/i18n';

const query = new URLSearchParams(location.search);
/** `guia`: primer arranque; `retomada`: la guía ya guardó y se cerró en el paso del equipo; `equipo`: todo el equipo; `solo`: únicamente Coordi. */
const state = query.get('state') ?? 'equipo';
/** `lleno`: pantallas con datos ficticios; `vacio`: sin nada todavía; `error`: las lecturas fallan. */
const data = query.get('data') ?? 'vacio';
const now = Date.now();
const calls: Record<string, unknown>[] = [];
/** Errores de los próximos `update_bot`, como texto, igual que los da el puente. */
const failures: string[] = [];

const look = (kind: string, color: string, eyes = 'pastillas') => ({ kind, material: 'mixto', eyes, gaze: 'frente', color });
const templates = [
  ['assistant', 'Asistente', 'Te ayuda con encargos generales y preguntas del día a día.', ['memory'], look('circulo', '#7dcfff')],
  ['writer', 'Redactor', 'Escribe y revisa textos, correos y documentos.', ['memory'], look('nube', '#9ece6a', 'contento')],
  ['researcher', 'Investigador', 'Busca, compara fuentes y resume lo que encuentra.', ['memory'], look('hexagono', '#bb9af7', 'puntos')],
  ['developer', 'Programador', 'Trabaja en el código y propone cambios para revisión.', ['dev'], look('cuadrado', '#e0af68', 'rendija')],
].map(([id, name, blurb, capabilities, mascot]) => ({
  id, name, blurb, capabilities, mascot, group: id === 'developer' ? 'dev' : 'assistant', soul: '', instructions: '',
}));
let bots: Record<string, unknown>[] = [
  { id: 'bot-coordi', name: 'Coordi', template: 'coordinator', is_front: true, engine: state === 'retomada' ? 'claude' : 'default', mascot_seed: 21,
    created_at_ms: now - 86_400_000, channel_id: 'canal-coordi', capabilities: ['coordination'], mascot: look('gota', query.has('mascota-blanca') ? '#e9e7f2' : '#7aa2f7') },
];
if (state === 'equipo') bots.push(...templates.slice(1).map((t, i) => ({
  id: `bot-${t.id}`, name: t.name, template: t.id, is_front: false, engine: 'default', mascot_seed: 30 + i,
  created_at_ms: now - 3_600_000, channel_id: `canal-${t.id}`, capabilities: t.capabilities, mascot: t.mascot,
})));
if (query.has('gemelo')) bots.push({ ...bots[0], id: 'bot-gemelo', name: 'coordi', is_front: false, channel_id: 'canal-gemelo' });
const states: Record<string, string> = { 'bot-researcher': 'working', 'bot-developer': 'waiting_approval' };

const engine = (id: string, display_name: string, status: string, extra = {}) => ({
  id, display_name, kind: 'cli', available: status !== 'not_installed', status: { state: status },
  models: [], has_api_key: false, needs_api_key: false, ...extra,
});
const engines = [
  engine('claude', 'Claude Code', 'ready', { personal_session_only: true, version: 'claude 0.0.0', models: [{ id: 'modelo-grande', display_name: 'Modelo grande' }, { id: 'modelo-rapido', display_name: 'Modelo rápido' }] }),
  ...(state === 'retomada' || query.has('opencode') ? [engine('opencode', 'OpenCode', 'ready')] : []),
  engine('codex', 'Codex', 'needs_login', { version: 'codex 0.0.0' }),
  engine('grok', 'Grok', 'not_installed', { install: { action: 'install', method: 'npm', command: "printf 'Instalación ficticia'" } }),
  engine('openai', 'OpenAI', 'needs_api_key', { kind: 'api', needs_api_key: true, default_base_url: 'https://ejemplo.invalid/v1' }),
];
const channels = [
  { id: 'canal-general', name: 'general', created_at_ms: now, members: [], bot_id: null },
  { id: 'canal-oficina', name: 'oficina', created_at_ms: now, members: ['bot-writer', 'bot-researcher'], bot_id: null },
];
const empty = {
  tasks: [], items: [], unread: [], snoozes: [], plugins: [], questions: [], templates: [], groups: [], review_rules: [],
  proposals: [], grants: [], suggestions: [], queue: [], briefs: [], messages: [], active_replies: [], skills: [],
  routines: [], entries: [], reactions: [], rules: [], secrets: [], versions: [], lessons: [], files: [], logins: [],
  processes: [], gateways: [], records: [], pages: [], reviews: [],
};

const HOUR = 3_600_000;
const memory = [
  { id: 'm1', date: '2026-11-02', origin: 'person', text: 'Los lunes trabajo desde casa.', protected: true },
  { id: 'm2', date: '2026-11-20', origin: 'bot', text: 'El informe semanal se entrega los viernes antes de las 12:00.' },
  { id: 'm3', date: '2026-12-01', origin: 'person', text: 'Prefiero párrafos cortos y sin anglicismos.', pinned: true },
  { id: 'm4', date: '2026-12-10', origin: 'bot', text: 'La campaña de invierno usa el tono de la ficha de marca.', until: '2027-01-15' },
];
const rules = [
  { tool: 'Bash', scope: 'git status*', effect: 'allow', note: 'Creada al responder «Siempre»' },
  { tool: 'WebFetch', scope: 'domain:ejemplo.invalid', effect: 'ask' },
  { tool: 'Bash', scope: 'rm:*', effect: 'deny' },
];
const used = (turns: number, input_tokens: number, output_tokens: number, cost_micros?: number) => ({
  turns, input_tokens, output_tokens, cache_read_tokens: input_tokens * 3, cache_write_tokens: 0, unpriced: 0, duration_ms: turns * 42_000, ...(cost_micros ? { cost_micros } : {}),
});
/** Uso ficticio por motor, bot o día. */
function usage({ group_by, range }: Record<string, unknown>) {
  const rows = group_by === 'day' ? [18, 42, 25, 0, 61, 33, 12].map((k, i) => ({ key: `2026-12-${16 + i}`, label: `2026-12-${16 + i}`, totals: used(k ? 6 : 0, k * 1000, k * 220) }))
    : group_by === 'bot' ? [['bot-coordi', 'Coordi', 90], ['bot-writer', 'Redactor', 61], ['bot-developer', 'Programador', 140]].map(([key, label, k]) => ({ key, label, totals: used(12, Number(k) * 1000, Number(k) * 210) }))
    : [{ key: 'claude', label: 'Claude Code', totals: used(31, 231_000, 48_000) }, { key: 'openai', label: 'OpenAI', totals: used(6, 60_000, 11_000, 420_000) }];
  return { report: { range, group_by, since_ms: now - 6 * 24 * HOUR, until_ms: now + 24 * HOUR, total: used(37, 291_000, 59_000, 420_000), rows,
    budgets: [{ budget: { engine: 'claude', window: 'week', max_tokens: 400_000 }, label: 'Claude Code', window_start_ms: now - 48 * HOUR, window_end_ms: now + 120 * HOUR, used: used(31, 231_000, 48_000), used_fraction: 0.7, elapsed_fraction: 0.4 }],
    limits: [{ engine: 'codex', at_ms: now - HOUR, resets_at_ms: now + 3 * HOUR }] } };
}
const full: Record<string, () => unknown> = {
  get_user_file: () => ({ file: { name: 'USER.md', path: '~/.config/ejemplo/USER.md', content: 'Me llamo Alex.\nPrefiero respuestas cortas y en español.\n', max_bytes: 16384 } }),
  list_profile_proposals: () => ({ proposals: [{ id: 'pp1', bot_id: 'bot-writer', text: 'Prefiere que los correos no pasen de cinco líneas.', reason: 'Has acortado los tres últimos borradores.', state: 'pending', created_at_ms: now - HOUR }] }),
  attention: () => ({ ...empty, items: [
    { key: 'approval:1', kind: 'approval', title: 'Programador quiere ejecutar los controles', bot_id: 'bot-developer', urgency: 'high', created_at_ms: now - 600_000 },
    { key: 'question:1', kind: 'question', title: '¿Incluyo la lista de asistentes?', bot_id: 'bot-writer', urgency: 'normal', created_at_ms: now - 900_000 },
  ] }),
  list_memory: () => ({ memory: { bot_id: 'bot-writer', entries: memory, bytes: 1900, max_bytes: 16384, in_prompt: 3, prompt_limit_chars: 6000, path: '~/ejemplo/MEMORY.md' } }),
  get_memory_tidy: () => ({ tidy: { bot_id: 'bot-writer', config: { enabled: true, every_days: 7 }, custom: false, last_run_ms: now - 48 * HOUR, last_outcome: 'clean', next_run_ms: now + 120 * HOUR, snapshots: [{ id: 's1', created_at_ms: now - 72 * HOUR, reason: 'caducadas', entries: 5 }] } }),
  list_skills: () => ({ skills: [
    { name: 'informe-semanal', description: 'Prepara el informe semanal con lo hecho, lo pendiente y los riesgos.', source: 'library', path: '~/ejemplo/skills/informe-semanal', bytes: 900, active: true, files: ['plantilla.md'] },
    { name: 'guia-de-estilo', description: 'Tono, tratamiento y palabras que evitamos.', source: 'external', path: '~/ejemplo/guia', bytes: 400, active: false, license: 'MIT' },
  ] }),
  get_permission_mode: () => ({ global: 'auto', override_mode: 'ask', effective: 'ask' }),
  get_approval_review: () => ({ enabled: true, used_today: 12, daily_limit: 100 }),
  list_permission_rules: () => ({ rules, claude_allowed_tools: ['Read', 'Glob'] }),
  get_approval_stats: () => ({ days: [3, 6, 2].map((human_received, i) => ({
    date: `2026-12-${20 + i}`, has_data: true, incomplete: i === 0, human_received, human_allowed: human_received - 1, human_denied: 1, human_expired: 0, human_pending: 0,
    human_coordinator_allowed: 0, human_coordinator_denied: 0, automatic_allowed: 40 + i, automatic_denied: 2,
    coordinator_received: 0, coordinator_allowed: 0, coordinator_denied: 0, coordinator_expired: 0, coordinator_pending: 0,
  })) }),
  list_bot_versions: () => ({ versions: [
    { bot_id: 'bot-writer', version: 3, source: 'manual', created_at_ms: now - 5 * HOUR, changes: [{ field: 'instructions', diff: [{ op: 'remove', text: 'Escribe largo.' }, { op: 'add', text: 'Escribe corto y claro.' }] }] },
    { bot_id: 'bot-writer', version: 2, source: 'approval', created_at_ms: now - 50 * HOUR, changes: [{ field: 'permissions', sensitive: true, diff: [{ op: 'add', text: 'Permitir Bash(git status*)' }] }] },
    { bot_id: 'bot-writer', version: 1, source: 'initial', created_at_ms: now - 90 * HOUR },
  ] }),
  list_bot_proposals: () => ({ proposals: [{ id: 'bp1', bot_id: 'bot-writer', proposed_by: 'bot-coordi', reason: 'Los últimos textos salieron demasiado largos.', state: 'pending', created_at_ms: now - HOUR, changes: [{ field: 'soul', diff: [{ op: 'add', text: 'Vas al grano.' }] }] }] }),
  get_compaction_threshold: () => ({ percent: 80 }),
  list_processes: () => ({ processes: [
    { pid: 4101, ppid: 1, pgid: 4101, bot_id: 'bot-developer', kind: 'job', command: 'cargo test --workspace', started_at_ms: now - 300_000, rss_bytes: 6e8, active: true },
    { pid: 3990, ppid: 1, pgid: 3990, bot_id: 'bot-developer', kind: 'turn', command: 'vite --port 0', cwd: '~/ejemplo/web', started_at_ms: now - 7 * HOUR, rss_bytes: 2e8, active: false },
  ] }),
  list_receipts: () => ({ head: { seq: 42, hash: 'a'.repeat(64) }, receipts: [42, 41].map((seq) => ({
    content: { seq, at_ms: now - seq * 60_000, action: seq === 42 ? 'aprobacion' : 'pr', outcome: 'ok', operation: null, bot_id: 'bot-developer', task_id: null, reference: null, pr_number: seq === 41 ? 7 : null },
    previous_hash: 'b'.repeat(64), hash: 'a'.repeat(64) })) }),
  verify_receipts: () => ({ verification: { head: { seq: 42, hash: 'a'.repeat(64) }, checked: 42, problem: null } }),
  openai_api_status: () => ({ status: { enabled: false, port: 8790, base_url: null } }),
  gateway_status: () => ({ gateways: [
    { kind: 'telegram', configured: true, enabled: true, dm_only: true, state: 'connected', account: '@equipo_prueba_bot',
      chats: [{ chat_id: '1', user_id: '1', name: 'Alex', kind: 'direct', paired_at_ms: now - 90 * HOUR, brief: true, last_seen_ms: now - 2 * HOUR }],
      rejected: [{ sender_id: '9', name: 'Desconocido', chat_kind: 'direct', reason: 'sin emparejar', count: 2, first_at_ms: now - 9 * HOUR, last_at_ms: now - 8 * HOUR }] },
    { kind: 'slack', configured: true, enabled: true, dm_only: true, state: 'error', detail: 'Slack rechaza el token. Guarda uno nuevo.', chats: [] },
    { kind: 'discord', configured: false, enabled: false, dm_only: true, state: 'off', chats: [] },
  ] }),
  get_utility_models: () => ({ settings: { environment: null, models: ['general', 'explanation', 'compaction', 'title', 'memory', 'group', 'goal', 'permission'].map((usage) => ({
    usage, choice: usage === 'general' ? { kind: 'engine', entry: 'claude' } : { kind: usage === 'permission' ? 'none' : 'inherit' },
    effective: usage === 'permission' ? null : 'claude', warning: usage === 'goal' ? 'El motor elegido no está disponible ahora.' : null })) } }),
  get_approval_description: () => ({ enabled: true }),
};

async function reply(req: Record<string, unknown>): Promise<unknown> {
  calls.push(req);
  const essential = ['list_engines', 'list_templates'].includes(String(req.type));
  if (data === 'error' && !essential) throw new Error('Lectura ficticia fallida');
  if (req.type === 'usage') return usage(req);
  if (data === 'lleno' && full[String(req.type)]) return full[String(req.type)]();
  switch (req.type) {
    case 'list_engines': return { engines, default_engine: 'claude', checked_at_ms: now };
    case 'list_templates': return { ...empty, templates, groups: [{ id: 'assistant', name: 'Para el día a día' }, { id: 'dev', name: 'Programación' }] };
    case 'get_permission_mode': return { global: 'auto', effective: 'auto' };
    case 'disk_status': return { disk: {
      filesystems: [{ path: '~/ejemplo', mount: '/', total_bytes: 512e9, free_bytes: 200e9, low: false }],
      low: false, thresholds: { min_free_bytes: 20 * 2 ** 30, min_free_percent: 5 }, freeable_bytes: 3e9, checked_at_ms: now,
      breakdown: [{ kind: 'worktrees', path: '', size_bytes: 24e9 }, { kind: 'targets', path: '', size_bytes: 18e9 }, { kind: 'data', path: '', size_bytes: 9e8 }, { kind: 'logs', path: '', size_bytes: 4e7 }],
    } };
    case 'create_bot': {
      const bot = { ...req, id: `bot-${String(req.template)}`, mascot_seed: 40, created_at_ms: now, channel_id: `canal-${String(req.template)}` };
      bots = [...bots, bot];
      await emit('omabot:event', { type: 'bot_created', bot });
      return { bot };
    }
    case 'update_bot':
    case 'update_bot_composite':
    case 'update_bot_checked': {
      const failure = failures.shift();
      if (failure) throw failure;
      const { type: _type, id: bot_id, expected: _expected, ...patch } = req;
      const given = Object.fromEntries(Object.entries(patch).filter(([, value]) => value !== undefined && value !== null));
      const bot = { ...bots.find(({ id }) => id === bot_id), ...given };
      bots = bots.map((entry) => entry.id === bot_id ? bot : entry);
      return { bot };
    }
    case 'get_bot_files': return { bot: bots.find(b => b.id === req.bot_id), files: ['SOUL.md', 'AGENTS.md'].map(name => ({ name, content: '', exists: false, max_bytes: 16384, path: '' })) };
    case 'dismiss_onboarding': onboarding = undefined; return empty;
    default: return empty;
  }
}

let onboarding: string | undefined = state === 'guia' ? 'bot-coordi' : undefined;
if (!query.has('restaurar')) localStorage.clear();
// Los textos que se comprueban son los españoles, sea cual sea el idioma del equipo.
setLanguagePreference('es');
if (state === 'retomada') localStorage.setItem('omabot.onboarding.bot-coordi', JSON.stringify(
  query.get('guia') === 'sin-guardar' ? { engine: 'opencode', access: 'opencode', unsaved: { engine: 'claude', model: '' }, progress: 'engine' }
    : query.get('guia') === 'forja' ? { engine: 'opencode', access: 'opencode', unsaved: { engine: 'claude', model: '' }, progress: 'forge', forgeFromConfig: true }
    : query.get('guia') === 'ajustes' ? { engine: 'opencode', access: 'opencode', progress: 'team' }
      : { engine: 'claude', access: 'claude', progress: 'team' }));
if (!query.has('restaurar')) localStorage.setItem('omabot.skin', query.get('skin') ?? 'noche');
initSkin();
if (query.has('omarchy')) Object.assign(window, { isTauri: true });
mockWindows('main');
mockIPC((command, args) => {
  switch (command) {
    case 'omarchy_theme': return query.has('omarchy') ? { colors: { background: '#eeeeee', foreground: '#111111', accent: '#005599' } } : null;
    case 'visibility': return true;
    case 'connection': return { state: 'connected', socket: 'simulado', daemon_version: '0.0.0-prueba', capabilities: ['utility_models', 'bot_update_checked', 'bot_update_composite'] };
    case 'status': return {
      type: 'status', daemon_version: '0.0.0-prueba', protocol_version: 1, uptime_ms: 60_000, bots: bots.length,
      channels: channels.length, default_engine: 'claude', onboarding_bot_id: onboarding,
      check_settings: data === 'vacio' ? undefined : { check_where: 'local', parallel: 2, jobs: 0, low_priority: true, min_mem_mb: 2048, pressure: true, memory_avg10: 20, cpu_avg10: 60,
        ci_available: true, running_parallel: 2, linux: true, environment: ['jobs'], limits: { parallel: 8, jobs: 32, min_mem_mb: 65536 } },
    };
    case 'list_bots': return bots;
    case 'list_channels': return channels;
    case 'bot_states': return bots.map(({ id }) => ({ bot_id: id, state: states[String(id)] ?? 'idle' }));
    case 'list_messages': return [];
    case 'request': case 'request_structured': return reply((args as { req?: Record<string, unknown> })?.req ?? {});
    default: return undefined;
  }
}, { shouldMockEvents: true });

Object.assign(window, { __entry: { calls, failures,
  /** Otra ventana edita al principal en sus ajustes. */
  edit: async (patch: Record<string, unknown>) => {
    bots = bots.map((bot) => bot.is_front ? { ...bot, ...patch } : bot);
    await emit('omabot:event', { type: 'bot_updated', bot: bots.find((bot) => bot.is_front) });
  }, show: (view: View) => { store.view = view; }, view: () => store.view } });
const view = query.get('view');
if (view) store.view = JSON.parse(view) as View;
if (query.get('guia') === 'forja') {
  // La guía sola, en la pantalla de la forja con «Crear mi primer equipo»: App la abriría en Ajustes.
  await store.start();
  mount(Onboarding, { target: document.getElementById('app')!, props: {
    bot: store.front!, savedEngine: 'opencode', engineUnsaved: { engine: 'claude', model: '' }, confirmedAccess: 'opencode', resumeAt: 'forge',
    onSkip: async () => {}, onComplete: (bot, team) => { calls.push({ type: 'completa', name: bot.name, engine: bot.engine, team }); },
  } });
} else mount(App, { target: document.getElementById('app')! });
