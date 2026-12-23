import assert from 'node:assert/strict';
import test from 'node:test';
import { keepsFollowing } from '../src/lib/chat-follow.ts';
import { countBelow, dayLabel, followsChatEnd, plainExcerpt, rowRhythm, settledText } from '../src/lib/chat-layout.ts';
import { suggestionsFor } from '../src/lib/chat-suggestions.ts';

const NOON = new Date(2026, 2, 10, 12).getTime();
const MIN = 60_000;
const msg = (key: string, bot_id: string | null, at: number, extra = {}) => ({ key, message: { bot_id, created_at_ms: at, ...extra } });

test('los mensajes seguidos se juntan; el tiempo, otra voz, una respuesta o un aviso los separan', () => {
  const rows = [
    msg('a', 'coordi', NOON), msg('b', 'coordi', NOON + MIN), msg('c', 'coordi', NOON + 10 * MIN),
    msg('d', null, NOON + 11 * MIN), msg('e', null, NOON + 11 * MIN, { system: true }), msg('f', null, NOON + 12 * MIN),
    msg('g', null, NOON + 12 * MIN, { in_reply_to: 'a' }),
    { key: 'dispatch:1', dispatch: { started_at_ms: NOON + 13 * MIN } },
  ];
  assert.deepEqual(rowRhythm(rows).map((r) => r.joined), [false, true, false, false, false, false, false, false]);
  assert.deepEqual(rowRhythm(rows).map((r) => r.followed), [true, false, false, false, false, false, false, false]);
});

test('cada día abre una vez y corta el grupo', () => {
  const midnight = new Date(2026, 2, 11).getTime();
  const rhythm = rowRhythm([msg('a', 'x', midnight - MIN), msg('b', 'x', midnight + MIN), msg('c', 'x', midnight + 2 * MIN)]);
  assert.deepEqual(rhythm.map((r) => r.newDay), [true, true, false]);
  assert.deepEqual(rhythm.map((r) => r.joined), [false, false, true]);
  assert.equal(dayLabel(NOON, NOON), 'Hoy');
  assert.equal(dayLabel(NOON - 86_400_000, NOON), 'Ayer');
  assert.equal(dayLabel(new Date(2026, 2, 2, 9).getTime(), NOON), 'Lunes, 2 de marzo');
  assert.match(dayLabel(new Date(2025, 2, 2, 9).getTime(), NOON), /2025$/);
});

test('el recuento de abajo no incluye lo que escribe la persona', () => {
  const rows = [msg('a', 'x', 1), msg('b', null, 2), msg('c', 'x', 3), msg('d', null, 4, { system: true })];
  assert.equal(countBelow(rows, 'a'), 2);
  assert.equal(countBelow(rows, 'd'), 0);
  assert.equal(countBelow(rows, null), 0);
  assert.equal(countBelow(rows, 'ya-no-está'), 0);
});

test('solo la persona, subiendo, deja de seguir el final', () => {
  assert.equal(keepsFollowing(true, 100, 100, false), true, 'crece el contenido');
  assert.equal(keepsFollowing(true, 40, 100, false), false, 'sube a leer');
  for (const step of [1, 20, 40]) assert.equal(keepsFollowing(true, 800 - step, 800, followsChatEnd(800 - step, 200, 1000)), step === 1, `subir ${step} px`);
  assert.equal(keepsFollowing(true, 798, 799, followsChatEnd(798, 200, 1000)), false, 'de píxel en píxel también se sube');
  assert.equal(followsChatEnd(799.4, 200, 1000), true, 'con redondeo');
  assert.equal(keepsFollowing(false, 100, 100, false), false);
  assert.equal(keepsFollowing(false, 900, 100, true), true, 'vuelve abajo');
});

test('una pregunta resuelta cuenta lo respondido, nunca un secreto', () => {
  const ask = { question: '¿Seguimos?', approval: {}, options: ['Permitir', 'Denegar'], on_expiry: 'Denegar' };
  assert.equal(settledText(ask, 'No, para').tone, 'done', 'un texto libre no se interpreta');
  assert.equal(settledText(ask, 'permitir').tone, 'done');
  assert.deepEqual(settledText(ask, 'Permitir'), { what: '¿Seguimos?', result: 'Respondiste «Permitir»', tone: 'yes' });
  assert.equal(settledText(ask, 'Denegar').tone, 'no');
  assert.deepEqual(settledText(ask, undefined), { what: '¿Seguimos?', result: 'Resuelta', tone: 'done' });
  assert.doesNotMatch(JSON.stringify(settledText({ question: 'Clave', secret: { name: 'X' } }, 'valor-secreto')), /valor-secreto/);
});

test('el extracto de una respuesta no enseña marcas de Markdown', () => {
  assert.equal(plainExcerpt('## Título\nUn **dato** en `código`'), 'Título Un dato en código');
});

test('cada oficio propone sus frases; sin plantilla, las generales', () => {
  assert.equal(suggestionsFor(true, 'writer')[0], 'Explícame omaBOT con un ejemplo');
  assert.notDeepEqual(suggestionsFor(false, 'writer'), suggestionsFor(false, undefined));
  assert.equal(suggestionsFor(false, 'desconocida')[0], 'Preséntate en una frase');
});
