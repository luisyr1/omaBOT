import { reducedMotion } from './anim.ts';

/**
 * El equipo «se sienta»: una copia de los personajes viaja desde la pantalla que se cierra hasta
 * el sitio que ocupan en el chat. Es solo un adorno encima de todo: el cambio de pantalla no lo
 * espera, así que no añade demora ni puede dejar a nadie a medias.
 */
export function seatTeam(cast: HTMLElement | undefined): void {
  if (!cast?.isConnected || reducedMotion?.matches || document.hidden || typeof cast.animate !== 'function') return;
  const from = cast.getBoundingClientRect();
  if (!from.width || from.bottom < 0 || from.top > innerHeight) return;
  const copy = cast.cloneNode(true) as HTMLElement;
  copy.setAttribute('aria-hidden', 'true');
  copy.inert = true;
  Object.assign(copy.style, {
    position: 'fixed', left: `${from.left}px`, top: `${from.top}px`, width: `${from.width}px`, height: `${from.height}px`,
    margin: '0', zIndex: '50', pointerEvents: 'none', border: '0',
  });
  // Las entradas de cada personaje ya ocurrieron: la copia no las repite.
  for (const part of copy.querySelectorAll<HTMLElement>('*')) part.style.animation = 'none';
  document.body.append(copy);
  // El que habla (`data-lead`) acaba justo donde el chat dibuja su mascota; una mesa entera, encogida allí.
  const lead = cast.querySelector('[data-lead] svg')?.getBoundingClientRect();
  const origin = lead ?? from;
  copy.style.transformOrigin = `${origin.left + origin.width / 2 - from.left}px ${origin.top + origin.height / 2 - from.top}px`;
  const easing = getComputedStyle(document.documentElement).getPropertyValue('--ease-in-out').trim() || 'ease-in-out';
  const timing = { duration: 520, easing };
  let frames = 0;
  const travel = () => {
    const seat = document.querySelector('.welcome .mascot svg');
    const box = (seat ?? document.getElementById('msg'))?.getBoundingClientRect();
    // El chat se carga aparte: se le dan unos fotogramas y, si no llega, se desvanece sin viajar.
    if (!box?.width) {
      if (++frames < 12) requestAnimationFrame(travel);
      else copy.remove();
      return;
    }
    const x = box.left + box.width / 2 - (origin.left + origin.width / 2);
    const y = box.top + box.height / 2 - (origin.top + origin.height / 2);
    const scale = seat && lead ? box.width / lead.width : 0.5;
    // La mascota del chat aparece cuando llega su copia: nunca se ven dos.
    if (seat) seat.animate([{ opacity: 0 }, { opacity: 0, offset: 0.8 }, { opacity: 1 }], timing);
    copy.animate([
      { transform: 'none', opacity: 1 },
      { opacity: 1, offset: 0.8 },
      { transform: `translate(${x}px, ${y}px) scale(${scale})`, opacity: 0 },
    ], { ...timing, fill: 'forwards' }).finished.catch(() => {}).finally(() => copy.remove());
  };
  requestAnimationFrame(travel);
}
