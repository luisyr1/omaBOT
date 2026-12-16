// «Reintentar» el primer turno de Coordi que terminó sin respuesta (#360): sale una vez, se
// anuncia y la vista no lo vuelve a ofrecer. `npm run test:unit`.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { newTurnFailure, requestTurnRetry, retryOffered, turnFailureAnnouncement, type TurnRetry } from '../src/lib/turn-retry.ts';

const chat = readFileSync(new URL('../src/lib/Chat.svelte', import.meta.url), 'utf8');
const store = readFileSync(new URL('../src/lib/store.svelte.ts', import.meta.url), 'utf8');

test('Intro dos veces en «Reintentar» pide un solo turno nuevo', async () => {
  const retries: Record<string, TurnRetry> = {};
  const sent: string[] = [];
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  const send = async (id: string) => {
    sent.push(id);
    await held;
    return { reply_id: 'turno-2' };
  };
  const first = requestTurnRetry(retries, 'aviso-1', send);
  assert.equal(retries['aviso-1'], 'sending');
  assert.equal(await requestTurnRetry(retries, 'aviso-1', send), null, 'el segundo Intro en vuelo vuelve a pedirlo');
  release();
  assert.deepEqual(await first, { reply_id: 'turno-2' });
  assert.equal(retries['aviso-1'], 'done');
  assert.equal(await requestTurnRetry(retries, 'aviso-1', send), null, 'aceptado, se puede reintentar otra vez el mismo aviso');
  assert.deepEqual(sent, ['aviso-1']);
});

test('si la petición falla, el aviso sigue reintentable', async () => {
  const retries: Record<string, TurnRetry> = {};
  await assert.rejects(requestTurnRetry(retries, 'aviso-1', async () => { throw new Error('Sin conexión con el daemon'); }), /Sin conexión/);
  assert.equal(retries['aviso-1'], undefined);
  assert.equal(retryOffered(true, retries['aviso-1']), true);
  assert.deepEqual(await requestTurnRetry(retries, 'aviso-1', async (id) => id), 'aviso-1');
});

test('«Reintentar» se ofrece hasta que se acepta', () => {
  assert.equal(retryOffered(true, undefined), true);
  assert.equal(retryOffered(true, 'sending'), true, 'en vuelo desaparecería con el foco dentro');
  assert.equal(retryOffered(true, 'done'), false);
  assert.equal(retryOffered(false, undefined), false);
  assert.equal(retryOffered(undefined, undefined), false);
});

test('el anuncio dice quién falló, por qué y qué hacer', () => {
  assert.equal(turnFailureAnnouncement('El turno de Coordi terminó sin respuesta: el motor no respondió'),
    'El turno de Coordi terminó sin respuesta: el motor no respondió. Pulsa «Reintentar» para volver a intentarlo.');
  assert.equal(turnFailureAnnouncement('El turno de Coordi terminó sin respuesta: se agotó el tiempo.\n\ndetalle'),
    'El turno de Coordi terminó sin respuesta: se agotó el tiempo. Pulsa «Reintentar» para volver a intentarlo.');
});

test('al reconectar se anuncia el aviso que solo trajo el historial', () => {
  const prompt = { id: 'encargo' };
  const notice = { id: 'turno-1', retryable: true };
  assert.equal(newTurnFailure([prompt, notice], new Set(['encargo'])), notice);
  assert.equal(newTurnFailure([prompt, notice], new Set(['encargo', 'turno-1'])), undefined, 'ya lo tenía: se anunció con su evento');
  assert.equal(newTurnFailure([prompt, notice], new Set()), undefined, 'la primera carga anuncia fallos antiguos');
  const later = { id: 'turno-2', retryable: true };
  assert.equal(newTurnFailure([prompt, notice, later], new Set(['encargo'])), later);
});

test('el chat usa la guarda y anuncia en una región viva que ya existe', () => {
  assert.doesNotMatch(chat, /onclick=\{\(\) => store\.retryTurn\(/, 'un «Reintentar» llama al daemon sin guarda');
  assert.equal(chat.match(/retryOffered\(m\.retryable, store\.turnRetries\[m\.id\]\)/g)?.length, 2,
    'los dos «Reintentar» (aviso y burbuja) no se ocultan tras reintentar');
  const live = /<div class="sr" role="status" aria-live="polite" aria-atomic="true" data-turn-failure>([\s\S]*?)<\/div>/.exec(chat);
  assert.ok(live, 'falta la región viva del turno sin respuesta');
  assert.doesNotMatch(chat.slice(Math.max(0, live.index - 200), live.index), /\{#if store\.turnFailure/, 'la región viva nace con el texto');
  assert.match(live[1], /store\.turnFailure\.text/);
  // En vuelo, el botón no se desactiva por el reintento: perdería el foco.
  const button = /\{#snippet retryButton\(id: string\)\}([\s\S]*?)\{\/snippet\}/.exec(chat)?.[1] ?? '';
  assert.match(button, /aria-disabled=\{sending/);
  assert.doesNotMatch(button, /\sdisabled=\{[^}]*sending/);
  // Aceptado, el botón desaparece: el foco vuelve al campo, no a la página.
  const handler = /async function retryTurn\(id: string\) \{([\s\S]*?)\n  \}/.exec(chat)?.[1] ?? '';
  assert.match(handler, /document\.activeElement === document\.body\) input\?\.focus\(\)/);
  // El aviso se anuncia aunque llegue con el id de la burbuja que falló.
  const created = /case 'message_created': \{([\s\S]*?)break;/.exec(store)?.[1] ?? '';
  assert.ok(created.indexOf('#announceTurnFailure') >= 0 && created.indexOf('#announceTurnFailure') < created.indexOf('if (!list.some'),
    'el aviso de una respuesta que ya tenía burbuja no se anuncia');
});
