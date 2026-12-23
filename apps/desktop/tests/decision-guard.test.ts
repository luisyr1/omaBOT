import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { DECISION_WAIT_MS, DecisionGuard } from '../src/lib/decision-guard.ts';

const at = (timeStamp: number, clientX = 10, detail = 1) => ({ timeStamp, clientX, clientY: 10, detail });

test('en el mismo sitio se decide una vez por espera; en otro, enseguida', () => {
  const guard = new DecisionGuard();
  assert.equal(guard.repeated(at(1000)), false);
  assert.equal(guard.repeated(at(1200)), true, 'el navegador puede reiniciar el contador');
  assert.equal(guard.repeated(at(1450, 14)), true, 'ni alarga la espera insistir');
  assert.equal(guard.repeated(at(1460, 200)), false, 'otro sitio');
  assert.equal(guard.repeated(at(1700, 400, 2)), true, 'un doble clic no decide dos, esté donde esté');
  const later = new DecisionGuard();
  later.repeated(at(1000));
  assert.equal(later.repeated(at(1000 + DECISION_WAIT_MS)), false);
});

test('si la respuesta tarda, la espera cuenta desde que llega la otra tarjeta', () => {
  const guard = new DecisionGuard();
  guard.repeated(at(1000));
  guard.replaced(3000);
  assert.equal(guard.repeated(at(3200)), true);
  assert.equal(guard.repeated(at(3800)), false);
  guard.reset();
  assert.equal(guard.repeated(at(3810)), false, 'elegir otra tarjeta a propósito empieza de cero');
});

test('con un doble clic lento del sistema, quien pulsa cada segundo y medio decide cada vez', () => {
  const guard = new DecisionGuard();
  // El navegador sigue contando 2, 3, 4… mientras no pase el plazo que tenga el sistema.
  for (let i = 0; i < 5; i++) assert.equal(guard.repeated(at(1000 + i * 1500, 10, i + 1)), false, `clic ${i + 1}`);
});

test('una petición que aparece bajo el puntero quieto espera medio segundo', () => {
  const place = (guard: DecisionGuard) => { guard.point(10, 10, ''); guard.arrived(1000); return guard; };
  assert.equal(place(new DecisionGuard()).repeated(at(1200), 'nueva'), true);
  assert.equal(place(new DecisionGuard()).repeated(at(1500), 'nueva'), false, 'pasado el margen');
  assert.equal(place(new DecisionGuard()).repeated(at(1200, 60), 'nueva'), false, 'ha ido hasta ella');
  const same = new DecisionGuard();
  same.point(10, 10, 'vieja');
  same.arrived(1000);
  assert.equal(same.repeated(at(1200), 'vieja'), false, 'debajo sigue lo mismo: la nueva está en otra parte');
  const two = place(new DecisionGuard());
  two.point(10, 10, 'primera');
  two.arrived(1300);
  assert.equal(two.repeated(at(1600), 'primera'), true, 'dos seguidas no se dan paso');
});

test('con el teclado también hay medio segundo entre decisiones', () => {
  const guard = new DecisionGuard();
  guard.decidedByKey(1000);
  assert.equal(guard.keyTooSoon(1400), true);
  assert.equal(guard.repeated(at(1400, 0, 0)), true, 'Intro en un botón cuenta igual');
  assert.equal(guard.keyTooSoon(1500), false);
  guard.decidedByKey(1000, 'a');
  assert.equal(guard.keyTooSoon(1100, 'a'), false, 'insistir en la misma, tras un fallo, no decide otra');
  assert.equal(guard.keyTooSoon(1100, 'b'), true);
  guard.replaced(3000);
  assert.equal(guard.keyTooSoon(3200), true, 'la siguiente acaba de ocupar su lugar');
  guard.reset();
  assert.equal(guard.keyTooSoon(3210), false, 'moverse a otra a propósito empieza de cero');
});

test('el teclado no pasa por el sitio, pero se recuerda', () => {
  const guard = new DecisionGuard();
  assert.equal(guard.justDecidedByKey(1000), false);
  assert.equal(guard.repeated(at(1000, 0, 0)), false);
  assert.equal(guard.justDecidedByKey(1300), true);
  assert.equal(guard.justDecidedByKey(1600), false);
});

test('las listas de datos (`dl`) solo agrupan términos y valores', () => {
  const dir = new URL('../src/lib/', import.meta.url);
  for (const name of readdirSync(dir).filter((file) => file.endsWith('.svelte'))) {
    for (const [list] of readFileSync(new URL(name, dir), 'utf8').matchAll(/<dl\b[\s\S]*?<\/dl>/g)) {
      const rest = list.replace(/<(dt|dd)\b[\s\S]*?<\/\1>/g, '');
      const others = [...rest.matchAll(/<([a-z]+)\b/g)].map((match) => match[1]).filter((tag) => tag !== 'dl' && tag !== 'div');
      assert.deepEqual(others, [], name);
    }
  }
});
