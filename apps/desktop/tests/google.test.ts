import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  dayLabel, CALENDAR_API_URL, CONSOLE_URL, diagnosis, explain, google, minutesLeft, momentOf, projectNumber, readKey, remaining, whenLabel, type AgendaEvent,
} from '../src/lib/google.ts';
import { setTransport } from '../src/lib/transport.ts';

const ID = '123-prueba.apps.googleusercontent.com';
const SECRET = 'GOCSPX-inventado';
const event = (over: Partial<AgendaEvent>): AgendaEvent => ({
  title: 'Cita', place: null, calendar: 'Personal', all_day: false, from: '10:00', to: '11:00', start_ms: 100, end_ms: 200,
  guests: 0, declined: false, ...over,
});

test('la llave se limpia, se ordena si está cambiada y dice qué le falta', () => {
  const key = { client_id: ID, client_secret: SECRET };
  assert.deepEqual(readKey(` ${ID}\n`, `${SECRET} `), { key });
  assert.deepEqual(readKey(SECRET, ID), { key }, 'cambiados de casilla');
  const wrong = (id: string, secret: string) => readKey(id, secret) as { id?: string; secret?: string };
  assert.match(wrong('', '').id!, /ID de cliente/);
  assert.match(wrong('', '').secret!, /secreto/);
  assert.match(wrong('123-prueba', SECRET).id!, /termina en/);
  assert.match(wrong(`a&b.apps.googleusercontent.com`, SECRET).id!, /termina en/);
  assert.match(wrong(ID, ID).secret!, /es el otro texto/);
  assert.match(wrong(ID, 'con espacio').secret!, /sin espacios/);
  assert.equal(wrong(ID, 'corto').id, undefined);
  // Ningún aviso repite lo pegado.
  assert.doesNotMatch(JSON.stringify([wrong('testigo', 'tes tigo')]), /tes ?tigo/);
});

test('cada motivo tiene título, texto y salida, y uno desconocido no rompe nada', () => {
  for (const problem of ['cancelled', 'timed_out', 'wrong_account', 'bad_key', 'invalid_key', 'scope_missing', 'blocked', 'api_disabled',
    'rate_limited', 'offline', 'unavailable', 'local', 'daemon_offline', 'unknown', 'unfinished', 'unsupported', 'keyring']) {
    const { title, text } = explain(problem);
    assert.ok(title && text, problem);
    assert.doesNotMatch(title + text, /daemon|OAuth|token|undefined|API key/, problem);
  }
  assert.equal(explain('del_futuro').title, explain('unavailable').title);
  assert.match(explain('keyring', 'locked').text, /bloqueado/);
  assert.ok(explain('keyring', 'del_futuro').text);
  assert.match(explain('keyring', 'write_uncertain').text, /No se sabe si el llavero/);
  assert.match(diagnosis('Da permiso', 'keyring', 'locked'), /Paso: Da permiso\nMotivo: keyring \(locked\)$/);
  assert.match(diagnosis('Da permiso', 'vega@ejemplo.test', SECRET), /Motivo: otro$/);
});

test('las horas y los momentos del día', () => {
  assert.equal(whenLabel(event({})), '10:00 – 11:00');
  assert.equal(whenLabel(event({ to: '10:00', end_ms: 100 })), '10:00');
  assert.equal(whenLabel(event({ from: '02:30', to: '02:30', end_ms: 3_600_100 })), '02:30 – 02:30', 'la hora repetida del cambio');
  assert.equal(whenLabel(event({ to: null })), '10:00 · sigue mañana');
  assert.equal(whenLabel(event({ from: null })), 'Hasta las 11:00 · empezó antes');
  assert.match(whenLabel(event({ from: null, to: null })), /empezó antes y sigue mañana/);
  assert.equal(whenLabel(event({ all_day: true, from: null, to: null })), 'Todo el día');
  const day = [event({ all_day: true }), event({}), event({ start_ms: 250, end_ms: 260, declined: true }), event({ start_ms: 300, end_ms: 400 }), event({ start_ms: 500, end_ms: 600 })];
  const at = (now: number) => day.map((one) => momentOf(one, day, now));
  assert.deepEqual(at(150), ['later', 'now', 'later', 'next', 'later'], 'lo rechazado no es lo siguiente');
  assert.deepEqual(at(200), ['later', 'past', 'later', 'next', 'later'], 'al acabar ya ha pasado');
  assert.deepEqual(at(700), ['later', 'past', 'past', 'past', 'past']);
  assert.equal(dayLabel('2026-12-22'), 'martes, 22 de diciembre');
  assert.equal(dayLabel('ayer'), '');
});

test('cuánto falta', () => {
  assert.deepEqual((['intro', 'paste', 'allow'] as const).map(remaining), ['Quedan 6 más', 'Quedan 2 más', 'Es el último']);
  assert.deepEqual([ID, '4821-x_y.apps.googleusercontent.com', 'GOCSPX-1', ''].map(projectNumber), ['', '4821', '', ''], '123 es demasiado corto para un proyecto');
  for (const url of [CONSOLE_URL, CALENDAR_API_URL]) assert.equal(new URL(url).origin, 'https://console.cloud.google.com');
  assert.deepEqual([290, 61, 20].map(minutesLeft), ['Quedan 5 minutos.', 'Queda 1 minuto.', 'Queda menos de un minuto.']);
});

test('un fallo del puente es un motivo cerrado y no arrastra su texto', async (t) => {
  t.after(() => setTransport(null));
  const asked: unknown[] = [];
  let error: unknown = 'offline';
  setTransport({ listen: async () => () => {}, invoke: async (cmd, args) => { asked.push([cmd, args]); throw error; } });
  assert.deepEqual(await google.connect({ client_id: ID, client_secret: SECRET }), { state: 'failed', problem: 'daemon_offline' });
  assert.deepEqual(asked, [['google_account', { req: { type: 'google_connect', key: { client_id: ID, client_secret: SECRET } } }]]);
  for (const [reason, problem] of [['unsupported', 'unsupported'], ['unknown', 'unknown'], [`${SECRET} no vale`, 'unknown'], [new Error(SECRET), 'unknown']]) {
    error = reason;
    assert.deepEqual(await google.status(), { state: 'failed', problem });
  }
});
