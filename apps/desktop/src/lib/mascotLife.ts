// La vida de una mascota montada (#544): su reloj, la mirada y la reacción al pulsarla.
//
// El reloj y la mirada solo van mientras la mascota está a la vista (visible.ts): fuera de
// ella, por desplazamiento o por estar en algo plegado, no hay trabajo en marcha.
//
// Con movimiento reducido no hay ninguna de las tres, y el cambio vale en caliente: al
// activarlo se suelta todo y se cancela lo pendiente; al quitarlo, vuelve. No basta con la
// regla `@media` de Mascot.svelte: WebKitGTK 2.54 no la reevalúa con la página ya abierta.

import { clip, isRunning, onRunning, reducedMotion, type Clocked } from './anim.ts';
import { watchGaze } from './gaze.ts';
import { watchVisible } from './visible.ts';

/** Lo que dura la reacción al pulsarla (ms). */
export const PRESS_MS = 600;

export interface Life {
  svg: Element;
  /** Elemento con la animación CSS. */
  root: Clocked;
  /** Desfase del reloj (s). */
  offset: number;
  /** ¿Sigue al puntero con los ojos? */
  follow: boolean;
  onGaze(x: number, y: number): void;
  onPress(pressed: boolean): void;
}

/** Da vida a una mascota. Devuelve la función para quitársela. */
export function bringToLife(o: Life): () => void {
  let stop: (() => void) | undefined;

  /** Lo que se mueve: solo a la vista. */
  function move(): () => void {
    const unclip = clip(o.root, o.offset);
    const unwatch = o.follow ? watchGaze(o.svg, o.onGaze) : undefined;
    return () => {
      unwatch?.();
      unclip();
      o.onGaze(0, 0);
    };
  }

  function start(): () => void {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let rest: (() => void) | undefined;
    const down = () => {
      clearTimeout(timer);
      o.onPress(true);
      timer = setTimeout(() => o.onPress(false), PRESS_MS);
    };
    /** Acaba ya la reacción al pulsarla, sin dejar nada pendiente. */
    const release = () => {
      clearTimeout(timer);
      timer = undefined;
      o.onPress(false);
    };
    const onVisible = (visible: boolean) => {
      if (visible) {
        rest ??= move();
      } else {
        rest?.();
        rest = undefined;
        release();
      }
    };
    const unsee = watchVisible(o.svg, onVisible);
    // Con la ventana oculta, el reloj y la mirada ya los paran anim.ts y gaze.ts.
    const offRunning = onRunning(() => {
      if (!isRunning()) release();
    });
    o.svg.addEventListener('pointerdown', down);
    return () => {
      o.svg.removeEventListener('pointerdown', down);
      offRunning();
      unsee();
      onVisible(false);
    };
  }

  function sync() {
    const want = !reducedMotion?.matches;
    if (want && !stop) {
      stop = start();
    } else if (!want && stop) {
      stop();
      stop = undefined;
    }
  }

  reducedMotion?.addEventListener('change', sync);
  sync();
  return () => {
    reducedMotion?.removeEventListener('change', sync);
    stop?.();
    stop = undefined;
  };
}
