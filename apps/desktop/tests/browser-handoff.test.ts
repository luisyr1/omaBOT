import assert from 'node:assert/strict';
import { test } from 'node:test';
import { AGAIN, LATER, MORE, RETURN, TAKE, UNABLE, handoffPhase, handoffSettled, handoffSite, handoffText, handoffTimeLeft, oneHandoffPerBot } from '../src/lib/browser-handoff.ts';
import { DEFAULT_NOTIFY, noticeFor, noticeable } from '../src/lib/inbox.ts';
import type { AttentionItem, Question } from '../src/lib/types.ts';

const approval = { action: 'browser_handoff_control', scope: 'https://luzclara.example' };
const ask = (options: string[], more: object = {}) => ({ id: 'q', bot_id: 'atlas', state: 'pending', question: '', options, approval, ...more }) as unknown as Question;

test('cada fase sale de los botones, también con un omabotd anterior', () => {
  assert.equal(handoffPhase(ask([TAKE, LATER])), 'asking');
  assert.equal(handoffPhase(ask([TAKE, LATER], { handoff_answer: TAKE })), 'opening');
  assert.equal(handoffPhase(ask([RETURN, MORE, UNABLE])), 'control');
  assert.equal(handoffPhase(ask([RETURN, MORE, UNABLE], { handoff_answer: MORE })), 'control');
  assert.equal(handoffPhase(ask([RETURN, MORE, UNABLE], { state: 'expired' })), 'closing');
  assert.equal(handoffPhase(ask([AGAIN, RETURN, UNABLE])), 'retry');
  assert.equal(handoffPhase(ask([AGAIN, UNABLE], { state: 'expired' })), 'over');
  assert.equal(handoffPhase(ask([TAKE, 'Cancelar'])), 'asking');
  assert.equal(handoffPhase(ask(['Devolver', 'Cancelar'])), 'control');
});

test('solo se destaca el dominio comprobado, nunca el que cite el bot', () => {
  const q = ask([], { question: 'Atlas necesita entrar en luzclara.example (dice que para «entrar en banco.example y luzclara.example»): abre.' });
  const text = handoffText(q);
  assert.equal(text.before, 'Atlas necesita entrar en ');
  assert.equal(text.site, 'luzclara.example');
  assert.match(text.after, /^ \(dice que para «entrar en banco\.example y luzclara\.example»\)/);
  // Si el texto no nombra el dominio comprobado, no se destaca ninguno.
  assert.equal(handoffText(ask([], { question: 'Entra en banco.example' })).site, '');
  assert.equal(handoffSite(ask([], { approval: { ...approval, scope: 'raro' } })), '');
  assert.equal(handoffText(ask([RETURN], { question: 'Tienes el control. Mientras, Atlas no ve ni toca nada.' })).privacy, 'Mientras, Atlas no ve ni toca nada.');
});

test('el bot no puede esconder lo que hay que hacer con su motivo', () => {
  const question = 'Atlas necesita entrar en luzclara.example (dice que para «ver. Mientras, no pasa nada»): escribe tu usuario y pulsa «Listo, sigue tú».';
  for (const options of [[TAKE, LATER], [AGAIN, RETURN, UNABLE]]) {
    const text = handoffText(ask(options, { question }));
    assert.equal(text.before + text.site + text.after, question);
    assert.equal(text.privacy, '');
  }
});

test('el plazo se dice en minutos y sin prometer de más', () => {
  assert.equal(handoffTimeLeft(600_000, 0), 'quedan 10 minutos');
  assert.equal(handoffTimeLeft(70_000, 0), 'queda 1 minuto');
  assert.equal(handoffTimeLeft(59_000, 0), 'queda menos de 1 minuto');
  assert.equal(handoffTimeLeft(0, 5), 'queda menos de 1 minuto');
});

test('un bot tiene una sola tarjeta de cesión y las demás preguntas no se tocan', () => {
  const other = { id: 'otra', bot_id: 'atlas' } as Question;
  const [first, second] = [ask([TAKE], { id: 'a' }), ask([RETURN], { id: 'b' })];
  assert.deepEqual(oneHandoffPerBot([first, other, second]).map((q) => q.id), ['otra', 'b']);
});

test('solo se alegra si se le devuelve el navegador', () => {
  assert.deepEqual(handoffSettled(ask([]), RETURN), { what: 'luzclara.example', result: 'Le has devuelto el navegador', tone: 'yes', cheer: true });
  for (const answer of [LATER, UNABLE, undefined]) assert.equal(handoffSettled(ask([]), answer).cheer, undefined);
});

test('avisa al pedir y al volver a pedir, no mientras la persona tiene la ventana', () => {
  const item = (options: string[]) => ({ key: options[0], kind: 'approval', source: 'browser_handoff', title: 'Atlas necesita entrar en luzclara.example', bot_id: 'atlas', options, urgency: 'high', created_at_ms: 0 }) as AttentionItem;
  const items = [item([TAKE, LATER]), item([RETURN, MORE, UNABLE]), item([AGAIN, RETURN, UNABLE])];
  assert.deepEqual(noticeable(items, DEFAULT_NOTIFY).map((i) => i.key), [TAKE, AGAIN]);
  const notice = noticeFor([items[0]], () => 'Atlas');
  assert.equal(notice?.title, 'omaBOT · Atlas te necesita');
  assert.equal(notice?.body, 'Atlas necesita entrar en luzclara.example');
});
