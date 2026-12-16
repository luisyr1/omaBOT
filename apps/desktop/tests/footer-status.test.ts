// Línea de estado del pie de la barra lateral (#522), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { footerLabel, footerStatus, type FooterInput } from '../src/lib/footer-status.ts';
import { GatewaySync } from '../src/lib/gateway-sync.ts';

const gw = (kind: string, state: string) => ({ kind, enabled: true, state });

const calm: FooterInput = {
  connection: { state: 'connected', socket: 'omabotd.sock', daemon_version: '0.0.1' },
  daemonVersion: '0.0.1',
  defaultEngine: 'claude',
  attention: [],
  gateways: [],
  gatewaysKnown: true,
  states: ['idle', 'idle'],
  openTasks: 0,
};

const at = (over: Partial<FooterInput>) => footerStatus({ ...calm, ...over });

test('conectando: no es pulsable', () => {
  const s = at({ connection: { state: 'connecting', socket: 'omabotd.sock' } });
  assert.equal(s.text, 'Conectando con omabotd…');
  assert.equal(s.target, null);
  assert.equal(s.tone, 'wait');
});

test('sin conexión: cuenta atrás del reintento', () => {
  const s = at({ connection: { state: 'disconnected', socket: 'omabotd.sock', retry_in_ms: 2_340 } });
  assert.equal(s.text, 'Sin conexión · reintento en 2.3 s');
  assert.equal(s.tone, 'bad');
  assert.equal(s.target, null);
});

test('sin conexión gana a todo lo demás', () => {
  const s = at({
    connection: { state: 'disconnected', socket: 'x', retry_in_ms: 1_000 },
    attention: ['signed_out', 'question'],
    states: ['working'],
  });
  assert.match(s.text, /^Sin conexión/);
});

test('en calma: la versión y el motor solo van en el tooltip', () => {
  const s = at({});
  assert.equal(s.text, 'Conectado · todo en calma');
  assert.equal(s.tone, 'ok');
  assert.equal(s.target, 'settings');
  assert.ok(!s.text.includes('0.0.1'));
  assert.equal(s.title, 'omabotd 0.0.1 · motor por defecto: claude');
});

test('en calma con tareas abiertas lleva a Tareas', () => {
  assert.deepEqual(
    [at({ openTasks: 1 }).text, at({ openTasks: 3 }).text, at({ openTasks: 3 }).target],
    ['Conectado · 1 tarea abierta', 'Conectado · 3 tareas abiertas', 'tasks'],
  );
});

test('un resultado por revisar se anuncia aparte de las abiertas y lleva a Tareas', () => {
  assert.deepEqual(
    [at({ resultsToReview: 1 }).text, at({ resultsToReview: 1, openTasks: 1 }).text,
      at({ resultsToReview: 2, openTasks: 3 }).text, at({ resultsToReview: 1 }).target, at({ resultsToReview: 0 }).target],
    ['Conectado · 1 resultado por revisar', 'Conectado · 1 resultado por revisar · 1 tarea abierta',
      'Conectado · 2 resultados por revisar · 3 tareas abiertas', 'tasks', 'settings'],
  );
});

test('bots trabajando', () => {
  const s = at({ states: ['working', 'thinking', 'idle', 'sleeping'] });
  assert.equal(s.text, '2 bots trabajando');
  assert.equal(s.tone, 'busy');
  assert.equal(s.target, 'tasks');
  assert.equal(at({ states: ['working'] }).text, '1 bot trabajando');
});

test('preguntas y aprobaciones pendientes', () => {
  assert.equal(at({ attention: ['question'] }).text, '1 pregunta pendiente');
  assert.equal(at({ attention: ['question', 'question'] }).text, '2 preguntas pendientes');
  assert.equal(at({ attention: ['approval', 'approval'] }).text, '2 aprobaciones pendientes');
  const both = at({ attention: ['approval', 'question', 'question'] });
  assert.equal(both.text, '3 esperan tu respuesta');
  assert.equal(both.target, 'inbox');
  assert.equal(both.tone, 'warn');
});

test('el resto de la bandeja', () => {
  assert.equal(at({ attention: ['pr_ready'] }).text, '1 cosa te necesita');
  assert.equal(at({ attention: ['pr_ready', 'draft', 'proposal'] }).text, '3 cosas te necesitan');
});

test('avisos que impiden trabajar', () => {
  const signed = at({ attention: ['signed_out'] });
  assert.deepEqual([signed.text, signed.tone, signed.target], ['Motor sin sesión', 'bad', 'inbox']);
  assert.equal(at({ attention: ['signed_out', 'signed_out'] }).text, '2 motores sin sesión');

  const gw = at({ gateways: [{ kind: 'telegram', enabled: true, state: 'error' }] });
  assert.deepEqual([gw.text, gw.target], ['Pasarela Telegram desconectada', 'gateways']);
  const two = at({
    gateways: [
      { kind: 'telegram', enabled: true, state: 'error' },
      { kind: 'slack', enabled: true, state: 'error' },
    ],
  });
  assert.equal(two.text, '2 pasarelas desconectadas');
  // Una pasarela apagada no avisa.
  assert.equal(at({ gateways: [{ kind: 'slack', enabled: false, state: 'error' }] }).text, 'Conectado · todo en calma');

  const disk = at({ attention: ['disk_low'] });
  assert.deepEqual([disk.text, disk.target], ['Poco espacio en disco', 'system']);
});

test('errores por revisar', () => {
  assert.equal(at({ attention: ['bot_error'] }).text, '1 error por revisar');
  assert.equal(at({ attention: ['bot_error', 'task_failed'] }).text, '2 errores por revisar');
});

test('prioridad: gana lo más grave, se nombra lo segundo y el resto se cuenta', () => {
  const s = at({
    attention: ['question', 'pr_ready', 'signed_out'],
    states: ['working'],
    openTasks: 4,
  });
  assert.equal(s.text, 'Motor sin sesión · 1 pregunta pendiente · 2 más');
  assert.equal(s.target, 'inbox');
  assert.equal(
    s.title,
    ['Motor sin sesión', '1 pregunta pendiente', '1 cosa te necesita', '1 bot trabajando', 'omabotd 0.0.1 · motor por defecto: claude'].join('\n'),
  );

  // Preguntas antes que bots trabajando.
  // Lo que antes era «+1» se dice con su nombre y cantidad; sin «+N» suelto.
  const two = at({ attention: ['question', 'question'], states: ['working'] });
  assert.equal(two.text, '2 preguntas pendientes · 1 bot trabajando');
  assert.equal(two.target, 'inbox');
  assert.doesNotMatch(two.text, /\+\d/);
});

test('una sola línea: sin saltos en el texto visible', () => {
  const s = at({ attention: ['signed_out', 'disk_low', 'bot_error', 'question', 'approval', 'pr_ready'], states: ['working'] });
  assert.ok(!s.text.includes('\n'));
});

test('sin la foto de las pasarelas no anuncia calma', () => {
  const s = at({ gatewaysKnown: false });
  assert.equal(s.text, 'Conectado');
  assert.equal(s.title, 'Pasarelas: sin confirmar\nomabotd 0.0.1 · motor por defecto: claude');
  assert.equal(at({ gatewaysKnown: false, openTasks: 2 }).text, 'Conectado · 2 tareas abiertas');
  assert.match(at({ gatewaysKnown: false, attention: ['question'] }).title, /Pasarelas: sin confirmar/);
});

test('arranque con una pasarela ya en error: la foto la trae sin esperar a un evento', () => {
  const sync = new GatewaySync();
  const r = sync.begin();
  // Antes de la foto: nada en vivo, sin confirmar.
  assert.equal(at({ gateways: [], gatewaysKnown: false }).text, 'Conectado');
  const merged = sync.settle(r, {}, [gw('telegram', 'error')]);
  assert.ok(merged);
  const s = at({ gateways: Object.values(merged), gatewaysKnown: true });
  assert.equal(s.text, 'Pasarela Telegram desconectada');
  assert.equal(s.target, 'gateways');
});

test('reconexión: la foto nueva borra el error antiguo', () => {
  const sync = new GatewaySync();
  const before = { telegram: gw('telegram', 'error') };
  const merged = sync.settle(sync.begin(), before, [gw('telegram', 'connected')]);
  assert.ok(merged);
  assert.equal(at({ gateways: Object.values(merged) }).text, 'Conectado · todo en calma');
  // Y una pasarela que ya no existe en la foto desaparece.
  assert.deepEqual(sync.settle(sync.begin(), before, []), {});
});

test('un evento durante la petición gana a la foto', () => {
  const sync = new GatewaySync();
  const r = sync.begin();
  const current = { slack: gw('slack', 'error') };
  sync.live('slack');
  const merged = sync.settle(r, current, [gw('slack', 'connected'), gw('telegram', 'connected')]);
  assert.deepEqual(merged, { slack: gw('slack', 'error'), telegram: gw('telegram', 'connected') });
  // Un evento anterior a la petición no cuenta: manda la foto.
  const sync2 = new GatewaySync();
  sync2.live('slack');
  const r2 = sync2.begin();
  assert.deepEqual(sync2.settle(r2, current, [gw('slack', 'connected')]), { slack: gw('slack', 'connected') });
});

test('una foto vieja (otra petición más nueva o reconexión) se descarta', () => {
  const sync = new GatewaySync();
  const old = sync.begin();
  const fresh = sync.begin();
  assert.equal(sync.settle(old, {}, [gw('telegram', 'error')]), null);
  assert.ok(sync.settle(fresh, {}, []));
  const lost = sync.begin();
  sync.lost();
  assert.equal(sync.settle(lost, {}, []), null);
});

/** Simula el store: `gateways`, `gatewaysLoaded` y la secuencia de conexión. */
function session() {
  const sync = new GatewaySync();
  const st = { gateways: {} as Record<string, ReturnType<typeof gw>>, loaded: false };
  return {
    st,
    event(g: ReturnType<typeof gw>) {
      sync.live(g.kind);
      st.gateways[g.kind] = g;
    },
    disconnect() {
      st.gateways = sync.lost();
      st.loaded = false;
    },
    request() {
      const r = sync.begin();
      return {
        resolve(snapshot: ReturnType<typeof gw>[]) {
          const merged = sync.settle(r, st.gateways, snapshot);
          if (merged) {
            st.gateways = merged;
            st.loaded = true;
          }
        },
        fail() {
          sync.abandon(r);
        },
      };
    },
    footer: () => at({ gateways: Object.values(st.gateways), gatewaysKnown: st.loaded }).text,
  };
}

test('reconexión: el error de la conexión anterior no se anuncia antes de la foto', () => {
  const s = session();
  s.request().resolve([gw('telegram', 'error')]);
  assert.equal(s.footer(), 'Pasarela Telegram desconectada');
  s.disconnect();
  // Telegram se recupera mientras la app está desconectada; al volver, antes de la foto:
  const r = s.request();
  assert.equal(s.footer(), 'Conectado');
  r.resolve([gw('telegram', 'connected')]);
  assert.equal(s.footer(), 'Conectado · todo en calma');
});

test('reconexión con la consulta fallida: sin errores viejos ni calma confirmada', () => {
  const s = session();
  s.request().resolve([gw('telegram', 'error')]);
  s.disconnect();
  s.request().fail();
  assert.equal(s.footer(), 'Conectado');
});

test('reconexión: los eventos de la conexión nueva se conservan, con foto o sin ella', () => {
  const s = session();
  s.request().resolve([gw('slack', 'connected')]);
  s.disconnect();
  const r = s.request();
  s.event(gw('slack', 'error'));
  assert.equal(s.footer(), 'Pasarela Slack desconectada');
  r.fail();
  assert.equal(s.footer(), 'Pasarela Slack desconectada');

  const s2 = session();
  s2.disconnect();
  const r2 = s2.request();
  s2.event(gw('slack', 'error'));
  r2.resolve([gw('slack', 'connected')]);
  assert.equal(s2.footer(), 'Pasarela Slack desconectada');
});

test('etiqueta accesible con el destino', () => {
  assert.equal(footerLabel(at({ attention: ['question'] })), '1 pregunta pendiente: abrir «Te necesita»');
  assert.equal(footerLabel(at({})), 'Conectado · todo en calma: abrir Ajustes');
  assert.equal(footerLabel(at({ connection: { state: 'connecting', socket: '' } })), 'Conectando con omabotd…');
});
