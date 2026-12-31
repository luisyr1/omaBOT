// Aviso de escritorio cuando un bot termina su turno (#1685), sin interfaz.
// `node --test --import ./tests/open-handles.ts tests/bot-done-notice.test.ts`

import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  BOT_DONE_KIND,
  DEFAULT_NOTIFY,
  NOTIFY_KINDS,
  NoticeLimiter,
  ROUTINE_MESSAGE_KIND,
  TurnOrigins,
  doneNoticeFor,
  finishedNoticeable,
  routineNoticeFor,
  routineNoticeable,
  type DoneItem,
  type RoutineRunLike,
} from '../src/lib/inbox.ts';

const done = (botId: string, channelId?: string): DoneItem => ({ key: `bot-done:${botId}`, botId, channelId });
const names = (id: string) => ({ a: 'Atlas', b: 'Pixel' })[id] ?? 'Un bot';

test('el aviso de fin de bot aparece en los ajustes de avisos, activo por defecto', () => {
  assert.ok(NOTIFY_KINDS.some((k) => k.kind === BOT_DONE_KIND));
  assert.equal(DEFAULT_NOTIFY.off.includes(BOT_DONE_KIND), false);
});

test('avisa cuando la ventana está detrás aunque esté visible', () => {
  // Con la ventana detrás, `focused` es falso: debe avisar.
  assert.equal(finishedNoticeable(DEFAULT_NOTIFY, false), true);
  // Con la ventana enfocada, la persona ya lo ve en el chat: no avisa.
  assert.equal(finishedNoticeable(DEFAULT_NOTIFY, true), false);
});

test('respeta los ajustes de avisos: apagados del todo o solo este tipo', () => {
  assert.equal(finishedNoticeable({ enabled: false, off: [] }, false), false);
  assert.equal(finishedNoticeable({ enabled: true, off: [BOT_DONE_KIND] }, false), false);
  assert.equal(finishedNoticeable({ enabled: true, off: ['approval'] }, false), true);
});

test('el texto nombra al bot y el canal; varios bots se resumen en uno', () => {
  const one = doneNoticeFor([done('a', 'equipo')], names);
  assert.equal(one?.title, 'omaBOT · Atlas ha terminado');
  assert.equal(one?.channelId, 'equipo');
  assert.equal(one?.urgency, 'normal');

  const many = doneNoticeFor([done('a', 'equipo'), done('b', 'equipo')], names);
  assert.equal(many?.title, 'omaBOT · 2 bots han terminado');
  assert.equal(many?.body, 'Atlas, Pixel');
  assert.equal(many?.channelId, 'equipo');

  assert.equal(doneNoticeFor([done('a'), done('b', 'otro')], names)?.channelId, undefined);
  assert.equal(doneNoticeFor([], names), null);
});

// Entradas de la línea de tiempo como llegan: el mensaje que abre el turno trae su origen.
const opened = (turn: string, origin: string, bot = 'a') => ({ kind: 'message', turn_id: turn, bot_id: bot, origin });
const state = (turn: string, state: string, bot = 'a') => ({ kind: 'state', turn_id: turn, bot_id: bot, state });

test('un turno iniciado por la persona avisa al terminar, una sola vez', () => {
  const origins = new TurnOrigins();
  assert.equal(origins.note(opened('t1', 'person')), undefined);
  assert.equal(origins.note(state('t1', 'working')), undefined);
  assert.equal(origins.note(state('t1', 'idle')), 'a');
  // Un segundo «reposo» del mismo turno ya no cuenta: el origen se olvidó al cerrarlo.
  assert.equal(origins.note(state('t1', 'idle')), undefined);
});

test('los turnos internos o sin origen conocido no avisan', () => {
  const origins = new TurnOrigins();
  for (const origin of ['bot', 'routine', 'round', 'event', 'api', 'resume', 'system']) {
    const turn = `t-${origin}`;
    origins.note(opened(turn, origin));
    assert.equal(origins.note(state(turn, 'idle')), undefined, origin);
  }
  // Sin la entrada que abre el turno (p. ej. anterior a la suscripción): tampoco.
  assert.equal(origins.note(state('huerfano', 'idle')), undefined);
  // Un turno de persona que se queda a medias y otro de bot no se mezclan.
  origins.note(opened('p', 'person', 'b'));
  origins.note(opened('q', 'bot', 'c'));
  assert.equal(origins.note(state('q', 'idle', 'c')), undefined);
  assert.equal(origins.note(state('p', 'idle', 'b')), 'b');
});

test('los avisos de fin de bot pasan por el mismo límite de avisos (uno cada 15 s)', () => {
  const sent: string[][] = [];
  let now = 0;
  const lim = new NoticeLimiter<DoneItem>((items) => sent.push(items.map((i) => i.key)), 15_000, () => now);
  lim.push([done('a')]);
  now = 1_000;
  lim.push([done('b')]);
  assert.deepEqual(sent, [['bot-done:a']]);
  lim.flush();
  assert.deepEqual(sent, [['bot-done:a'], ['bot-done:b']]);
});

// Flujo completo como lo recorre el store: entradas de la línea de tiempo → origen del turno →
// ajustes y foco → aviso. Con la ventana detrás (no enfocada) debe emitirse.
const emitted = (entries: { kind: string; turn_id?: string; bot_id?: string; origin?: string; state?: string }[], focused: boolean) => {
  const origins = new TurnOrigins();
  const out: string[] = [];
  for (const entry of entries) {
    const bot = origins.note(entry);
    if (bot && finishedNoticeable(DEFAULT_NOTIFY, focused)) {
      out.push(doneNoticeFor([done(bot)], names)?.title ?? '');
    }
  }
  return out;
};

test('el flujo emite el aviso con la ventana detrás solo para turnos de la persona', () => {
  const person = [opened('h1', 'person'), state('h1', 'working'), state('h1', 'idle')];
  assert.deepEqual(emitted(person, false), ['omaBOT · Atlas ha terminado']);
  // Con la ventana enfocada, el mismo turno de persona no avisa.
  assert.deepEqual(emitted(person, true), []);

  // Encargos entre bots, rutinas, rondas, forja, API, reanudación y daemon no avisan, ni detrás.
  const internal = ['bot', 'routine', 'round', 'event', 'api', 'resume', 'system'].flatMap((origin) => [
    opened(`i-${origin}`, origin), state(`i-${origin}`, 'working'), state(`i-${origin}`, 'idle'),
  ]);
  assert.deepEqual(emitted(internal, false), []);
});

// Mensajes programados (#1772): una rutina con horario es un aviso que la persona pidió.
const run = (over: Partial<RoutineRunLike> = {}): RoutineRunLike => ({ id: 'r1', bot_id: 'a', reason: 'schedule', status: 'ok', report: 'Bebe agua', ...over });

test('un mensaje programado avisa, salvo con su chat delante o apagado en los ajustes', () => {
  assert.ok(NOTIFY_KINDS.some((k) => k.kind === ROUTINE_MESSAGE_KIND));
  assert.equal(routineNoticeable(run(), DEFAULT_NOTIFY, false), true);
  assert.equal(routineNoticeable(run({ reason: 'catch_up' }), DEFAULT_NOTIFY, false), true);
  assert.equal(routineNoticeable(run(), DEFAULT_NOTIFY, true), false);
  assert.equal(routineNoticeable(run(), { enabled: false, off: [] }, false), false);
  assert.equal(routineNoticeable(run(), { enabled: true, off: [ROUTINE_MESSAGE_KIND] }, false), false);
});

test('una rutina en marcha, sin novedades, fallida, a mano o por un suceso no avisa', () => {
  for (const status of ['running', 'silent', 'failed', 'cancelled', 'skipped_missed'])
    assert.equal(routineNoticeable(run({ status }), DEFAULT_NOTIFY, false), false, status);
  for (const reason of ['event', 'deadline', 'manual', undefined])
    assert.equal(routineNoticeable(run({ reason }), DEFAULT_NOTIFY, false), false, String(reason));
  assert.equal(routineNoticeable(run({ report: ' \n' }), DEFAULT_NOTIFY, false), false);
});

test('el aviso programado dice lo que escribió el bot, sin marcas; varios se resumen', () => {
  const item = (botId: string, text: string, channelId?: string) => ({ ...done(botId, channelId), text, run: run() });
  const one = routineNoticeFor([item('a', '## Hora de **beber**\n- Un vaso de `agua`', 'c1')], names);
  assert.deepEqual([one?.title, one?.body, one?.channelId], ['omaBOT · Atlas', 'Hora de beber Un vaso de agua', 'c1']);
  const many = routineNoticeFor([item('a', 'x', 'c1'), item('b', 'y', 'c2')], names);
  assert.deepEqual([many?.title, many?.body, many?.channelId], ['omaBOT · 2 mensajes programados', 'Atlas, Pixel', undefined]);
  assert.equal(routineNoticeFor([], names), null);
});
