// Desplazamiento de la conversación. Sigue el final mientras la persona está abajo y, si ha subido
// a leer, deja quieto lo que mira aunque cambie lo de encima. Un ResizeObserver lo corrige antes de
// pintar, así que nunca se ve el salto; lo que se mueve es solo `transform`.

import { isRunning, reducedMotion } from './anim.ts';
import { followsChatEnd, shouldFollowChatEnd } from './chat-layout.ts';

export const EASE_OUT = 'cubic-bezier(0.2, 0.8, 0.2, 1)';

/** ¿Se puede animar ahora? Con movimiento reducido o la ventana oculta, no. */
export const canMove = () => isRunning() && !reducedMotion?.matches;

/** Un desplazamiento de un píxel ya es subir; lo menor es redondeo. Al final del todo se vuelve a seguir. */
export function keepsFollowing(following: boolean, top: number, lastTop: number, atEnd: boolean) {
  return atEnd || (following && top > lastTop - 0.5);
}

export class ChatFollow {
  #following = true;
  #top = 0;
  /** Dónde estaba el final la última vez que se miró. */
  #end = Infinity;
  #width: number;
  #quietUntil = 0;
  #glide: Animation | undefined;
  #anchor: { row: HTMLElement; top: number } | undefined;
  #observer: ResizeObserver;

  readonly view: HTMLElement;
  /** Contenido entero: se mide y recorta el deslizamiento, que si no contaría como altura. */
  readonly content: HTMLElement;
  /** Contenedor de las filas: se desliza y dice cuál se está leyendo. */
  readonly rows: HTMLElement;
  readonly #changed: (following: boolean) => void;
  /** Hay un salto a un mensaje pendiente: gana al final. */
  readonly #jumping: () => boolean;

  constructor(view: HTMLElement, content: HTMLElement, rows: HTMLElement, changed: (following: boolean) => void, jumping: () => boolean) {
    this.view = view;
    this.content = content;
    this.rows = rows;
    this.#changed = changed;
    this.#jumping = jumping;
    this.#width = view.clientWidth;
    this.#observer = new ResizeObserver(() => this.#resized());
    this.#observer.observe(content);
    this.#observer.observe(view);
    view.addEventListener('wheel', this.#wheel, { passive: true });
  }

  get following() { return this.#following; }

  /** Va al final y lo sigue. Al abrir (`quiet`), lo que termine de cargar no se desliza. */
  toEnd(quiet = false) {
    if (quiet) {
      this.#quietUntil = performance.now() + 500;
      this.#glide?.cancel();
    }
    this.#set(true);
    this.view.scrollTo({ top: this.view.scrollHeight });
    this.#top = this.view.scrollTop;
  }

  /** Deja de seguir el final (saltar a un mensaje). */
  release() { this.#set(false); }

  scrolled() {
    const { scrollTop, clientHeight, scrollHeight } = this.view;
    // Al plegarse una tarjeta el contenido encoge y el navegador sube solo: no es la persona. Lo corrige `#resized`.
    if (this.#following && scrollHeight - clientHeight < this.#end - 1) {
      this.#top = scrollTop;
      return;
    }
    // Quien baja llega al final que veía, aunque entretanto haya llegado una línea más.
    const reached = scrollTop > this.#top && scrollTop > this.#end - 1.5;
    this.#set(keepsFollowing(this.#following, scrollTop, this.#top, reached || followsChatEnd(scrollTop, clientHeight, scrollHeight)));
    this.#end = scrollHeight - clientHeight;
    this.#top = this.view.scrollTop;
    this.#mark();
  }

  /**
   * La rueda se nota antes que el desplazamiento: si es suave, el texto que llega lo devolvería abajo
   * antes de que avance. Dentro de un bloque que aún puede subir, lo que se mueve es el bloque.
   */
  #wheel = (event: WheelEvent) => {
    if (event.deltaY >= 0 || event.ctrlKey || event.shiftKey || this.view.scrollTop <= 0) return;
    for (let el = event.target as Element | null; el && el !== this.view; el = el.parentElement) {
      if (el.scrollTop > 0 && /auto|scroll/.test(getComputedStyle(el).overflowY)) return;
    }
    this.release();
    this.#mark();
  };

  destroy() {
    this.view.removeEventListener('wheel', this.#wheel);
    this.#observer.disconnect();
    this.#glide?.cancel();
  }

  #set(following: boolean) {
    if (following === this.#following) return;
    this.#following = following;
    if (!following) this.#land();
    this.#changed(following);
  }

  /** Quien sube a leer deja de seguir: lo que aún se deslizaba se queda donde se ve, sin moverse bajo sus ojos. */
  #land() {
    if (this.#glide?.playState !== 'running') return;
    const left = this.#pending();
    this.#glide.cancel();
    if (Math.abs(left) >= 1) this.view.scrollTop -= left;
  }

  /** Lo que le falta por recorrer al deslizamiento en curso. */
  #pending() {
    return this.#glide?.playState === 'running' ? new DOMMatrixReadOnly(getComputedStyle(this.rows).transform).m42 : 0;
  }

  #resized() {
    const { view } = this;
    const sameWidth = view.clientWidth === this.#width;
    this.#width = view.clientWidth;
    this.#end = view.scrollHeight - view.clientHeight;
    if (shouldFollowChatEnd(this.#following, this.#jumping())) {
      const before = this.#top;
      view.scrollTo({ top: view.scrollHeight });
      this.#top = view.scrollTop;
      if (sameWidth) this.#slide(this.#top - before);
      return;
    }
    if (this.#anchor?.row.isConnected) {
      const moved = this.#anchor.row.offsetTop - this.#anchor.top;
      if (moved) {
        view.scrollTop += moved;
        this.#top = view.scrollTop;
      }
    }
    this.#mark();
  }

  /** Lo ya visto parte de donde estaba y llega a su sitio. Un salto grande no se recorre. */
  #slide(distance: number) {
    if (Math.abs(distance) < 2 || Math.abs(distance) > this.view.clientHeight) return;
    if (!canMove() || performance.now() < this.#quietUntil) return;
    // Si aún se movía, sigue desde donde iba.
    const pending = this.#pending();
    this.#glide?.cancel();
    this.#glide = this.rows.animate(
      [{ transform: `translateY(${distance + pending}px)` }, { transform: 'none' }],
      { duration: Math.abs(distance) < 48 ? 160 : 300, easing: EASE_OUT },
    );
  }

  /** Primera fila a la vista (búsqueda binaria: el historial puede ser largo). */
  #mark() {
    if (this.#following) {
      this.#anchor = undefined;
      return;
    }
    // `offsetTop` va contra `rows` (`position: relative`) y no cuenta el deslizamiento en curso.
    const rows = this.rows.children as HTMLCollectionOf<HTMLElement>;
    const top = this.view.scrollTop;
    let low = 0;
    let high = rows.length - 1;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (rows[middle].offsetTop + rows[middle].offsetHeight > top) high = middle;
      else low = middle + 1;
    }
    const row = rows[low];
    this.#anchor = row ? { row, top: row.offsetTop } : undefined;
  }
}
