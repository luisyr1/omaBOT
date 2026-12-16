import assert from 'node:assert/strict';
import test from 'node:test';
import { trackVisibility } from '../src/lib/visibility.ts';
import { clip, isRunning, setRunning } from '../src/lib/anim.ts';

test('la ventana oculta manda sobre una lectura inicial tardía y sobre el documento visible', async t => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const page = Object.assign(new EventTarget(), { visibilityState: 'visible' as DocumentVisibilityState });
  const snapshot = Promise.withResolvers<boolean>();
  let compositor: (visible: boolean) => void;
  const changes: boolean[] = [];
  const ready = trackVisibility(page, async callback => { compositor = callback; },
    () => snapshot.promise, value => { changes.push(value); setRunning(value); });
  let frames = 0;
  const animation = { pause() {}, set currentTime(_value: number) { frames++; } };
  const dispose = clip({ getAnimations: () => [animation] });
  t.after(() => { dispose(); setRunning(true); });
  await Promise.resolve();
  compositor!(false);
  snapshot.resolve(true);
  await ready;
  assert.equal(isRunning(), false);
  const stopped = frames;
  t.mock.timers.tick(60_000);
  assert.equal(frames, stopped);

  page.visibilityState = 'hidden';
  page.dispatchEvent(new Event('visibilitychange'));
  compositor!(true);
  t.mock.timers.tick(60_000);
  assert.equal(frames, stopped);
  page.visibilityState = 'visible';
  page.dispatchEvent(new Event('visibilitychange'));
  t.mock.timers.tick(100);
  assert.ok(frames > stopped);
  assert.deepEqual(changes, [true, false, true]);
});

test('la webview ya oculta pausa el reloj incluso antes de la primera lectura', async () => {
  const page = Object.assign(new EventTarget(), { visibilityState: 'hidden' as DocumentVisibilityState });
  const changes: boolean[] = [];
  const ready = trackVisibility(page, async () => {}, async () => true, value => changes.push(value));
  assert.deepEqual(changes, [false]);
  await ready;
  assert.deepEqual(changes, [false]);
});
