// Movimiento del marco de la app: la selección que viaja, el contador que gira y la despedida de
// lo que se cierra. Todo es de respuesta (un solo gesto) y nada se mueve con movimiento reducido
// ni con la ventana oculta. Ver docs/diseno-visual.md.

import { isRunning, reducedMotion } from './anim';

const EASE_OUT = 'cubic-bezier(0.2, 0.8, 0.2, 1)';
const EASE_IN = 'cubic-bezier(0.5, 0, 0.9, 0.4)';

const still = () => !!reducedMotion?.matches || !isRunning();

/**
 * Lleva el elemento (con clase `glide`) hasta el que cumpla `selector` dentro de su padre. Viaja al
 * cambiar de elegido; si solo se recoloca la lista, salta. El padre recibe la clase `gliding` cuando
 * ya está puesto: hasta entonces, cada fila pinta su propia selección.
 */
export function glide(node: HTMLElement, selector: string) {
  const parent = node.parentElement;
  if (!parent || typeof ResizeObserver === 'undefined' || typeof MutationObserver === 'undefined') return;
  let target: Element | null = null;
  let frame = 0;

  function place() {
    frame = 0;
    const next = parent!.querySelector<HTMLElement>(selector);
    if (!next?.offsetWidth) {
      target = null;
      node.style.opacity = '0';
      parent!.classList.remove('gliding');
      return;
    }
    // Medidas sin transformaciones: la lista puede estar entrando a escala.
    let x = 0;
    let y = 0;
    for (let at: HTMLElement | null = next; at && at !== parent; at = at.offsetParent as HTMLElement | null) {
      x += at.offsetLeft;
      y += at.offsetTop;
    }
    const travels = !!target && target !== next && target.isConnected && !still();
    node.style.transition = travels ? '' : 'none';
    node.style.width = `${next.offsetWidth}px`;
    node.style.height = `${next.offsetHeight}px`;
    node.style.transform = `translate(${x}px, ${y}px)`;
    node.style.opacity = '1';
    parent!.classList.add('gliding');
    target = next;
  }
  const schedule = () => { frame ||= requestAnimationFrame(place); };

  // Un cambio de tamaño en cualquier hijo recoloca las filas; sus observadores van con la lista.
  const sizes = new ResizeObserver(schedule);
  const watch = () => {
    sizes.disconnect();
    sizes.observe(parent);
    for (const child of parent.children) if (child !== node) sizes.observe(child);
  };
  const changes = new MutationObserver((records) => {
    if (records.some((r) => r.type === 'childList' && r.target === parent)) watch();
    schedule();
  });
  changes.observe(parent, { subtree: true, childList: true, attributes: true, attributeFilter: ['aria-current', 'aria-selected'] });
  watch();
  place();
  return {
    destroy() {
      changes.disconnect();
      sizes.disconnect();
      cancelAnimationFrame(frame);
    },
  };
}

/**
 * Un contador que cambia entra desde abajo si sube y desde arriba si baja. El que aparece con la lista
 * ya en pantalla se hace notar una vez; los que llegan con ella, no.
 */
export function roll(node: HTMLElement, value: number) {
  let last = value;
  if (node.closest('.gliding') && !still()) {
    node.parentElement?.animate?.([{ transform: 'scale(0.5)' }, { transform: 'scale(1.15)', offset: 0.6 }, { transform: 'none' }], { duration: 260, easing: EASE_OUT });
  }
  return {
    update(next: number) {
      if (next === last) return;
      const from = next > last ? 60 : -60;
      last = next;
      if (still() || !node.animate) return;
      node.animate(
        [{ transform: `translateY(${from}%)`, opacity: 0 }, { transform: 'none', opacity: 1 }],
        { duration: 200, easing: EASE_OUT },
      );
    },
  };
}

/**
 * Despide un elemento justo antes de quitarlo: deja una copia inerte, sin nombre, papel ni campos,
 * que se va en 130 ms. El elemento de verdad desaparece ya, con su foco y sus atajos.
 */
export function farewell(el: Element | null | undefined, away: 'down' | 'right' = 'down') {
  if (!(el instanceof HTMLElement) || still() || !el.animate) return;
  const box = el.getBoundingClientRect();
  if (!box.width || !box.height) return;
  const copy = el.cloneNode(true) as HTMLElement;
  const originals = [el, ...el.querySelectorAll<HTMLElement>('*')];
  [copy, ...copy.querySelectorAll<HTMLElement>('*')].forEach((node, i) => {
    // Los dibujos conservan sus `id`: sus rellenos se refieren a ellos.
    if (node instanceof SVGElement) return;
    for (const name of ['id', 'role', 'name', 'tabindex', 'for', 'aria-label', 'aria-live', 'aria-modal']) node.removeAttribute(name);
    const original = originals[i];
    // Lo escrito no se copia: podría ser una clave.
    if (node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement) {
      node.removeAttribute('value');
      node.value = '';
      if (node instanceof HTMLTextAreaElement) node.textContent = '';
    }
    const { scrollTop } = original;
    if (scrollTop) requestAnimationFrame(() => { node.scrollTop = scrollTop; });
  });
  copy.classList.add('farewell');
  copy.inert = true;
  copy.setAttribute('aria-hidden', 'true');
  Object.assign(copy.style, {
    position: 'fixed', inset: 'auto', margin: '0', left: `${box.left}px`, top: `${box.top}px`,
    width: `${box.width}px`, height: `${box.height}px`,
  });
  document.body.append(copy);
  const gone = () => copy.remove();
  copy.animate(
    [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: away === 'right' ? 'translateX(28px)' : 'translateY(6px)' }],
    { duration: 130, easing: EASE_IN, fill: 'forwards' },
  ).finished.then(gone, gone);
}

/**
 * Lo que cambia de sitio al abrir o plegar una columna viaja desde donde estaba: el hueco cambia de
 * golpe (medir y maquetar una vez) y solo se mueve `transform`. `parts` se mide antes y después; lo que
 * además cambia de ancho no viaja, que se vería a saltos.
 */
export async function slideAside(parts: () => HTMLElement[], change: () => Promise<void> | void) {
  const before = still() ? [] : parts().map((el) => [el, el.getBoundingClientRect()] as const);
  await change();
  for (const [el, was] of before) {
    const now = el.getBoundingClientRect();
    const distance = was.left - now.left;
    if (!now.width || Math.abs(was.width - now.width) > 1 || Math.abs(distance) < 1) continue;
    el.animate?.([{ transform: `translateX(${distance}px)` }, { transform: 'none' }], { duration: 320, easing: EASE_OUT });
  }
}
