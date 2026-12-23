import assert from 'node:assert/strict';
import { test } from 'node:test';

// Un DOM mínimo: lo justo para montar la vida de una mascota y contar quién escucha.
class Target extends EventTarget {
  listeners: Record<string, number> = {};
  addEventListener(type: string, f: EventListener, o?: AddEventListenerOptions) {
    this.listeners[type] = (this.listeners[type] ?? 0) + 1;
    super.addEventListener(type, f, o);
  }
  removeEventListener(type: string, f: EventListener) {
    this.listeners[type]--;
    super.removeEventListener(type, f);
  }
}

const media = Object.assign(new EventTarget(), { matches: false });
const win = new Target();
const html = new Target();
let intersect: (entries: { target: unknown; isIntersecting: boolean }[]) => void = () => {};
const frames = new Map<number, () => void>();
let nextFrame = 1;

Object.assign(globalThis, {
  matchMedia: () => media,
  window: win,
  document: { documentElement: html, hasFocus: () => true },
  IntersectionObserver: class {
    constructor(f: typeof intersect) {
      intersect = f;
    }
    observe() {}
    unobserve() {}
  },
  requestAnimationFrame: (f: () => void) => {
    frames.set(nextFrame, f);
    return nextFrame++;
  },
  cancelAnimationFrame: (id: number) => frames.delete(id),
});

const { bringToLife, PRESS_MS } = await import('../src/lib/mascotLife.ts');
const { setRunning } = await import('../src/lib/anim.ts');

const listening = () => win.listeners.pointermove ?? 0;
const move = (x: number, y: number) => win.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: x, clientY: y }));
function runFrames() {
  const pending = [...frames.values()];
  frames.clear();
  for (const f of pending) f();
}
function reduce(on: boolean) {
  media.matches = on;
  media.dispatchEvent(new Event('change'));
}

function mount(quiet = false) {
  const svg = Object.assign(new Target(), {
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 40, height: 40 }),
  });
  const seen = { gaze: [0, 0], pressed: false, steps: 0, hover: false, drag: undefined as number[] | undefined, settled: false };
  const life = bringToLife({
    svg: svg as never,
    body: { step: () => void seen.steps++ },
    follow: true,
    touch: true,
    quiet,
    settled: () => seen.settled,
    onGaze: (x, y) => (seen.gaze = [x, y]),
    onPress: (on) => (seen.pressed = on),
    onHover: (on) => (seen.hover = on),
    onDrag: (offset) => (seen.drag = offset),
  });
  const show = (on: boolean) => intersect([{ target: svg, isIntersecting: on }]);
  return { svg, seen, life, dispose: life.stop, show };
}

test('solo escucha el puntero con mascotas visibles y la ventana activa', () => {
  const m = mount();
  assert.equal(listening(), 0, 'montada pero aún no visible');
  m.show(true);
  assert.equal(listening(), 1);
  move(200, 20);
  runFrames();
  assert.ok(m.seen.gaze[0] > 0);

  // Al salir del área visible: ni escucha ni fotograma pendiente, y mira al frente.
  move(0, 20);
  assert.equal(frames.size, 1);
  m.show(false);
  assert.equal(listening(), 0);
  assert.equal(frames.size, 0);
  assert.deepEqual(m.seen.gaze, [0, 0]);

  m.show(true);
  for (const [off, on] of [
    [() => setRunning(false), () => setRunning(true)],
    [() => win.dispatchEvent(new Event('blur')), () => win.dispatchEvent(new Event('focus'))],
  ]) {
    move(200, 20);
    off();
    assert.equal(listening(), 0);
    assert.equal(frames.size, 0);
    on();
    assert.equal(listening(), 1);
  }

  m.dispose();
  assert.equal(listening(), 0);
  assert.equal(win.listeners.blur, 0);
  assert.equal(win.listeners.focus, 0);
});

test('fuera de la vista o con la ventana oculta no queda ningún trabajo en marcha', (t) => {
  // Temporizadores vivos, contados a mano: lo que importa es que no haya ninguno.
  const timers = new Map<number, () => void>();
  let id = 1;
  const real = { setInterval: globalThis.setInterval, clearInterval: globalThis.clearInterval };
  t.after(() => Object.assign(globalThis, real));
  Object.assign(globalThis, {
    setInterval: (f: () => void) => {
      timers.set(id, f);
      return id++;
    },
    clearInterval: (n: number) => timers.delete(n),
  });
  const tick = () => {
    for (const f of timers.values()) f();
  };
  const idle = () => timers.size === 0 && frames.size === 0 && listening() === 0;

  const five = Array.from({ length: 5 }, () => mount());
  const [first, second] = five;
  assert.ok(idle(), 'montadas, pero ninguna a la vista');
  assert.ok(five.every((m) => m.seen.steps === 0));

  for (const m of five) m.show(true);
  assert.equal(timers.size, 1, 'un solo reloj para todas');
  assert.equal(listening(), 1, 'una sola escucha del puntero');

  // Una sale de la vista: su animación deja de avanzar y las demás siguen.
  first.show(false);
  const [out, seen] = [first.seen.steps, second.seen.steps];
  tick();
  assert.equal(first.seen.steps, out);
  assert.equal(second.seen.steps, seen + 1);

  // Ventana oculta: nada. Al volver, el reloj arranca solo para las visibles.
  move(200, 20);
  setRunning(false);
  assert.ok(idle(), 'ventana oculta');
  setRunning(true);
  assert.equal(timers.size, 1);
  tick();
  assert.equal(first.seen.steps, out);

  // Las demás salen de la vista: nada, aunque sigan montadas. Y vuelven.
  for (const m of five) m.show(false);
  assert.ok(idle(), 'todas fuera de la vista');
  first.show(true);
  assert.equal(timers.size, 1);
  assert.ok(first.seen.steps > out);

  for (const m of five) m.dispose();
  assert.ok(idle(), 'desmontadas');
});

test('pulsarla y ocultarla o sacarla de la vista no deja la reacción pendiente', (t) => {
  const pending = new Set<number>();
  let id = 1;
  const real = { setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout };
  t.after(() => Object.assign(globalThis, real));
  Object.assign(globalThis, {
    setTimeout: () => {
      pending.add(id);
      return id++;
    },
    clearTimeout: (n: number) => pending.delete(n),
  });

  const m = mount();
  m.show(true);
  for (const [hide, back] of [
    [() => m.show(false), () => m.show(true)],
    [() => setRunning(false), () => setRunning(true)],
  ]) {
    m.svg.dispatchEvent(new Event('pointerdown'));
    assert.ok(m.seen.pressed);
    assert.equal(pending.size, 1);
    hide();
    assert.equal(pending.size, 0, 'sin temporizador pendiente');
    assert.ok(!m.seen.pressed);
    back();
    assert.ok(!m.seen.pressed, 'al volver está como siempre');
    assert.equal(pending.size, 0);
  }
  // Y sigue respondiendo.
  m.svg.dispatchEvent(new Event('pointerdown'));
  assert.ok(m.seen.pressed);
  m.dispose();
  assert.equal(pending.size, 0);
});

test('reducir movimiento con la mascota montada quita la mirada y el aplastado', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  const m = mount();
  m.show(true);
  m.svg.dispatchEvent(new Event('pointerdown'));
  assert.ok(m.seen.pressed);
  t.mock.timers.tick(PRESS_MS);
  assert.ok(!m.seen.pressed);

  // A mitad de una pulsación y con un fotograma pendiente.
  m.svg.dispatchEvent(new Event('pointerdown'));
  move(200, 20);
  reduce(true);
  assert.ok(!m.seen.pressed);
  assert.equal(listening(), 0);
  assert.equal(frames.size, 0);
  assert.deepEqual(m.seen.gaze, [0, 0]);
  m.svg.dispatchEvent(new Event('pointerdown'));
  assert.ok(!m.seen.pressed, 'pulsar no hace nada');

  // Al quitarlo, vuelve.
  reduce(false);
  m.show(true);
  assert.equal(listening(), 1);
  m.svg.dispatchEvent(new Event('pointerdown'));
  assert.ok(m.seen.pressed);
  m.dispose();
  assert.ok(!m.seen.pressed);
});

test('montada con movimiento reducido, no escucha nada', () => {
  reduce(true);
  const m = mount();
  m.show(true);
  m.svg.dispatchEvent(new Event('pointerdown'));
  assert.ok(!m.seen.pressed);
  assert.equal(listening(), 0);
  m.dispose();
  reduce(false);
});

test('cogerla escucha solo mientras dura y nunca cancela ni captura el puntero', () => {
  const m = mount();
  m.show(true);
  const base = listening();
  const down = Object.assign(new Event('pointerdown', { cancelable: true, bubbles: true }), { button: 0, clientX: 20, clientY: 20 });
  m.svg.dispatchEvent(down);
  assert.equal(down.defaultPrevented, false);
  assert.equal(listening(), base + 1);
  move(22, 20);
  assert.equal(m.seen.drag, undefined, 'un temblor al pulsar no es cogerla');
  move(60, 20);
  assert.ok(m.seen.drag && m.seen.drag[0] > 0);
  // El navegador se queda el gesto para desplazar (táctil): la suelta.
  win.dispatchEvent(new Event('pointercancel'));
  assert.equal(m.seen.drag, undefined);
  assert.equal(listening(), base);
  // Con otro botón no pasa nada.
  m.svg.dispatchEvent(Object.assign(new Event('pointerdown'), { button: 2 }));
  assert.equal(listening(), base);
  m.dispose();
  assert.equal(win.listeners.pointerup ?? 0, 0);
});

test('una quieta no tiene reloj hasta que se la toca, y lo suelta al asentarse', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  const m = mount(true);
  m.seen.settled = true;
  m.show(true);
  t.mock.timers.tick(500);
  assert.equal(m.seen.steps, 0);
  assert.equal(listening(), 0);
  m.seen.settled = false;
  m.svg.dispatchEvent(new Event('pointerenter'));
  t.mock.timers.tick(500);
  assert.ok(m.seen.hover && m.seen.steps > 5);
  m.svg.dispatchEvent(new Event('pointerleave'));
  m.seen.settled = true;
  t.mock.timers.tick(100);
  const stopped = m.seen.steps;
  t.mock.timers.tick(1000);
  assert.equal(m.seen.steps, stopped);
  assert.equal(listening(), 0);
  m.dispose();
});
