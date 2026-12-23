// Movimiento de las listas de trabajo (Te necesita, Tareas, Rutinas) con la técnica FLIP: se mide
// antes y después de cada cambio y la diferencia se anima solo con `transform` y `opacity`.
// Los datos y el foco cambian al momento; lo que se ve irse es una copia inerte de la tarjeta.

import { isRunning, reducedMotion } from './anim.ts';

const OUT = 'cubic-bezier(0.2, 0.8, 0.2, 1)';
const TRAVEL = 'cubic-bezier(0.6, 0, 0.2, 1)';
const LEAVE = 'cubic-bezier(0.5, 0, 0.9, 0.4)';
/** Una lista entra escalonada como mucho en sus primeros elementos. */
const STAGGERED = 8;
/** Más copias a la vez no se leen: al vaciar una lista larga, las demás se van sin animar. */
const MAX_LEAVING = 6;

export interface Box { left: number; top: number; width: number; height: number }

/** ¿Se puede mover algo ahora? Ni con movimiento reducido ni con la ventana oculta. */
export const canMove = () => !reducedMotion?.matches && isRunning() && typeof Element !== 'undefined'
  && typeof Element.prototype.animate === 'function';

/** Qué tarjetas entran, cuáles se van y cuánto ha viajado cada una de las que siguen. */
export function flipPlan(before: ReadonlyMap<string, Box>, after: ReadonlyMap<string, Box>) {
  const moved: { key: string; dx: number; dy: number }[] = [];
  const entered: string[] = [];
  for (const [key, now] of after) {
    const was = before.get(key);
    if (!was) { entered.push(key); continue; }
    const dx = was.left - now.left;
    const dy = was.top - now.top;
    if (Math.abs(dx) > 1 || Math.abs(dy) > 1) moved.push({ key, dx, dy });
  }
  const kept = (keys: Iterable<string>, other: ReadonlyMap<string, Box>) => [...keys].filter((key) => other.has(key)).join('\n');
  return {
    moved, entered, left: [...before.keys()].filter((key) => !after.has(key)),
    reordered: kept(before.keys(), after) !== kept(after.keys(), before),
  };
}

/** Hace `work` con las animaciones en su último instante (sin `transform`) y las deja donde iban. */
function atEnd<T>(animations: Animation[], work: () => T): T {
  // Recién creada aún no tiene hora (`null`), y no se le puede devolver: empieza en 0.
  const moving = animations.map((animation) => ({ animation, at: animation.currentTime ?? 0 }));
  for (const { animation } of moving) animation.currentTime = animation.effect?.getComputedTiming().endTime ?? null;
  const result = work();
  for (const { animation, at } of moving) animation.currentTime = at;
  return result;
}

export interface FlipOptions {
  /** Selector de cada tarjeta y atributo `data-*` que la identifica. */
  item: string;
  key: (el: HTMLElement) => string | undefined;
  /** Las que se van dejan una copia que sale hacia un lado. */
  leave?: boolean;
  /**
   * Solo se viaja cuando algo se va o cambia de orden. Al abrir una tarjeta o al llegar otra, las
   * demás ya están en su sitio: quien va a pulsarlas las encuentra donde se ven.
   */
  steady?: boolean;
  /** En un panel estrecho se encadenan decisiones: lo resuelto se va y el resto ya está colocado. */
  still?: () => boolean;
  /**
   * Dónde se pinta lo que cruza de una columna a otra: las columnas recortan lo que se sale de
   * ellas, así que viaja una copia por encima y la tarjeta real aparece al llegar. Las que solo
   * hacen hueco dentro de su columna no se mueven, para poder pulsarlas donde se ven.
   */
  stage?: () => HTMLElement | null | undefined;
}

/**
 * Sigue las tarjetas de `host`. `before()` va en `$effect.pre` y `after()` en `$effect`, los dos
 * leyendo lo mismo que pinta la lista.
 */
export function flipList(host: () => HTMLElement | null | undefined, options: FlipOptions) {
  let boxes = new Map<string, Box>();
  let nodes = new Map<string, HTMLElement>();
  let shown = false;
  /** Lo que está en marcha y dónde acaba: si el destino no cambia, sigue su camino. */
  const running = new Map<string, { animation: Animation; to: Box; travels: boolean }>();

  const read = () => {
    const found = new Map<string, HTMLElement>();
    for (const el of host()?.querySelectorAll<HTMLElement>(options.item) ?? []) {
      const key = options.key(el);
      if (key) found.set(key, el);
    }
    return found;
  };
  const measure = (found: Map<string, HTMLElement>) => {
    const result = new Map<string, Box>();
    for (const [key, el] of found) {
      const { left, top, width, height } = el.getBoundingClientRect();
      // Dentro de un `<details>` cerrado no hay caja: ni viaja ni sale.
      if (width && height) result.set(key, { left, top, width, height });
    }
    return result;
  };

  function run(key: string, el: HTMLElement, to: Box, travels: boolean, frames: Keyframe[], timing: KeyframeAnimationOptions) {
    running.get(key)?.animation.cancel();
    const animation = el.animate(frames, timing);
    running.set(key, { animation, to, travels });
    animation.onfinish = animation.oncancel = () => {
      if (running.get(key)?.animation === animation) running.delete(key);
    };
  }

  /** Copia muda de una tarjeta: sin identidad, sin foco y sin lo que se hubiera escrito en ella. */
  function mute(el: HTMLElement, box: Box): HTMLElement {
    const ghost = el.cloneNode(true) as HTMLElement;
    for (const node of [ghost, ...ghost.querySelectorAll<HTMLElement>('*')]) {
      for (const { name } of [...node.attributes]) {
        if (name === 'id' || name === 'role' || name === 'for' || name === 'tabindex' || name.startsWith('data-') || name.startsWith('aria-')) node.removeAttribute(name);
      }
      if (node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement) node.value = '';
    }
    // Ni parece que quede algo por pulsar: la fila de botones conserva solo su forma.
    for (const row of ghost.querySelectorAll<HTMLElement>('.actions')) {
      row.classList.remove('actions');
      row.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px';
    }
    ghost.inert = true;
    ghost.setAttribute('aria-hidden', 'true');
    ghost.dataset.leaving = '';
    Object.assign(ghost.style, {
      position: 'fixed', left: `${box.left}px`, top: `${box.top}px`, width: `${box.width}px`, height: `${box.height}px`,
      margin: '0', overflow: 'hidden', pointerEvents: 'none', zIndex: '3', listStyle: 'none',
    });
    return ghost;
  }
  function play(parent: HTMLElement, ghost: HTMLElement, frames: Keyframe[], timing: KeyframeAnimationOptions) {
    parent.append(ghost);
    const animation = ghost.animate(frames, { ...timing, fill: 'forwards' });
    animation.onfinish = animation.oncancel = () => ghost.remove();
  }

  return {
    before() {
      nodes = read();
      boxes = canMove() ? measure(nodes) : new Map();
    },
    after() {
      const found = read();
      if (!found.size && !boxes.size) return;
      const first = !shown;
      shown = true;
      if (!canMove()) return;
      // El destino es donde se queda la tarjeta, no donde va: lo que está en marcha se mide al final
      // de su recorrido. Una respuesta cambia los datos varias veces seguidas y no debe cortarlo.
      const target = atEnd([...running.values()].map(({ animation }) => animation), () => measure(found));
      const plan = flipPlan(boxes, target);
      const onItsWay = (key: string) => {
        const to = running.get(key)?.to;
        const now = target.get(key)!;
        return !!to && Math.abs(to.left - now.left) <= 1 && Math.abs(to.top - now.top) <= 1;
      };
      for (const [key, { animation }] of [...running]) if (!found.has(key)) animation.cancel();
      const travel = !options.still?.() && (!options.steady || plan.reordered || plan.left.length > 0);
      for (const { key, dx, dy } of plan.moved) {
        if (onItsWay(key)) continue;
        const current = running.get(key);
        // Con columnas solo viaja la que cambia de columna: las vecinas le hacen hueco al momento.
        const across = !options.stage || Math.abs(dx) > 1;
        if (!across || (!travel && !current?.travels)) {
          // Si aún estaba llegando y su sitio ha cambiado, se queda ya donde toca.
          current?.animation.cancel();
          continue;
        }
        const el = found.get(key)!;
        const stage = options.stage?.();
        if (stage) {
          play(stage, mute(el, target.get(key)!),
            [{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }], { duration: 320, easing: TRAVEL });
          run(key, el, target.get(key)!, true, [{ opacity: 0 }, { opacity: 0 }], { duration: 320 });
          continue;
        }
        // Si algo se va, primero deja el sitio; quien queda debajo aparece al ocuparlo, sin mezclar textos.
        const under = options.leave && plan.left.some((gone) => {
          const box = boxes.get(gone)!;
          const now = target.get(key)!;
          return now.top < box.top + box.height && now.top + now.height > box.top;
        });
        run(key, el, target.get(key)!, true, [{ transform: `translate(${dx}px, ${dy}px)`, opacity: under ? 0 : 1 }, { transform: 'none', opacity: 1 }],
          { duration: 320, delay: options.leave && plan.left.length ? 110 : 0, easing: TRAVEL, fill: 'backwards' });
      }
      plan.entered.slice(0, first ? STAGGERED : MAX_LEAVING).forEach((key, i) => {
        run(key, found.get(key)!, target.get(key)!, false,
          // Lo que pide una respuesta se lee desde el primer instante: llega, pero no se desvanece.
          options.steady ? [{ transform: 'translateY(10px)' }, { transform: 'none' }]
            : [{ transform: 'translateY(10px)', opacity: 0 }, { transform: 'none', opacity: 1 }],
          { duration: 320, delay: first ? i * 35 : 0, easing: OUT, fill: 'backwards' });
      });
      if (options.leave) {
        const parent = host();
        for (const key of parent ? plan.left.slice(0, MAX_LEAVING) : []) {
          play(parent!, mute(nodes.get(key)!, boxes.get(key)!), [
            { transform: 'none', opacity: 1 },
            { opacity: 0, offset: 0.75 },
            { transform: 'translateX(48px)', opacity: 0 },
          ], { duration: 200, easing: LEAVE });
        }
      }
      nodes = new Map();
      boxes = new Map();
    },
  };
}

/** Lleva `el` a la vista donde va a quedar, aunque ahora mismo esté viajando hacia allí. */
export function reveal(el: Element | null | undefined) {
  atEnd(el?.getAnimations?.() ?? [], () => el?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' }));
}

/** Señal corta en algo que acaba de cambiar por una decisión de la persona. */
export function settle(el: Element | null | undefined) {
  if (!el || !canMove()) return;
  el.animate([{ transform: 'scale(0.98)' }, { transform: 'none' }], { duration: 320, easing: OUT });
}
