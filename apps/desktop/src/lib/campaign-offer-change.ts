// Corte de #915: si cambia la oferta, el precio o la fecha de una campaña ya preparada,
// marca solo las piezas que mencionan el valor anterior y propone el texto nuevo.
// Nunca sustituye nada: el original y las ediciones de la persona se devuelven intactos
// y la propuesta es una copia aparte que la persona acepta o descarta. Todo es local.

import type { CampaignPiece } from './brand-campaign.ts';

export type OfferField = 'offer' | 'price' | 'date';

/** Datos comerciales que pueden aparecer literalmente en el texto de las piezas. */
export interface CampaignOffer { offer: string; price: string; date: string }

export interface OfferChange { field: OfferField; before: string; after: string }

export interface PieceText { title: string; body: string }

export type PieceOfferStatus =
  /** No menciona ningún valor cambiado: no se toca. */
  | 'unaffected'
  /** Menciona el valor anterior: hay texto nuevo propuesto. */
  | 'proposed'
  /** El original lo mencionaba, pero la edición de la persona ya no: hay que revisarla a mano. */
  | 'review_edit'
  /** Dos campos comparten valor anterior con nuevos distintos: no se propone texto, se revisa a mano. */
  | 'review_conflict';

export interface PieceOfferProposal {
  pieceId: string;
  status: PieceOfferStatus;
  /** Cambios que afectan a esta pieza (vacío si no le afecta ninguno). */
  changes: OfferChange[];
  /** Texto generado originalmente, sin tocar. */
  original: PieceText;
  /** Edición de la persona, sin tocar, si existe. */
  edited?: PieceText;
  /** Texto propuesto a partir de la edición (o del original si no hay edición). */
  proposed?: PieceText;
}

export interface OfferChangeReport {
  changes: OfferChange[];
  /** Cambios cuyo valor anterior no aparece en ninguna pieza (p. ej., un precio que antes no había). */
  unplaced: OfferChange[];
  pieces: PieceOfferProposal[];
}

const FIELDS: OfferField[] = ['offer', 'price', 'date'];

/** Campos cuyo valor cambia entre dos versiones de la oferta, ignorando espacios de los extremos. */
export function diffOffer(before: CampaignOffer, after: CampaignOffer): OfferChange[] {
  return FIELDS
    .map(field => ({ field, before: before[field].trim(), after: after[field].trim() }))
    .filter(change => change.before !== change.after);
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// Coincidencia del valor completo: «10 €» no debe casar dentro de «110 €», «1,10 €» ni
// «10,50». Un punto o una coma sueltos («Solo 10.», «10, claro») sí cierran el valor.
function valuesPattern(values: string[]): RegExp {
  const alternatives = [...new Set(values)]
    .sort((a, b) => b.length - a.length)
    .map(escapeRegExp)
    .join('|');
  return new RegExp(`(?<![\\p{L}\\p{N}]|\\p{N}[.,])(?:${alternatives})(?![\\p{L}\\p{N}]|[.,]\\p{N})`, 'gu');
}

export function mentions(text: PieceText, value: string): boolean {
  const pattern = valuesPattern([value]);
  return pattern.test(text.title) || pattern.test(text.body);
}

// Una sola pasada: el texto ya sustituido no se vuelve a buscar, así «10 → 12» y
// «12 → 15» no encadenan «10 → 15». Exige que cada valor anterior tenga un único nuevo.
function replaceValues(text: PieceText, changes: OfferChange[]): PieceText {
  const replacements = new Map(changes.map(change => [change.before, change.after]));
  const pattern = valuesPattern([...replacements.keys()]);
  const apply = (input: string) => input.replace(pattern, match => replacements.get(match) ?? match);
  return { title: apply(text.title), body: apply(text.body) };
}

// Dos campos con el mismo valor anterior y nuevos distintos: no se sabe cuál toca en cada sitio.
function hasConflict(changes: OfferChange[]): boolean {
  const afterByBefore = new Map<string, string>();
  return changes.some(change => {
    const known = afterByBefore.get(change.before);
    afterByBefore.set(change.before, change.after);
    return known !== undefined && known !== change.after;
  });
}

/**
 * Compara dos versiones de la oferta y propone texto nuevo solo para las piezas afectadas.
 * `edits` son las ediciones de la persona por id de pieza; no se modifica ningún argumento.
 */
export function proposeOfferChanges(
  pieces: CampaignPiece[],
  edits: Readonly<Record<string, PieceText>>,
  before: CampaignOffer,
  after: CampaignOffer,
): OfferChangeReport {
  // Un valor anterior vacío no se puede localizar en el texto.
  const changes = diffOffer(before, after);
  const locatable = changes.filter(change => change.before !== '');
  const placed = new Set<OfferChange>();

  const proposals = pieces.map((piece): PieceOfferProposal => {
    const original = { title: piece.title, body: piece.body };
    const editedSource = Object.hasOwn(edits, piece.id) ? edits[piece.id] : undefined;
    const edited = editedSource ? { title: editedSource.title, body: editedSource.body } : undefined;
    const current = edited ?? original;
    const inCurrent = locatable.filter(change => mentions(current, change.before));
    inCurrent.forEach(change => placed.add(change));
    if (inCurrent.length > 0 && hasConflict(inCurrent)) {
      return { pieceId: piece.id, status: 'review_conflict', changes: inCurrent, original, edited };
    }
    if (inCurrent.length > 0) {
      return { pieceId: piece.id, status: 'proposed', changes: inCurrent, original, edited, proposed: replaceValues(current, inCurrent) };
    }
    const onlyInOriginal = edited ? locatable.filter(change => mentions(original, change.before)) : [];
    onlyInOriginal.forEach(change => placed.add(change));
    if (onlyInOriginal.length > 0) {
      return { pieceId: piece.id, status: 'review_edit', changes: onlyInOriginal, original, edited };
    }
    return { pieceId: piece.id, status: 'unaffected', changes: [], original, edited };
  });

  return { changes, unplaced: changes.filter(change => !placed.has(change)), pieces: proposals };
}
