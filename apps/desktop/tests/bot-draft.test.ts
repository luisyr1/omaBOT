import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { cannotPropose, costNote, draftChanges, draftLook, EXAMPLES, failureText, MAX_PHRASE, nearestTemplates, onThisDevice, permissionInfo } from '../src/lib/bot-draft.ts';
import { MASCOT_COLORS } from '../src/lib/mascotPalette.ts';
import { TOOL_CAPS } from './fixtures/tool-caps.ts';
import type { BotDraft, BotDraftFailure, BotTemplate, EngineEntry } from '../src/lib/types.ts';

const root = new URL('../../../', import.meta.url);
const daemon = readFileSync(new URL('crates/omabotd/src/hub/bot_draft.rs', root), 'utf8');
const engine = (id: string, kind: 'cli' | 'api', url?: string) => ({ id, display_name: id.toUpperCase(), kind, default_base_url: url, available: true, status: { state: 'ready' }, models: [] }) as unknown as EngineEntry;
const engines = [engine('claude', 'cli'), engine('openrouter', 'api', 'https://ejemplo.invalid/v1'), engine('ollama', 'api', 'http://127.0.0.1:11434/v1')];
const draft: BotDraft = {
  name: 'Faro', mascot: { kind: 'pixel', shape: 'hoja', material: 'felt', style: 'solido', color: '#9ece6a', accessory: 'none', eyes: 'puntos', gaze: 'lado' },
  soul: 'Claro.', instructions: '- Lee.\n', engine: 'default', skills: [], permissions: [],
};

test('dice qué IA lo propone y qué gasta antes de pedirlo', () => {
  assert.match(costNote('claude', engines), /CLAUDE: gasta una consulta de tu cuenta.*tu frase/);
  assert.match(costNote('openrouter:grande', engines), /OPENROUTER · grande: .*puede cobrarte/);
  assert.match(costNote('ollama:local:8b', engines), /OLLAMA · local:8b, en este equipo: no gasta dinero/);
  // Sin catálogo no se promete que sea gratis.
  assert.match(costNote('ollama:local', [], true), /puede cobrarte/);
  assert.equal(onThisDevice({ ...engines[2], base_url: 'https://127.0.0.1.ejemplo.invalid' }, 'local'), false);
});

test('un modelo de la nube de Ollama no se da por gratis ni por local', () => {
  for (const model of ['gpt-oss:120b-cloud', 'kimi:cloud', 'Grande:CLOUD']) assert.match(costNote(`ollama:${model}`, engines), /puede cobrarte.*Se le envían/, model);
  assert.match(costNote('ollama', engines), /puede cobrarte/, 'sin saber el modelo no se promete');
  assert.match(costNote('ollama:cloudy:8b', engines), /no gasta dinero/);
  assert.match(costNote('claude', engines), /nombres y descripciones de tus habilidades y los nombres de tus complementos y de tus IA/);
  assert.deepEqual(['codex-app', 'codex-app:x', 'codex', 'claude'].map(cannotPropose), [true, true, false, false]);
});

test('cada fallo se explica, también uno que esta app no conoce', () => {
  const reasons: BotDraftFailure[] = ['no_engine', 'engine_changed', 'engine_unavailable', 'quota', 'timeout', 'malformed', 'cancelled', 'failed', 'lost', 'rejected'];
  assert.equal(new Set(reasons.map((reason) => failureText(reason).title)).size, reasons.length);
  assert.equal(failureText('malformed', 'No he recortado nada.').title, 'Ese cambio no cabe');
  assert.equal(failureText('otro' as BotDraftFailure).title, failureText('failed').title);
});

test('explica todo permiso que el daemon puede proponer y calla el que no conoce', () => {
  const proto = readFileSync(new URL('crates/omabot-proto/src/lib.rs', root), 'utf8');
  const offered = [...daemon.slice(daemon.indexOf('const PERMISSIONS'), daemon.indexOf('const NAMES')).matchAll(/\bCAP_([A-Z_]+)/g)].map(([, name]) => new RegExp(`pub const CAP_${name}: &str = "(\\w+)"`).exec(proto)?.[1]);
  assert.equal(offered.length, 16);
  for (const capability of offered) assert.ok(permissionInfo(capability, []), capability);
  for (const unknown of ['todo', 'constructor', '__proto__', 'plugin:inventado']) assert.equal(permissionInfo(unknown, []), undefined, unknown);
  assert.equal(permissionInfo('plugin:g1', [{ id: 'g1', display_name: 'Forja' }])?.label, 'Forja');
});

test('el doble de la vista conoce las mismas capacidades que el daemon', () => {
  const proto = readFileSync(new URL('crates/omabot-proto/src/lib.rs', root), 'utf8');
  const list = proto.slice(proto.indexOf('pub const TOOL_CAPABILITIES'));
  const caps = [...list.slice(0, list.indexOf('];')).matchAll(/CAP_\w+/g)].map(([name]) => new RegExp(`pub const ${name}: &str = "(\\w+)"`).exec(proto)?.[1]);
  assert.deepEqual(TOOL_CAPS, caps);
});

test('los colores y el límite son los del daemon', () => {
  for (const { id, hex } of MASCOT_COLORS) assert.ok(daemon.includes(`("${id}", "${hex}")`), id);
  assert.ok(readFileSync(new URL('crates/omabot-proto/src/bot_draft.rs', root), 'utf8').includes(`PHRASE_CHARS: usize = ${MAX_PHRASE};`));
});

test('cuenta solo lo que cambia, con palabras', () => {
  const names = { engine: (id: string) => `IA ${id}`, permission: (id: string) => `Permiso ${id}` };
  assert.deepEqual(draftChanges(draft, structuredClone(draft), names), []);
  assert.equal(draftLook(draft).kind, 'hoja', 'manda la forma nueva');
  const after = { ...draft, name: 'Tiza', mascot: { ...draft.mascot, color: '#f7768e' }, engine: 'claude', permissions: [{ capability: 'web', reason: 'Buscar.' }] };
  assert.deepEqual(draftChanges(draft, after, names).map(({ label, before, after }) => [label, before, after]).filter(([label]) => label !== 'Aspecto'), [
    ['Nombre', 'Faro', 'Tiza'], ['IA', 'IA default', 'IA claude'], ['Permisos que pediría', 'Ninguno', 'Permiso web'],
  ]);
  assert.match(draftChanges(draft, after, names)[1].after, /color rojo/);
});

test('ofrece las plantillas del catálogo que más se parecen', () => {
  const folder = new URL('prompts/templates/', root);
  const templates = readdirSync(folder).map((id) => {
    const meta = readFileSync(new URL(`${id}/template.toml`, folder), 'utf8');
    const value = (key: string) => new RegExp(`^${key} = "(.*)"`, 'm').exec(meta)?.[1] ?? '';
    return { id, name: value('name'), blurb: value('blurb') } as BotTemplate;
  });
  const first = (phrase: string) => nearestTemplates(phrase, templates)[0].id;
  assert.deepEqual(EXAMPLES.map(first), ['assistant', 'writer', 'researcher', 'home']);
  assert.equal(first('Que me ayude a APRENDER inglés'), 'tutor');
  assert.equal(first('Un bot que programe scripts'), 'developer');
  assert.deepEqual(nearestTemplates('zzz', templates, 2), templates.slice(0, 2));
});
