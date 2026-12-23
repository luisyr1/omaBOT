// Reloj común de las animaciones de las mascotas.
//
// WebKitGTK repinta la ventana entera con cada fotograma, y en GTK3 eso cuesta bastante CPU en
// el proceso de la app. Las mascotas no necesitan 60 fps: un único temporizador las avanza a
// todas a FPS fotogramas por segundo. Con la ventana oculta (Hyprland, ver hypr.rs) se para.
//
// La única excepción es la mascota que la persona está tocando: mientras lo pida (`lively`),
// esa, y solo esa, va con los fotogramas de la pantalla para que siga a la mano.

const FPS = 24;
/** Tope al tocarla (ms entre fotogramas): una pantalla de 144 Hz no necesita más. */
const FAST_MS = 14;

/** Lo que el reloj avanza. */
export interface Clocked {
  /** Se coloca en el segundo `seconds` de su reloj. */
  step(seconds: number): void;
  /** ¿Necesita ahora más fotogramas porque la están tocando? */
  readonly lively?: boolean;
}

const clips = new Map<Clocked, number>();
const fast = new Set<Clocked>();
let timer: ReturnType<typeof setInterval> | undefined;
let frame = 0;
let framed = 0;
let running = true;
export const reducedMotion = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');

const now = () => performance.now() / 1000;

function tick() {
  const t = now();
  // Copia: al avanzar, una puede soltarse o apuntarse.
  for (const [el, start] of [...clips]) {
    if (fast.has(el)) continue;
    el.step(t - start);
    if (el.lively && clips.has(el)) hurry(el);
  }
}

function fastTick() {
  frame = 0;
  const t = now();
  if ((t - framed) * 1000 >= FAST_MS) {
    framed = t;
    for (const el of [...fast]) {
      const start = clips.get(el);
      if (start !== undefined) el.step(t - start);
      if (start === undefined || !el.lively) fast.delete(el);
    }
  }
  if (fast.size > 0) frame = requestAnimationFrame(fastTick);
}

function calm() {
  fast.clear();
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
}

/** La están tocando: desde ya, y mientras siga `lively`, va con la pantalla. */
export function hurry(el: Clocked) {
  if (!running || reducedMotion?.matches || !clips.has(el) || !el.lively) return;
  fast.add(el);
  if (!frame) frame = requestAnimationFrame(fastTick);
}

function sync() {
  const want = running && !reducedMotion?.matches && clips.size > 0;
  if (want && timer === undefined) {
    timer = setInterval(tick, 1000 / FPS);
  } else if (!want) {
    clearInterval(timer);
    timer = undefined;
    calm();
  }
}

// Al reducir movimiento, todas las mascotas vuelven a su primer fotograma. Al volver a
// activarlo, el reloj arranca desde ahí.
reducedMotion?.addEventListener('change', () => {
  const start = now();
  for (const el of [...clips.keys()]) {
    el.step(0);
    clips.set(el, start);
  }
  sync();
});

/**
 * Apunta algo al reloj común. `offset` (s) adelanta su fase. Devuelve la función para soltarlo.
 */
export function clip(el: Clocked, offset = 0): () => void {
  const quiet = reducedMotion?.matches ?? false;
  clips.set(el, quiet ? now() : now() - offset);
  el.step(quiet ? 0 : offset);
  sync();
  return () => {
    clips.delete(el);
    fast.delete(el);
    sync();
  };
}

const runningListeners = new Set<() => void>();

/** Para o reanuda todas las animaciones (ventana oculta / visible). */
export function setRunning(on: boolean) {
  running = on;
  sync();
  for (const f of runningListeners) f();
}

/** ¿Está la ventana a la vista? */
export const isRunning = () => running;

/** Avisa cuando la ventana se oculta o vuelve. Devuelve la función para soltarlo. */
export function onRunning(f: () => void): () => void {
  runningListeners.add(f);
  return () => runningListeners.delete(f);
}
