// Comentarios al margen del editor de documentos: qué se marca en el texto y a qué altura va cada
// tarjeta para quedar junto al suyo sin pisar a la anterior. Solo presentación.

export interface MarkRange { start: number; end: number; id?: number; kind: 'comment' | 'change' | 'fresh' | 'held' | 'found' | 'now' | 'ask' }

/** Altura de cada tarjeta: la de su texto o, si no cabe, justo debajo de la anterior. */
export function stackCards(cards: readonly { id: number; target: number; height: number }[], gap = 10): Map<number, number> {
  const tops = new Map<number, number>();
  let free = 0;
  for (const card of [...cards].sort((a, b) => a.target - b.target || a.id - b.id)) {
    const top = Math.max(free, card.target);
    tops.set(card.id, top);
    free = top + card.height + gap;
  }
  return tops;
}
