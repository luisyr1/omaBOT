// Los ojos de las mascotas miran hacia el puntero (#544).
//
// Un solo `pointermove` para toda la app, agrupado por fotograma (rAF). Solo se escucha
// mientras haya alguna mascota mirando (mascotLife.ts las apunta al entrar en la vista y las
// borra al salir) y la ventana esté a la vista y con el foco; si deja de cumplirse, se suelta
// la escucha y se cancela el fotograma pendiente. Sin puntero moviéndose no hay trabajo: no
// añade coste en reposo (#110). El movimiento reducido también lo lleva mascotLife.ts.

import { gazeOffset } from './mascotArt.ts';
import { isRunning, onRunning } from './anim.ts';

type SetGaze = (x: number, y: number) => void;

interface Watcher {
  set: SetGaze;
  x: number;
  y: number;
}

const watchers = new Map<Element, Watcher>();
let offRunning: (() => void) | undefined;
let focused = true;
let listening = false;
let frame = 0;
let px = 0;
let py = 0;

function put(w: Watcher, x: number, y: number) {
  if (w.x === x && w.y === y) return;
  w.x = x;
  w.y = y;
  w.set(x, y);
}

function update() {
  frame = 0;
  for (const [el, w] of watchers) {
    const r = el.getBoundingClientRect();
    const [x, y] = gazeOffset(px - (r.left + r.width / 2), py - (r.top + r.height / 2));
    put(w, x, y);
  }
}

function cancelFrame() {
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
}

function onMove(e: PointerEvent) {
  px = e.clientX;
  py = e.clientY;
  if (!frame) frame = requestAnimationFrame(update);
}

/** Todas al frente. También al salir el puntero de la ventana. */
function reset() {
  cancelFrame();
  for (const w of watchers.values()) put(w, 0, 0);
}

/** Escucha el puntero solo si alguien lo va a ver. */
function sync() {
  const want = focused && isRunning() && watchers.size > 0;
  if (want === listening) return;
  listening = want;
  if (want) {
    window.addEventListener('pointermove', onMove, { passive: true });
    document.documentElement.addEventListener('pointerleave', reset);
  } else {
    window.removeEventListener('pointermove', onMove);
    document.documentElement.removeEventListener('pointerleave', reset);
    reset();
  }
}

function onFocus() {
  focused = true;
  sync();
}

function onBlur() {
  focused = false;
  sync();
}

/**
 * Avisa a `set` de hacia dónde mirar (unidades del viewBox). Solo para mascotas a la vista.
 * Devuelve la función para soltarla; volver al frente es cosa de quien la suelta.
 */
export function watchGaze(el: Element, set: SetGaze): () => void {
  if (watchers.size === 0) {
    focused = document.hasFocus();
    window.addEventListener('focus', onFocus);
    window.addEventListener('blur', onBlur);
    offRunning = onRunning(sync);
  }
  watchers.set(el, { set, x: 0, y: 0 });
  sync();
  return () => {
    watchers.delete(el);
    sync();
    if (watchers.size === 0) {
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('blur', onBlur);
      offRunning?.();
    }
  };
}
