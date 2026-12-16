import assert from 'node:assert/strict';
import test from 'node:test';
import { afterStartupFrame, decodeStartup } from '../src/lib/startup.ts';

test('la caché solo acepta el formato y los recuentos acotados del esqueleto', () => {
  assert.deepEqual(decodeStartup('{"v":1,"bots":4,"channels":2,"secret":"no copies"}'),
    { v: 1, bots: 4, channels: 2 });
  for (const raw of [null, 'no es JSON', 'null', '{"v":2,"bots":4,"channels":2}',
    '{"v":1,"bots":99,"channels":2}', '{"v":1,"bots":-1,"channels":2}', '{"v":1,"bots":"1","channels":2}']) {
    assert.equal(decodeStartup(raw), null);
  }
});

test('la continuación del arranque espera dos callbacks de fotograma', async () => {
  const callbacks: FrameRequestCallback[] = [];
  let continued = false;
  const ready = afterStartupFrame((cb) => callbacks.push(cb)).then((reason) => {
    assert.equal(reason, 'frame');
    continued = true;
  });
  assert.equal(continued, false);
  callbacks.shift()?.(0);
  await Promise.resolve();
  assert.equal(continued, false);
  assert.equal(callbacks.length, 1);
  callbacks.shift()?.(16);
  await ready;
  assert.equal(continued, true);
});

test('una ventana oculta, sin fotogramas, sigue arrancando pasado el plazo', async () => {
  assert.equal(await afterStartupFrame(() => 0, 5), 'timeout');
});

test('un segundo fotograma tardío no convierte el plazo vencido en una muestra', async () => {
  const callbacks: FrameRequestCallback[] = [];
  const ready = afterStartupFrame((cb) => callbacks.push(cb), 5);
  callbacks.shift()?.(0);
  assert.equal(await ready, 'timeout');
  callbacks.shift()?.(1000);
  assert.equal(await ready, 'timeout');
});
