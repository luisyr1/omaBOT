import assert from 'node:assert/strict';
import { test } from 'node:test';

test('reducir movimiento congela las mascotas y no arranca su reloj', async (t) => {
  const media = Object.assign(new EventTarget(), { matches: true });
  Object.defineProperty(globalThis, 'matchMedia', { value: () => media, configurable: true });
  t.after(() => Reflect.deleteProperty(globalThis, 'matchMedia'));

  const { clip, setRunning } = await import('../src/lib/anim.ts');
  t.mock.timers.enable({ apis: ['setInterval'] });
  const timeWrites: number[] = [];
  const el = { step: (seconds: number) => void timeWrites.push(seconds * 1000) };
  // Con desfase: reducir movimiento lo ignora y deja el primer fotograma.
  const dispose = clip(el, 2);
  t.after(dispose);

  t.mock.timers.tick(100);
  assert.deepEqual(timeWrites, [0]);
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
  const el = { step: (seconds: number) => void writes.push(seconds * 1000) };
  const dispose = clip(el, 1.5);
  dispose();
  assert.equal(writes[0], 1500);
});

test('solo la que se toca va con la pantalla, y al soltarla vuelve al reloj común', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const frames: (() => void)[] = [];
  Object.assign(globalThis, {
    requestAnimationFrame: (f: () => void) => frames.push(f),
    cancelAnimationFrame: () => (frames.length = 0),
  });
  const { clip, hurry, setRunning } = await import('../src/lib/anim.ts?rapida');
  let time = 0;
  t.mock.method(performance, 'now', () => time);
  const make = () => ({ lively: false, steps: 0, step() { this.steps++; } });
  const [touched, other] = [make(), make()];
  const dispose = [clip(touched), clip(other)];
  hurry(touched);
  assert.equal(frames.length, 0, 'sin tocarla, no');
  touched.lively = true;
  hurry(touched);
  const before = [touched.steps, other.steps];
  for (let i = 0; i < 5; i++) {
    time += 16;
    frames.shift()!();
  }
  assert.deepEqual([touched.steps - before[0], other.steps - before[1]], [5, 0]);
  setRunning(false);
  assert.equal(frames.length, 0, 'ventana oculta: tampoco esa');
  setRunning(true);
  hurry(touched);
  touched.lively = false;
  time += 16;
  frames.shift()!();
  assert.equal(frames.length, 0);
  const steps = touched.steps;
  t.mock.timers.tick(42);
  assert.equal(touched.steps, steps + 1, 'sigue en el reloj común');
  dispose.forEach((f) => f());
});
