// Chat rápido y enlaces omabot:// (#94), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { channelFor, findBot, findChannel, findTask, messageToSend, promptTarget, pendingSecretAsks, quickTargets, updateSecretAsks } from '../src/lib/quick.ts';
import type { Bot, Channel, Question, Task } from '../src/lib/types.ts';

const bot = (id: string, name: string, extra: Partial<Bot> = {}): Bot => ({
  id,
  name,
  engine: 'fake',
  mascot_seed: 1,
  created_at_ms: 0,
  ...extra,
});
const task = (id: string): Task => ({ id, title: id, state: 'pending', created_at_ms: 0, updated_at_ms: 0 });
const chan = (id: string, name: string, extra: Partial<Channel> = {}): Channel => ({ id, name, created_at_ms: 0, ...extra });

const coordi = bot('c0ffee00-0000', 'Coordi', { is_front: true, channel_id: 'ch-coordi' });
const lupe = bot('a1b2c3d4-0001', 'Lupe', { channel_id: 'ch-lupe' });
const pena = bot('a1b2ffff-0002', 'Peña', { channel_id: 'ch-pena' });
const bots = [coordi, lupe, pena];

test('findBot: id, nombre sin tildes y prefijo único', () => {
  assert.equal(findBot(bots, 'a1b2c3d4-0001'), lupe);
  assert.equal(findBot(bots, 'lupe'), lupe);
  assert.equal(findBot(bots, 'PENA'), pena);
  assert.equal(findBot(bots, 'a1b2c3'), lupe);
  // Prefijo ambiguo o demasiado corto: nada.
  assert.equal(findBot(bots, 'a1b2'), undefined);
  assert.equal(findBot(bots, 'c0f'), undefined);
  assert.equal(findBot(bots, ''), undefined);
  assert.equal(findBot(bots, null), undefined);
  assert.equal(findBot(bots, 'nadie'), undefined);
});

test('findTask: id completo o corto (desde 4)', () => {
  const tasks = [task('3f2a9c1e-aaaa'), task('3f2b0000-bbbb')];
  assert.equal(findTask(tasks, '3f2a9c1e-aaaa'), tasks[0]);
  assert.equal(findTask(tasks, '3f2a'), tasks[0]);
  assert.equal(findTask(tasks, '3f2'), undefined);
  assert.equal(findTask(tasks, 'zzzz'), undefined);
});

test('quickTargets: el principal y luego el último bot, sin repetir', () => {
  assert.deepEqual(quickTargets(bots, null), [coordi]);
  assert.deepEqual(quickTargets(bots, lupe.id), [coordi, lupe]);
  assert.deepEqual(quickTargets(bots, coordi.id), [coordi]);
  assert.deepEqual(quickTargets(bots, 'retirado'), [coordi]);
  // Sin principal, el primero que haya.
  assert.deepEqual(quickTargets([lupe, pena], null), [lupe]);
  assert.deepEqual(quickTargets([], null), []);
});

test('channelFor: el principal habla en #general; el resto, en su directo', () => {
  const channels = [chan('ch-general', 'general'), chan('ch-lupe', 'lupe', { bot_id: lupe.id })];
  assert.equal(channelFor(coordi, channels)?.id, 'ch-general');
  assert.equal(channelFor(lupe, channels)?.id, 'ch-lupe');
  assert.equal(channelFor(pena, channels), undefined);
  assert.equal(channelFor(undefined, channels), undefined);
});

test('peticiones de secreto: solo las pendientes, y se van al responderlas (#340)', () => {
  const q = (id: string, extra: Partial<Question> = {}): Question => ({
    id,
    bot_id: 'b1',
    question: id,
    urgency: 'normal',
    state: 'pending',
    created_at_ms: Number(id.slice(1)),
    ...extra,
  });
  const ask = { name: 'NOTION_TOKEN', purpose: 'leer tus lecturas' };
  const list = pendingSecretAsks([q('q2', { secret: ask }), q('q1', { secret: ask }), q('q3'), q('q4', { secret: ask, state: 'answered' })]);
  assert.deepEqual(
    list.map((x) => x.id),
    ['q1', 'q2'],
  );
  assert.deepEqual(
    updateSecretAsks(list, q('q1', { secret: ask, state: 'answered' })).map((x) => x.id),
    ['q2'],
  );
  assert.deepEqual(
    updateSecretAsks(list, q('q5', { secret: ask })).map((x) => x.id),
    ['q1', 'q2', 'q5'],
  );
  // Las preguntas con formulario (#380) también llevan a la app.
  const form = { prompt: '¿Qué colores?', fields: [{ id: 'c', label: 'Colores', kind: 'multi' as const, options: ['a', 'b'] }] };
  assert.deepEqual(
    updateSecretAsks(list, q('q6', { form })).map((x) => x.id),
    ['q1', 'q2', 'q6'],
  );
});


test('un enlace a chat resuelve el canal por id exacto o nombre, sin caer en general', () => {
  const channels = [chan('general-id', 'general'), chan('equipo-id', 'equipo')];
  assert.equal(findChannel(channels, 'equipo-id'), channels[1]);
  assert.equal(findChannel(channels, 'equipo'), channels[1]);
  assert.equal(findChannel(channels, 'equ'), undefined);
});

test('el prompt externo no entra en el envío normal ni cambia el borrador al descartarlo', () => {
  const prompt = { text: ' Texto externo ', bot: 'lupe' };
  const draft = 'Borrador sin enviar';
  assert.equal(messageToSend(draft, prompt), '');
  assert.equal(messageToSend(draft, prompt, prompt), 'Texto externo');
  assert.equal(messageToSend(draft, null, prompt), '');
  assert.equal(messageToSend(draft, { ...prompt, text: 'Enlace distinto' }, prompt), '');
  assert.equal(messageToSend(draft, null), draft);
});

test('la confirmación no sustituye un destinatario desconocido por el bot principal', () => {
  const channels = [chan('ch-general', 'general'), chan('ch-lupe', 'lupe')];
  assert.equal(promptTarget({ text: 'a', bot: 'lupe' }, bots, channels, coordi).channel, channels[1]);
  assert.equal(promptTarget({ text: 'a' }, bots, channels, coordi).channel, channels[0]);
  assert.equal(promptTarget({ text: 'a', bot: 'ausente' }, bots, channels, coordi).channel, undefined);
});
