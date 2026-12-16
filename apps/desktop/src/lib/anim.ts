// Reloj común de las animaciones de las mascotas.
//
// WebKitGTK repinta a 60 fps mientras haya una animación viva, y en GTK3 cada fotograma
// cuesta bastante CPU en el proceso de la app (copia de la ventana entera). Las mascotas no
// necesitan 60 fps: cada mascota tiene una sola animación CSS, en pausa (`animation-play-state:
// paused` en Mascot.svelte), y un único temporizador la avanza con `currentTime` a FPS
// fotogramas por segundo. Con la ventana oculta (Hyprland, ver hypr.rs) el reloj se para.

const FPS = 24;

/** Lo que el reloj necesita de un elemento (un `Element` del DOM lo cumple). */
export interface Clocked {
  getAnimations(): { currentTime: number | null | unknown; pause(): void }[];
}

const clips = new Map<Clocked, number>();
let timer: ReturnType<typeof setInterval> | undefined;
let running = true;
export const reducedMotion = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');

const now = () => performance.now() / 1000;

function seek(el: Clocked, seconds: number) {
  for (const a of el.getAnimations()) {
    a.pause();
    a.currentTime = seconds * 1000;
  }
}

function tick() {
  const t = now();
  for (const [el, start] of clips) seek(el, t - start);
}

function sync() {
  const want = running && !reducedMotion?.matches && clips.size > 0;
  if (want && timer === undefined) {
    timer = setInterval(tick, 1000 / FPS);
  } else if (!want && timer !== undefined) {
    clearInterval(timer);
    timer = undefined;
  }
}

// Al reducir movimiento, todas las mascotas vuelven a su primer fotograma (el CSS, además,
// les quita la animación). Al volver a activarlo, el reloj arranca desde ahí.
reducedMotion?.addEventListener('change', () => {
  const start = now();
  for (const el of clips.keys()) {
    seek(el, 0);
    clips.set(el, start);
  }
  sync();
});

/**
 * Registra un elemento con animación CSS: su reloj lo lleva este módulo. `offset` (s) adelanta
 * su fase para que cada bot vaya a su ritmo. Devuelve la función para soltarlo.
 */
export function clip(el: Clocked, offset = 0): () => void {
  const quiet = reducedMotion?.matches ?? false;
  clips.set(el, quiet ? now() : now() - offset);
  seek(el, quiet ? 0 : offset);
  sync();
  return () => {
    clips.delete(el);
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
