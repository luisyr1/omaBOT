import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  COMPLEMENTS, findComplements, NO_FILTERS, situationOf, type Filters, type Known,
} from '../src/lib/complements.ts';
import type { Bot, GatewayStatus, Plugin } from '../src/lib/types.ts';

const nameOf = (bot: Bot) => bot.name;
const empty: Known = { plugins: [], gateways: {}, gatewaysLoaded: true, bots: [] };
const entry = (id: string) => COMPLEMENTS.find((item) => item.id === id)!;
const ids = (filters: Partial<Filters>, known = empty) =>
  findComplements({ ...NO_FILTERS, ...filters }, (item) => situationOf(item, known, nameOf).availability)
    .map((item) => item.id);
const plugin = (over: Partial<Plugin> = {}): Plugin => ({
  id: 'forja-ficticia', kind: 'gitea', display_name: 'Forja ficticia', enabled: true, config: {},
  secrets: ['token'], created_at_ms: 0, ...over,
});
const bot = (name: string, capabilities: string[]) => ({ id: name, name, capabilities }) as Bot;

for (const query of ['correo', 'email', 'buzón', 'buzon', 'Correos', 'enviar un email']) {
  test(`«${query}» devuelve Gmail y Outlook al mismo nivel`, () => {
    assert.deepEqual(ids({ query }), ['gmail', 'outlook']);
    assert.equal(entry('gmail').category, entry('outlook').category);
    assert.equal(entry('gmail').route, entry('outlook').route);
  });
}

test('«Preparar mi mañana» devuelve Gmail y Outlook al mismo nivel', () => {
  const query = 'Preparar mi mañana';
  assert.deepEqual(ids({ query }), ['google-calendar', 'gmail', 'outlook', 'calendar']);
  assert.equal(entry('gmail').category, entry('outlook').category);
  assert.equal(entry('gmail').route, entry('outlook').route);
});

test('las tareas de la issue encuentran sus complementos', () => {
  assert.deepEqual(ids({ query: 'preparar una reunión' }), ['google-calendar', 'gmail', 'outlook', 'calendar']);
  assert.deepEqual(ids({ query: 'campaña' }), ['campaigns']);
  for (const query of ['revisar un PR', 'PR', 'pull requests']) assert.deepEqual(ids({ query }), ['github', 'gitea'], query);
  assert.deepEqual(ids({ query: 'hablar desde el móvil' }), ['telegram', 'slack', 'discord']);
});

test('una consulta vacía lo enseña todo y una sin coincidencias, nada', () => {
  assert.equal(ids({ query: '  ' }).length, COMPLEMENTS.length);
  assert.deepEqual(ids({ query: 'facturas de submarinos' }), []);
});

test('los filtros se combinan con la búsqueda', () => {
  assert.deepEqual(ids({ category: 'messaging' }), ['telegram', 'slack', 'discord']);
  assert.deepEqual(ids({ route: 'personal' }), ['github', 'gitea']);
  assert.deepEqual(ids({ availability: 'pending' }), ['gmail', 'outlook', 'calendar', 'campaigns']);
  assert.deepEqual(ids({ availability: 'configured' }), []);
  assert.deepEqual(ids({ availability: 'configured' }, { ...empty, plugins: [plugin()] }), ['gitea']);
  assert.deepEqual(ids({ query: 'correo', category: 'code' }), []);
});

test('sin leer el estado no se afirma si está configurado', () => {
  const unread = { ...empty, plugins: undefined, gatewaysLoaded: false };
  assert.deepEqual(ids({ availability: 'unknown' }, unread), ['github', 'gitea', 'telegram', 'slack', 'discord', 'google-calendar']);
});

test('lo pendiente nunca figura como conectado ni con acciones', () => {
  const known: Known = { ...empty, plugins: [plugin({ identity: 'cuenta-ficticia' })] };
  for (const item of COMPLEMENTS.filter(({ target }) => target.type === 'pending')) {
    assert.deepEqual(situationOf(item, known, nameOf), { availability: 'pending', connections: [] }, item.id);
    assert.deepEqual(item.actions, [], item.id);
    assert.match(item.requirements, /Todavía no se puede configurar/);
    assert.match(item.account, /Ninguna/);
    assert.match(item.requested, /Ninguno/);
    assert.match(item.dataOut, /Nada/);
    assert.match(item.revoke, /descarta/);
    assert.ok(item.target.type === 'pending' && item.target.demo.material.length > 0);
    assert.ok(item.target.type === 'pending' && item.target.demo.result.length > 0);
  }
});

test('los permisos efectivos salen de las capacidades, no de lo que pide el token', () => {
  const effective = (p: Plugin, bots: Bot[]) =>
    situationOf(entry('gitea'), { ...empty, plugins: [p], bots }, nameOf).connections[0];
  const cap = 'plugin:forja-ficticia';
  assert.match(effective(plugin(), [bot('Ajeno', ['dev'])]).effective.join(), /ningún agente/);
  const lines = effective(plugin(), [bot('Lupa', ['review', cap]), bot('Nube', [cap])]).effective;
  assert.match(lines[0], /^Lupa: .*publicar revisiones/);
  assert.doesNotMatch(lines[0], /abrir y actualizar/);
  assert.match(lines[1], /^Nube: .*ninguna herramienta/);
  assert.match(effective(plugin({ enabled: false }), [bot('Lupa', ['review', cap])]).effective[0], /^Ninguno/);
});

test('guardar un token no equivale a una conexión comprobada', () => {
  const connection = (p: Plugin) => situationOf(entry('gitea'), { ...empty, plugins: [p] }, nameOf).connections[0];
  assert.match(connection(plugin()).state, /sin comprobar/);
  assert.equal(connection(plugin({ secrets: [] })).usable, false);
  assert.match(connection(plugin({ identity: 'cuenta-ficticia' })).state, /@cuenta-ficticia/);
});

test('la cuenta de Google sigue lo que dice su pantalla y ningún agente la usa', () => {
  const at = (google: Known['google']) => situationOf(entry('google-calendar'), { ...empty, google, bots: [bot('Lupa', ['accounts', 'plugin:google'])] }, nameOf);
  assert.deepEqual(at(undefined), { availability: 'unknown', connections: [] });
  assert.deepEqual(at('none'), { availability: 'available', connections: [] });
  assert.equal(at('connected').connections[0].usable, true);
  assert.equal(at('reconnect').connections[0].usable, false);
  assert.match(at('connected').connections[0].effective.join(), /Ningún agente/);
  assert.doesNotMatch(JSON.stringify(at('connected')), /Lupa/);
  assert.deepEqual(ids({ query: 'mi agenda de hoy' }), ['google-calendar']);
});

test('una pasarela encendida sin chats no da acceso a nadie', () => {
  const telegram: GatewayStatus = {
    kind: 'telegram', configured: true, enabled: true, dm_only: true, state: 'connected', chats: [],
  };
  const at = (status: GatewayStatus) => situationOf(entry('telegram'), { ...empty, gateways: { telegram: status } }, nameOf);
  assert.match(at(telegram).connections[0].effective[0], /^Ninguno/);
  assert.equal(at({ ...telegram, state: 'error' }).connections[0].usable, false);
  assert.equal(at({ ...telegram, configured: false }).availability, 'available');
});
