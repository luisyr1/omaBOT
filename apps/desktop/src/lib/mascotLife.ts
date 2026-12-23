// La vida de una mascota montada (#544): su reloj, la mirada y lo que pasa al tocarla.
//
// El reloj y la mirada solo van mientras la mascota está a la vista (visible.ts): fuera de
// ella, por desplazamiento o por estar en algo plegado, no hay trabajo en marcha. Las quietas
// (`quiet`) ni eso: despiertan al tocarlas o al cambiar de estado, y al asentarse lo sueltan.
//
// No roba nada a quien la contiene: solo escucha (nunca cancela ni captura el puntero), así que
// los clics, el desplazamiento táctil y la selección siguen siendo de la página.
//
// Con movimiento reducido no hay nada de esto, y el cambio vale en caliente: al activarlo se
// suelta todo y se cancela lo pendiente; al quitarlo, vuelve. No basta con una regla `@media`:
// WebKitGTK 2.54 no la reevalúa con la página ya abierta.

import { clip, hurry, isRunning, onRunning, reducedMotion, type Clocked } from './anim.ts';
import { watchGaze } from './gaze.ts';
import { watchVisible } from './visible.ts';

/** Lo que dura la reacción al pulsarla (ms). */
export const PRESS_MS = 600;
/** Movimiento (px) a partir del que pulsar es coger. */
const GRAB_PX = 5;
/** Lado del lienzo en unidades del dibujo. */
const VIEW = 116;

export interface Life {
  svg: Element;
  /** Lo que avanza el reloj. */
  body: Clocked;
  /** ¿Sigue al puntero con los ojos? */
  follow: boolean;
  /** ¿Responde a la mano? */
  touch: boolean;
  /** Quieta: solo se mueve al tocarla o al despertarla. */
  quiet: boolean;
  /** ¿Se ha asentado ya? Solo se pregunta a las quietas. */
  settled?(): boolean;
  onGaze(x: number, y: number): void;
  onPress(pressed: boolean): void;
  onHover?(over: boolean): void;
  /** Cogida, a esta distancia de donde se cogió (unidades del dibujo); sin valor, soltada. */
  onDrag?(offset: [number, number] | undefined): void;
  /** Deja de moverse: `still` si es por movimiento reducido (vuelve a su postura). */
  onStop?(still: boolean): void;
}

export interface LifeHandle {
  /** Le da un rato de reloj a una quieta. */
  wake(): void;
  stop(): void;
}

/** Da vida a una mascota. */
export function bringToLife(o: Life): LifeHandle {
  let stop: (() => void) | undefined;
  let wakeNow: (() => void) | undefined;

  function start(): () => void {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let rest: (() => void) | undefined;
    let visible = false;
    let from: [number, number, number] | undefined;
    let grabbed = false;

    /** Lo que se mueve: solo a la vista. */
    function move() {
      if (rest || !visible) return;
      const body: Clocked = {
        step(seconds) {
          o.body.step(seconds);
          if (o.quiet && o.settled?.()) halt();
        },
        get lively() {
          return o.body.lively;
        },
      };
      const unclip = clip(body);
      const unwatch = o.follow ? watchGaze(o.svg, o.onGaze) : undefined;
      hasten = () => hurry(body);
      rest = () => {
        unwatch?.();
        unclip();
        o.onGaze(0, 0);
      };
    }
    let hasten = () => {};
    function halt() {
      rest?.();
      rest = undefined;
      o.onStop?.(false);
    }
    const wake = () => {
      move();
      hasten();
    };
    wakeNow = wake;

    const down = (e: Event) => {
      const { button = 0, clientX = 0, clientY = 0 } = e as PointerEvent;
      if (button !== 0) return;
      clearTimeout(timer);
      o.onPress(true);
      wake();
      timer = setTimeout(() => {
        timer = undefined;
        o.onPress(false);
      }, PRESS_MS);
      const width = o.svg.getBoundingClientRect().width || VIEW;
      hold([clientX, clientY, VIEW / width]);
    };
    function hold(at: typeof from) {
      letGo();
      from = at;
      window.addEventListener('pointermove', drag, { passive: true });
      window.addEventListener('pointerup', letGo);
      window.addEventListener('pointercancel', letGo);
    }
    function drag(e: PointerEvent) {
      if (!from) return;
      const [dx, dy] = [e.clientX - from[0], e.clientY - from[1]];
      if (!grabbed && Math.hypot(dx, dy) < GRAB_PX) return;
      grabbed = true;
      o.onDrag?.([dx * from[2], dy * from[2]]);
      wake();
    }
    function letGo() {
      if (!from) return;
      from = undefined;
      window.removeEventListener('pointermove', drag);
      window.removeEventListener('pointerup', letGo);
      window.removeEventListener('pointercancel', letGo);
      if (grabbed) o.onDrag?.(undefined);
      grabbed = false;
    }
    const enter = () => {
      o.onHover?.(true);
      wake();
    };
    const leave = () => o.onHover?.(false);

    /** Acaba ya con lo que estuviera haciendo la mano, sin dejar nada pendiente. */
    const release = () => {
      clearTimeout(timer);
      timer = undefined;
      letGo();
      leave();
      o.onPress(false);
    };
    const onVisible = (on: boolean) => {
      visible = on;
      if (on) {
        // Una quieta solo si cambió mientras no se veía.
        if (!o.quiet || o.settled?.() === false) move();
      } else {
        halt();
        release();
      }
    };
    const unsee = watchVisible(o.svg, onVisible);
    // Con la ventana oculta, el reloj y la mirada ya los paran anim.ts y gaze.ts.
    const offRunning = onRunning(() => {
      if (!isRunning()) release();
    });
    if (o.touch) {
      o.svg.addEventListener('pointerdown', down);
      o.svg.addEventListener('pointerenter', enter);
      o.svg.addEventListener('pointerleave', leave);
    }
    return () => {
      if (o.touch) {
        o.svg.removeEventListener('pointerdown', down);
        o.svg.removeEventListener('pointerenter', enter);
        o.svg.removeEventListener('pointerleave', leave);
      }
      wakeNow = undefined;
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
    if (!want) o.onStop?.(true);
  }

  reducedMotion?.addEventListener('change', sync);
  sync();
  return {
    wake: () => (wakeNow ? wakeNow() : o.onStop?.(true)),
    stop() {
      reducedMotion?.removeEventListener('change', sync);
      stop?.();
      stop = undefined;
    },
  };
}
