// ¿Se ve este elemento? Un único IntersectionObserver para toda la app (#544).
//
// Cuenta como no visible lo que queda fuera por desplazamiento o con `display: none`. No
// detecta lo que tapa otra cosa encima. Con la ventana oculta, quien manda es anim.ts.

type OnVisible = (visible: boolean) => void;

const watched = new Map<Element, OnVisible>();
let observer: IntersectionObserver | undefined;

/**
 * Avisa a `f` cada vez que `el` entra o sale de la vista; hasta el primer aviso, no se ve.
 * Devuelve la función para soltarlo.
 */
export function watchVisible(el: Element, f: OnVisible): () => void {
  if (typeof IntersectionObserver === 'undefined') {
    f(true);
    return () => {};
  }
  observer ??= new IntersectionObserver((entries) => {
    for (const e of entries) watched.get(e.target)?.(e.isIntersecting);
  });
  watched.set(el, f);
  observer.observe(el);
  return () => {
    observer?.unobserve(el);
    watched.delete(el);
  };
}
