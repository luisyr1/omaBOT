import assert from 'node:assert/strict';
import test from 'node:test';
import { awaitsName, cleanName, MAX_NAME, nameIdeas, nameProblem, NAME_IDEAS } from '../src/lib/bot-name.ts';
import { mentionParts, mentionQuery } from '../src/lib/chat-layout.ts';
import { coordinatorEngine } from '../src/lib/onboarding.ts';
import { fuzzyScore } from '../src/lib/palette.ts';
import { findBot } from '../src/lib/quick.ts';
import type { Bot, Status } from '../src/lib/types.ts';

const bot = (id: string, name: string) => ({ id, name, engine: 'default', is_front: true, capabilities: ['coordination'] }) as Bot;

test('el nombre se limpia y se valida como lo hace el daemon', () => {
  assert.equal(cleanName('  @Doña   Bruma 🦊 '), 'Doña Bruma 🦊');
  assert.equal(cleanName('@@Ana'), 'Ana');
  assert.equal(cleanName('@ @ Ana'), 'Ana');
  assert.equal(cleanName('Ñandú'), 'Ñandú', 'se guarda compuesto, para que las menciones casen');
  for (const good of ['Bruma', 'Doña Bruma', '🦊', '🇪🇸', '7', 'Ñ', '🦊'.repeat(MAX_NAME)]) assert.equal(nameProblem(good), '', good);
  assert.match(nameProblem('🦊'.repeat(MAX_NAME + 1)), /41 caracteres y caben 40/);
  assert.match(nameProblem('   '), /Escribe un nombre/);
  assert.match(nameProblem('​'), /al menos una letra/);
  assert.match(nameProblem('Todos'), /llamar a todo el equipo/);
  assert.match(nameProblem('bruma', [bot('b', 'Bruma')]), /Ya hay un bot que se llama Bruma/);
});

test('las ideas son nombres válidos, distintos y nuevos cada vez', () => {
  assert.equal(new Set(NAME_IDEAS).size, NAME_IDEAS.length);
  for (const idea of NAME_IDEAS) { assert.equal(nameProblem(idea), ''); assert.ok(idea.length <= 10, idea); }
  const first = nameIdeas(4);
  assert.equal(new Set([...first, ...nameIdeas(4, first)]).size, 8);
});

test('solo espera nombre el bot de serie en su primer arranque', () => {
  const status = { onboarding_bot_id: 'a' } as Status;
  assert.equal(awaitsName(bot('a', 'Coordi'), status), true);
  assert.equal(awaitsName(bot('a', 'Bruma'), status), false);
  assert.equal(awaitsName(bot('a', 'Coordi'), {} as Status), false, 'quien ya tenía un Coordi lo conserva');
});

test('al guardar solo cambian el motor y el nombre', () => {
  const before = { ...bot('a', 'Coordi'), workdir: '/ejemplo', template: 'coordinator' } as Bot;
  assert.deepEqual(coordinatorEngine(before, 'claude', undefined, undefined, 'Doña Bruma'),
    { ...coordinatorEngine(before, 'claude'), name: 'Doña Bruma' });
});

test('menciones, búsqueda y enlaces funcionan con tildes, espacios y emoji', () => {
  const names = ['Doña Bruma 🦊', '🦊', 'Ñandú'];
  for (const name of names) {
    assert.deepEqual(mentionParts(`Hola, @${name}, mira`, names).filter((part) => part.mention).map((part) => part.text), [`@${name}`]);
    assert.ok(fuzzyScore(name, name) !== null);
    assert.equal(findBot(names.map((each, i) => bot(String(i), each)), name)?.name, name);
  }
  assert.deepEqual(mentionQuery('Oye @doña br', names), { start: 4, query: 'doña br' });
  assert.deepEqual(mentionQuery('@Dona Bruma 🦊', names), { start: 0, query: 'Dona Bruma 🦊' });
  assert.deepEqual(mentionQuery('@🦊', names), { start: 0, query: '🦊' });
  assert.deepEqual(mentionQuery('@', names), { start: 0, query: '' });
  for (const none of ['@🦊 ', '@Doña Bruma 🦊 hola', 'correo@Doña Br', 'hola']) assert.equal(mentionQuery(none, names), null, none);
});
