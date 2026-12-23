// Una pulsación, una decisión. Al responder, la siguiente tarjeta ocupa el sitio de la anterior y el
// segundo clic de un doble clic, o Intro mantenido, decidiría también esa. La guardia es una para
// toda la ventana: vale entre tarjetas, aunque la primera ya no exista, y entre el chat y la bandeja.

/** Lo que hay que esperar para decidir otra vez en el mismo sitio. */
export const DECISION_WAIT_MS = 500;
/** Un clic a esta distancia (px) del anterior es «el mismo sitio». */
const SAME_PLACE = 8;
/** La tarjeta que llega tras una respuesta lenta también cuenta como cambio en ese sitio. */
const ANSWER_MS = 10_000;

/** Botones que no deciden: elegir una tarjeta, desplegar algo, cerrar un aviso o marcar opciones de un formulario. */
export const HARMLESS = '.decision-failure button, .item .main, .item .review, [aria-expanded], [role="radio"], [role="checkbox"]';

type Click = Pick<MouseEvent, 'detail' | 'timeStamp' | 'clientX' | 'clientY'>;
type Place = { x: number; y: number };
const near = (a: Place | undefined, b: Place) => !!a && Math.hypot(a.x - b.x, a.y - b.y) <= SAME_PLACE;

export class DecisionGuard {
  /** Último clic que decidió. */
  #last: (Place & { time: number }) | undefined;
  /** Hasta cuándo se espera en el sitio de la última decisión. */
  #until = 0;
  #key = -Infinity;
  /** Hasta cuándo se espera para decidir otra vez con el teclado. */
  #keyUntil = -Infinity;
  /** Petición que se decidió: insistir en la misma (reintentar tras un fallo) no decide otra. */
  #keyOn: string | undefined;
  #pressed: { button: Element; identity: string } | undefined;
  /** Dónde está el puntero y qué decisión tiene debajo. */
  #pointer: (Place & { over: string }) | undefined;
  #arrival: (Place & { over: string; until: number }) | undefined;

  /**
   * ¿Repite este clic una decisión recién tomada, o cae en una petición que acaba de aparecer bajo el
   * puntero? Si no, lo anota. Solo cuenta el tiempo desde el último clic aceptado, no el contador del
   * navegador: con el doble clic del sistema en dos segundos, quien pulsa despacio no podría decidir.
   */
  repeated({ detail, timeStamp: time, clientX: x, clientY: y }: Click, target = '', card?: string): boolean {
    // El teclado y los atajos generan clics sin contador ni posición.
    if (!detail) {
      if (this.keyTooSoon(time, card)) return true;
      this.decidedByKey(time, card);
      return false;
    }
    const place = { x, y };
    if (this.#arrival && time < this.#arrival.until && near(this.#arrival, place) && this.#arrival.over !== target) return true;
    // Un doble clic vale en cualquier sitio; al cambiar de tarjeta el navegador puede reiniciar el contador.
    if (this.#last && time < this.#until && (detail > 1 || near(this.#last, place))) return true;
    this.#last = { time, ...place };
    this.#until = time + DECISION_WAIT_MS;
    this.#arrival = undefined;
    return false;
  }

  /** Otra tarjeta acaba de ocupar el sitio de una respondida: hay que dar tiempo a verla. */
  replaced(now = performance.now()) {
    if (this.#last && now - this.#last.time < ANSWER_MS) this.#until = Math.max(this.#until, now + DECISION_WAIT_MS);
    if (now - this.#key < ANSWER_MS) this.#keyUntil = Math.max(this.#keyUntil, now + DECISION_WAIT_MS);
  }

  /** El puntero está aquí; `over` dice qué decisión tiene debajo. */
  point(x: number, y: number, over = '') { this.#pointer = { x, y, over }; }

  /** Aparece una petición: si el puntero no se mueve y ya no tiene debajo lo mismo, hay que verla antes. */
  arrived(now = performance.now()) {
    if (!this.#pointer) return;
    const before = this.#arrival;
    // Con varias seguidas, cuenta lo que había debajo antes de la primera.
    const over = before && now < before.until && near(before, this.#pointer) ? before.over : this.#pointer.over;
    this.#arrival = { ...this.#pointer, over, until: now + DECISION_WAIT_MS };
  }

  /** Una decisión tomada con un atajo. */
  decidedByKey(now = performance.now(), card?: string) {
    this.#key = now;
    this.#keyOn = card;
    this.#keyUntil = now + DECISION_WAIT_MS;
  }

  /** ¿Es pronto para decidir con el teclado otra petición, `card`? */
  keyTooSoon(now = performance.now(), card?: string): boolean {
    return now < this.#keyUntil && (card === undefined || card !== this.#keyOn);
  }

  /** ¿Se acaba de decidir con el teclado? El foco ya está en otra parte y un segundo Intro iría ahí. */
  justDecidedByKey(now = performance.now()): boolean {
    return now - this.#key < DECISION_WAIT_MS;
  }

  /** La persona ha elegido otra tarjeta a propósito: lo siguiente es una decisión nueva. */
  reset() {
    this.#last = undefined;
    this.#pressed = undefined;
    this.#arrival = undefined;
    this.#until = 0;
    this.#keyUntil = -Infinity;
  }

  press(button: Element | undefined, identity: string) {
    this.#pressed = button && { button, identity };
  }

  /** ¿Es lo que se empezó a pulsar? Svelte puede reutilizar el botón para otra petición. */
  changedSincePress(button: Element, identity: string): boolean {
    const start = this.#pressed;
    this.#pressed = undefined;
    return !!start && (start.button !== button || start.identity !== identity);
  }
}

export const decisionGuard = new DecisionGuard();

let note: HTMLElement | undefined;
let noteTimer: ReturnType<typeof setTimeout> | undefined;
/** La región viva existe antes que el aviso: si naciera con el texto, el lector no lo diría. */
function noteRegion(): HTMLElement {
  if (!note?.isConnected) {
    note = document.createElement('div');
    note.className = 'decision-note';
    note.setAttribute('role', 'status');
    document.body.append(note);
  }
  return note;
}
/** Dice, sin molestar, que una pulsación no ha contado. */
export function decisionIgnored() {
  noteRegion().textContent = 'Esa pulsación ha ido muy seguida y no ha contado. Mira la petición y vuelve a pulsar.';
  clearTimeout(noteTimer);
  noteTimer = setTimeout(() => { if (note) note.textContent = ''; }, 4000);
}

function decisionButton(event: Event): HTMLButtonElement | null {
  const button = event.target instanceof Element ? event.target.closest('button') : null;
  return button?.matches(HARMLESS) ? null : button;
}

const identityOf = (button: HTMLElement) =>
  `${button.closest<HTMLElement>('[data-decision]')?.dataset.decision ?? ''} ${button.dataset.approvalIds ?? ''}`;

const overOf = (button: HTMLElement | null) => (button ? `${identityOf(button)} ${button.textContent?.trim()}` : '');

/** Peticiones ya vistas: volver a pintar una no la hace nueva. */
const known = new Set<string>();
function noticeArrivals(node: HTMLElement) {
  let fresh = false;
  for (const card of [node, ...node.querySelectorAll<HTMLElement>('[data-decision]')]) {
    const id = card.dataset.decision;
    if (!id || known.has(id)) continue;
    if (known.size > 2000) known.clear();
    known.add(id);
    fresh = true;
  }
  if (fresh) decisionGuard.arrived();
}

let watching = false;
/** Sigue al puntero desde la primera lista protegida; solo apunta dónde está. */
function watchPointer() {
  if (watching) return;
  watching = true;
  const follow = (event: PointerEvent) => {
    const target = event.composedPath()[0];
    const button = target instanceof Element ? target.closest('button') : null;
    decisionGuard.point(event.clientX, event.clientY, overOf(button));
  };
  for (const type of ['pointermove', 'pointerover', 'pointerdown'] as const) window.addEventListener(type, follow, { capture: true, passive: true });
}

/**
 * Protege los botones de `node`. Cada tarjeta lleva su petición en `data-decision`. `onchanged`
 * avisa de que la petición cambió mientras se pulsaba.
 */
export function guardDecisions(node: HTMLElement, onchanged?: () => void) {
  noteRegion();
  watchPointer();
  noticeArrivals(node);
  const observer = new MutationObserver(() => noticeArrivals(node));
  observer.observe(node, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-decision'] });
  const stop = (event: Event) => {
    event.stopPropagation();
    // Un botón de envío mandaría el formulario aunque el clic no llegue.
    event.preventDefault();
  };
  const down = (event: PointerEvent) => {
    const button = decisionButton(event);
    decisionGuard.press(button ?? undefined, button ? identityOf(button) : '');
  };
  const cancel = () => decisionGuard.press(undefined, '');
  const click = (event: MouseEvent) => {
    const button = decisionButton(event);
    if (!button) return;
    if (decisionGuard.changedSincePress(button, identityOf(button))) {
      stop(event);
      onchanged?.();
    } else if (decisionGuard.repeated(event, overOf(button), button.closest<HTMLElement>('[data-decision]')?.dataset.decision)) {
      stop(event);
      decisionIgnored();
    }
  };
  // Mantener Intro o espacio repite la pulsación: cada decisión exige una nueva.
  const key = (event: KeyboardEvent) => {
    if (!event.repeat) return;
    const pressing = (event.key === 'Enter' || event.key === ' ') && decisionButton(event);
    if (pressing || (event.key === 'Enter' && event.target instanceof HTMLInputElement)) stop(event);
  };
  node.addEventListener('pointerdown', down, true);
  node.addEventListener('pointercancel', cancel, true);
  node.addEventListener('click', click, true);
  node.addEventListener('keydown', key, true);
  return {
    update(next: typeof onchanged) { onchanged = next; },
    destroy() {
      observer.disconnect();
      node.removeEventListener('pointerdown', down, true);
      node.removeEventListener('pointercancel', cancel, true);
      node.removeEventListener('click', click, true);
      node.removeEventListener('keydown', key, true);
    },
  };
}
