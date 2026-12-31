// Propuesta del bot sobre una hoja (#1248): qué celdas cambian y qué filas se añaden o se quitan, comparando con
// lo que se le envió. Decidir es siempre de la persona; si algo cambió entretanto hay conflicto y no se toca.
import { spreadsheetCellName, SPREADSHEET_HISTORY_LIMIT, type SheetComment, type SpreadsheetDraft } from './spreadsheet-draft.ts';
import { plainNotes } from './proposal-notes.ts';
import { formulaNotes, formulaRows } from './sheet-formula.ts';

export type SheetChangeStatus = 'pending' | 'accepted' | 'rejected';
/** Vacía únicamente la propuesta pegada que se llegó a revisar, no una pegada después. */
export function clearReviewedPaste(current: string, reviewed: string): string {
  return reviewed && current === reviewed ? '' : current;
}
interface Base { id: number; status: SheetChangeStatus; /** Su fila ya no está en la hoja. */ lost?: boolean }
/** Las filas son siempre las de la hoja de ahora: se corrigen al añadir o quitar otras. */
export type SheetChange =
  | (Base & { kind: 'cell'; row: number; column: number; before: string; after: string })
  /** Se añade delante de la fila `row`. */
  | (Base & { kind: 'insert'; row: number; cells: string[] })
  | (Base & { kind: 'remove'; row: number; cells: string[] });
/** `open`: se puede decidir. `conflict`: lo que hay ya no es lo que el bot leyó. `done`: decidido, o ya está así. */
export type SheetChangeState = 'open' | 'conflict' | 'done';
type Rows = readonly (readonly string[])[];

const trimmed = (row: readonly string[]) => { let end = row.length; while (end && !row[end - 1]) end -= 1; return row.slice(0, end); };
const rowKey = (row: readonly string[]) => trimmed(row).join('\u0001');
export const sameRow = (a: readonly string[], b: readonly string[]) => rowKey(a) === rowKey(b);

/** Al mover filas, las fórmulas de cada una apuntan a otro número: no por eso es otra fila. */
const loose = (value: string) => (value.startsWith('=') ? value.replace(/\d+/g, '#') : value);
/** Cuánto se parecen dos filas, de 0 a 1,5. La primera columna suele decir de qué va. */
function likeness(a: readonly string[], b: readonly string[]): number {
  const [left, right] = [trimmed(a), trimmed(b)];
  if (!left.length || !right.length) return 0.3;
  let equal = 0;
  let filled = 0;
  for (let i = 0; i < Math.max(left.length, right.length); i += 1) {
    if (!left[i] && !right[i]) continue;
    filled += 1;
    if (left[i] && right[i] && loose(left[i]) === loose(right[i])) equal += 1;
  }
  return equal / filled + (left[0] && left[0] === right[0] ? 0.5 : 0);
}
const ALIKE = 0.3;
/** Con más combinaciones que estas no se busca el mejor reparto: se emparejan en orden. */
const MAX_COMPARED = 60_000;

/** Qué fila de `from` es cada una de `to`: pares en orden, sin cruces. Lo que no sale se añadió o se quitó. */
export function alignRows(from: Rows, to: Rows): [number, number][] {
  const pairs: [number, number][] = [];
  const keysA = from.map(rowKey);
  const keysB = to.map(rowKey);

  /** Filas que solo están una vez en cada lado, en el mismo orden: sirven de mojones. */
  function anchors(a0: number, a1: number, b0: number, b1: number, keyA: (i: number) => string, keyB: (j: number) => string): [number, number][] {
    const once = (start: number, end: number, key: (i: number) => string) => {
      const found = new Map<string, number>();
      for (let i = start; i < end; i += 1) { const k = key(i); if (k) found.set(k, found.has(k) ? -1 : i); }
      return found;
    };
    const right = once(b0, b1, keyB);
    const both: [number, number][] = [];
    for (const [key, i] of once(a0, a1, keyA)) { const j = right.get(key); if (i >= 0 && j !== undefined && j >= 0) both.push([i, j]); }
    // La serie creciente más larga: lo que cambió de sitio no puede ser mojón.
    const tails: number[] = [];
    const previous = new Array<number>(both.length).fill(-1);
    both.forEach(([, j], index) => {
      let low = 0;
      let high = tails.length;
      while (low < high) { const mid = (low + high) >> 1; if (both[tails[mid]][1] < j) low = mid + 1; else high = mid; }
      previous[index] = low ? tails[low - 1] : -1;
      tails[low] = index;
    });
    const chain: [number, number][] = [];
    for (let index = tails.at(-1) ?? -1; index >= 0; index = previous[index]) chain.push(both[index]);
    return chain.reverse();
  }

  /** Lo que queda sin mojones: el reparto en que más se parecen. */
  function compare(a0: number, a1: number, b0: number, b1: number) {
    const [n, m] = [a1 - a0, b1 - b0];
    if (!n || !m) return;
    if (n * m > MAX_COMPARED) {
      for (let i = 0; i < Math.min(n, m); i += 1) pairs.push([a0 + i, b0 + i]);
      return;
    }
    const best = Array.from({ length: n + 1 }, () => new Float64Array(m + 1));
    const score = Array.from({ length: n }, (_, i) => Float64Array.from({ length: m }, (_, j) => likeness(from[a0 + i], to[b0 + j])));
    for (let i = n - 1; i >= 0; i -= 1) for (let j = m - 1; j >= 0; j -= 1) {
      const pair = score[i][j] >= ALIKE ? score[i][j] + best[i + 1][j + 1] : -1;
      best[i][j] = Math.max(pair, best[i + 1][j], best[i][j + 1]);
    }
    let [i, j, fromA, fromB] = [0, 0, 0, 0];
    // Tantas filas de más a un lado como al otro: son las mismas, cambiadas enteras.
    const gap = (toA: number, toB: number) => { if (toA - fromA === toB - fromB) while (fromA < toA) pairs.push([a0 + fromA++, b0 + fromB++]); };
    while (i < n && j < m) {
      if (score[i][j] >= ALIKE && best[i][j] === score[i][j] + best[i + 1][j + 1]) {
        gap(i, j);
        pairs.push([a0 + i, b0 + j]);
        [fromA, fromB] = [++i, ++j];
      } else if (best[i][j] === best[i + 1][j]) i += 1;
      else j += 1;
    }
    gap(n, m);
  }

  function walk(a0: number, a1: number, b0: number, b1: number, step: 0 | 1 | 2) {
    while (a0 < a1 && b0 < b1 && keysA[a0] === keysB[b0]) pairs.push([a0++, b0++]);
    let tail = 0;
    while (a0 < a1 - tail && b0 < b1 - tail && keysA[a1 - 1 - tail] === keysB[b1 - 1 - tail]) tail += 1;
    const [endA, endB] = [a1 - tail, b1 - tail];
    if (a0 < endA && b0 < endB) {
      const found = step === 0 ? anchors(a0, endA, b0, endB, (i) => keysA[i], (j) => keysB[j])
        : step === 1 ? anchors(a0, endA, b0, endB, (i) => from[i][0] ?? '', (j) => to[j][0] ?? '') : [];
      if (step === 2) compare(a0, endA, b0, endB);
      else {
        let [i, j] = [a0, b0];
        const next = (step + 1) as 1 | 2;
        for (const [a, b] of found) { walk(i, a, j, b, next); pairs.push([a, b]); [i, j] = [a + 1, b + 1]; }
        walk(i, endA, j, endB, next);
      }
    }
    for (let i = 0; i < tail; i += 1) pairs.push([endA + i, endB + i]);
  }
  walk(0, from.length, 0, to.length, 0);
  return pairs;
}

/** Diferencias entre la hoja que leyó el bot y la que devuelve, en orden de lectura. */
export function sheetChanges(base: Rows, proposed: Rows): SheetChange[] {
  const changes: SheetChange[] = [];
  let id = 1;
  const width = Math.max(0, ...base.slice(0, 1).map((row) => row.length));
  const insert = (row: number, cells: readonly string[]) => {
    const filled = [...cells, ...Array<string>(Math.max(0, width - cells.length)).fill('')];
    changes.push({ id: id++, kind: 'insert', row, cells: filled, status: 'pending' });
  };
  let [i, j] = [0, 0];
  for (const [a, b] of [...alignRows(base, proposed), [base.length, proposed.length]]) {
    for (; i < a; i += 1) changes.push({ id: id++, kind: 'remove', row: i, cells: [...base[i]], status: 'pending' });
    for (; j < b; j += 1) insert(a, proposed[j]);
    if (a === base.length) break;
    for (let column = 0; column < Math.max(base[a].length, proposed[b].length); column += 1) {
      const [before, after] = [base[a][column] ?? '', proposed[b][column] ?? ''];
      if (before !== after) changes.push({ id: id++, kind: 'cell', row: a, column, before, after, status: 'pending' });
    }
    [i, j] = [a + 1, b + 1];
  }
  return changes;
}

/** Lleva los cambios de una hoja a otra versión de ella: a cada fila, esté donde esté ahora. */
export function realignChanges(changes: readonly SheetChange[], from: Rows, to: Rows): SheetChange[] {
  if (from === to || !changes.length) return [...changes];
  const place = new Map(alignRows(from, to));
  const taken = new Set(place.values());
  // Tras qué fila cae cada hueco de la hoja de antes.
  const gapAt: number[] = [0];
  for (let row = 0; row < from.length; row += 1) { const now = place.get(row); gapAt.push(now === undefined ? gapAt[row] : now + 1); }
  return changes.map((change): SheetChange => {
    if (change.lost || change.status !== 'pending') return change;
    if (change.kind === 'insert') {
      // Al principio de la hoja, o tras la fila que la precede. Si ya se puso, no se propone otra vez.
      let row = gapAt[Math.min(change.row, from.length)];
      for (let at = row; at < to.length && !taken.has(at); at += 1) {
        if (sameRow(to[at], change.cells)) { taken.add(at); return { ...change, row: at, status: 'accepted' }; }
      }
      return { ...change, row };
    }
    const row = place.get(change.row);
    if (row !== undefined) return { ...change, row };
    // Una fila que se quería quitar y ya no está no es un problema.
    return change.kind === 'remove' ? { ...change, status: 'accepted' } : { ...change, lost: true };
  });
}

/** La propuesta `proposed`, hecha sobre `base` (lo enviado), sobre la hoja `current` de ahora. */
export const sheetProposal = (current: Rows, proposed: Rows, base: Rows = current): SheetChange[] =>
  realignChanges(sheetChanges(base, proposed), base, current);

export function sheetChangeState(change: SheetChange, rows: Rows): SheetChangeState {
  if (change.status !== 'pending') return 'done';
  if (change.lost) return 'conflict';
  if (change.kind === 'insert') return 'open';
  if (change.kind === 'remove') return rows[change.row] && sameRow(rows[change.row], change.cells) ? 'open' : 'conflict';
  const now = rows[change.row]?.[change.column] ?? '';
  return !rows[change.row] ? 'conflict' : now === change.before ? 'open' : now === change.after ? 'done' : 'conflict';
}

/** Los comentarios van con sus filas cuando estas se mueven. */
export function moveComments(comments: SheetComment[], move: (row: number) => number): SheetComment[] {
  return comments.map((comment) => {
    const range = comment.range.replace(/([A-Z]+)(\d+)/g, (_, column: string, row: string) => `${column}${move(Number(row) - 1) + 1}`);
    return range === comment.range ? comment : { ...comment, range, quote: comment.quote === comment.range ? range : comment.quote };
  });
}

/** Los comentarios de una hoja, en otra versión de ella. */
export function realignComments(comments: SheetComment[], from: Rows, to: Rows): SheetComment[] {
  if (!comments.length || from === to) return comments;
  const place = new Map(alignRows(from, to));
  return moveComments(comments, (row) => place.get(row) ?? row);
}

/**
 * Decide a la vez los cambios `ids`. Rechazar no toca la hoja. Aceptar guarda antes el estado en el historial y
 * deja sin tocar lo que esté en conflicto, que sigue pendiente.
 */
export function decideSheetChanges(draft: SpreadsheetDraft, changes: readonly SheetChange[], ids: readonly number[], accept: boolean): { draft: SpreadsheetDraft; changes: SheetChange[] } {
  const wanted = new Set(ids);
  if (!accept) return { draft, changes: changes.map((change) => (wanted.has(change.id) && change.status === 'pending' ? { ...change, status: 'rejected' } : change)) };
  const chosen = changes.filter((change) => wanted.has(change.id) && sheetChangeState(change, draft.rows) === 'open');
  if (!chosen.length) return { draft, changes: [...changes] };
  const taken = new Set(chosen.map((change) => change.id));
  const width = Math.max(0, ...chosen.map((change) => (change.kind === 'cell' ? change.column + 1 : change.kind === 'insert' ? change.cells.length : 0)));
  const fill = (row: readonly string[]) => [...row, ...Array<string>(Math.max(0, width - row.length)).fill('')];
  const table = draft.rows.map(fill);
  const removed = new Set<number>();
  const inserts = new Map<number, SheetChange[]>();
  for (const change of changes) {
    if (taken.has(change.id)) {
      if (change.kind === 'cell') table[change.row][change.column] = change.after;
      if (change.kind === 'remove') removed.add(change.row);
    }
    if (change.kind === 'insert' && change.status === 'pending') { const here = inserts.get(change.row); if (here) here.push(change); else inserts.set(change.row, [change]); }
  }
  const rows: string[][] = [];
  const place: number[] = [];
  const insertAt = new Map<number, number>();
  for (let row = 0; row <= table.length; row += 1) {
    for (const change of inserts.get(row) ?? []) {
      insertAt.set(change.id, rows.length);
      if (taken.has(change.id) && change.kind === 'insert') rows.push(fill(change.cells));
    }
    place.push(rows.length);
    if (row < table.length && !removed.has(row)) rows.push(table[row]);
  }
  const label = chosen.length > 1 ? `Antes de aceptar ${chosen.length} cambios del bot` : `Antes de aceptar propuesta en ${sheetChangeName(chosen[0])}`;
  const moves = removed.size > 0 || chosen.some((change) => change.kind === 'insert');
  return {
    draft: {
      ...draft, rows,
      comments: moves ? moveComments(draft.comments, (row) => Math.min(place[row] ?? row, Math.max(0, rows.length - 1))) : draft.comments,
      revisions: [...draft.revisions, { id: draft.nextRevisionId, rows: draft.rows.map((row) => [...row]), label }].slice(-SPREADSHEET_HISTORY_LIMIT),
      nextRevisionId: draft.nextRevisionId + 1,
    },
    changes: changes.map((change): SheetChange => {
      const row = change.lost ? change.row : insertAt.get(change.id) ?? place[change.row] ?? change.row;
      if (taken.has(change.id)) return { ...change, row, status: 'accepted' };
      // La fila se ha ido: lo que quedara por cambiar en ella ya no tiene sitio.
      const lost = change.lost || (change.kind === 'cell' && change.status === 'pending' && removed.has(change.row));
      return { ...change, row, ...(lost ? { lost } : {}) };
    }),
  };
}

/** Cómo se llama un cambio: la celda, o la fila que se añade o se quita. */
export function sheetChangeName(change: SheetChange): string {
  if (change.kind === 'cell') return change.lost ? 'una fila que ya no está' : spreadsheetCellName(change.row, change.column);
  if (change.kind === 'remove') return `fila ${change.row + 1}`;
  return change.row ? `fila nueva tras la ${change.row}` : 'fila nueva al principio';
}

export interface StrandedFormula { name: string; /** La fila más baja a la que mira. */ look: number }
/**
 * Fórmulas que, aceptados los cambios que se pueden aceptar de `changes`, mirarían a otra fila que ahora: las filas se
 * mueven y su texto no. Las que el bot también cambia no cuentan: ya las trae ajustadas. De la que mira más abajo a la
 * que menos.
 */
export function strandedFormulas(rows: Rows, changes: readonly SheetChange[]): StrandedFormula[] {
  const open = changes.filter((change) => sheetChangeState(change, rows) === 'open');
  if (!open.some((change) => change.kind !== 'cell')) return [];
  const step = new Int32Array(rows.length + 2);
  const removed = new Set<number>();
  const handled = new Set<string>();
  for (const change of open) {
    if (change.kind === 'cell') handled.add(`${change.row}:${change.column}`);
    else if (change.kind === 'insert') step[Math.min(change.row, rows.length)] += 1;
    else { removed.add(change.row); step[change.row + 1] -= 1; }
  }
  for (let row = 1; row < step.length; row += 1) step[row] += step[row - 1];
  return formulaRows(rows)
    .filter(({ row, column, looks }) => !removed.has(row) && !handled.has(`${row}:${column}`) && looks.some((look) => look < rows.length && (step[look] !== 0 || removed.has(look))))
    .map(({ row, column, looks }) => ({ name: spreadsheetCellName(row, column), look: Math.max(...looks) }))
    .sort((a, b) => b.look - a.look);
}

/** Lo que un cambio trae y no salta a la vista, junto a él y al aceptarlos todos. */
export function sheetChangeNotes(change: SheetChange, rows: Rows, stranded: readonly StrandedFormula[], commented: readonly ({ top: number; bottom: number } | undefined)[] = []): string[] {
  if (change.kind === 'cell') return [...plainNotes(change.before, change.after), ...formulaNotes(change.before, change.after)];
  if (sheetChangeState(change, rows) !== 'open') return [];
  const notes = change.kind === 'insert' ? change.cells.flatMap((value, column) =>
    [...plainNotes('', value), ...formulaNotes('', value)].map((note) => `${spreadsheetCellName(0, column).replace(/\d+$/, '')}: ${note}`)) : [];
  let [low, high] = [0, stranded.length];
  while (low < high) { const mid = (low + high) >> 1; if (stranded[mid].look >= change.row) low = mid + 1; else high = mid; }
  if (low) {
    const names = stranded.slice(0, Math.min(low, low > 4 ? 3 : 4)).map((item) => item.name).join(', ');
    const which = low > 4 ? `${names} y ${low - 3} más` : names;
    notes.push(low === 1 ? `La fórmula de ${which} mira a filas que se mueven y no se ajusta sola: repásala después.`
      : `${low} fórmulas (${which}) miran a filas que se mueven y no se ajustan solas: repásalas después.`);
  }
  if (change.kind === 'remove' && commented.some((box) => box && change.row >= box.top && change.row <= box.bottom)) notes.push('Tiene un comentario tuyo: pasará a la fila que ocupe su sitio.');
  return notes;
}
