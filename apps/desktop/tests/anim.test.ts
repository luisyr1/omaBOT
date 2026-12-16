import assert from 'node:assert/strict';
import { test } from 'node:test';

test('reducir movimiento congela las mascotas y no arranca su reloj', async (t) => {
  const media = Object.assign(new EventTarget(), { matches: true });
  Object.defineProperty(globalThis, 'matchMedia', { value: () => media, configurable: true });
  t.after(() => Reflect.deleteProperty(globalThis, 'matchMedia'));

  const { clip, setRunning } = await import('../src/lib/anim.ts');
  t.mock.timers.enable({ apis: ['setInterval'] });
  const timeWrites: number[] = [];
  let paused = 0;
  const anim = {
    pause() {
      paused++;
    },
    set currentTime(ms: number) {
      timeWrites.push(ms);
    },
  };
  const el = { getAnimations: () => [anim] };
  // Con desfase: reducir movimiento lo ignora y deja el primer fotograma.
  const dispose = clip(el as never, 2);
  t.after(dispose);

  t.mock.timers.tick(100);
  assert.deepEqual(timeWrites, [0]);
  assert.ok(paused > 0, 'la animación CSS la mueve el reloj, no el navegador');
  media.matches = false;
  media.dispatchEvent(new Event('change'));
  assert.ok(timeWrites.length === 2);
  t.mock.timers.tick(100);
  assert.ok(timeWrites.length > 2);

  media.matches = true;
  media.dispatchEvent(new Event('change'));
  const stopped = timeWrites.length;
  assert.equal(timeWrites.at(-1), 0);
  t.mock.timers.tick(100);
  assert.equal(timeWrites.length, stopped);

  setRunning(false);
  media.matches = false;
  media.dispatchEvent(new Event('change'));
  t.mock.timers.tick(100);
  assert.equal(timeWrites.length, stopped + 1);
  setRunning(true);
});

test('el desfase adelanta la fase de cada mascota', async (t) => {
  const media = Object.assign(new EventTarget(), { matches: false });
  Object.defineProperty(globalThis, 'matchMedia', { value: () => media, configurable: true });
  t.after(() => Reflect.deleteProperty(globalThis, 'matchMedia'));
  const { clip } = await import('../src/lib/anim.ts?desfase');
  const writes: number[] = [];
  const el = {
    getAnimations: () => [
      {
        pause() {},
        set currentTime(ms: number) {
          writes.push(ms);
        },
      },
    ],
  };
  const dispose = clip(el as never, 1.5);
  dispose();
  assert.equal(writes[0], 1500);
});
