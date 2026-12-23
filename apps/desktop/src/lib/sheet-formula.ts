// Resultado de las fórmulas sencillas de una hoja, solo para enseñarlo junto a una propuesta (#1248). Aquí no se
// ejecuta nada: se leen números, celdas, + - * / y unas pocas funciones. Ante cualquier duda (otra función, un
// número que puede leerse de dos maneras, un texto) no hay resultado, en vez de uno inventado.

export type CellReader = (row: number, column: number) => string | undefined;

export const looksLikeFormula = (text: string) => text.startsWith('=') && text.length > 1;

const PLAIN = /^[+-]?(?:\d+(?:[.,]\d+)?|[.,]\d+)$/;
/** «1.200» son mil doscientos o uno con dos: no se adivina. */
const AMBIGUOUS = /^[+-]?[1-9]\d{0,2}[.,]\d{3}$/;
const FUNCTIONS: Record<string, (values: number[]) => number | undefined> = {
  SUM: (v) => v.reduce((a, b) => a + b, 0),
  AVERAGE: (v) => (v.length ? v.reduce((a, b) => a + b, 0) / v.length : undefined),
  MIN: (v) => v.reduce((a, b) => Math.min(a, b), v[0] ?? 0),
  MAX: (v) => v.reduce((a, b) => Math.max(a, b), v[0] ?? 0),
  COUNT: (v) => v.length,
};
const ALIASES: Record<string, string> = { SUMA: 'SUM', PROMEDIO: 'AVERAGE', CONTAR: 'COUNT' };
const TOKEN = /\s*(?:(\$?[A-Za-z]{1,3}\$?[1-9]\d{0,6})(?![\w(.])|([A-Za-zÁ-ú]+)(?=\()|(\d+(?:\.\d+)?)|([-+*/():;,]))/y;
/** Más de esto no se calcula mientras se pinta la hoja. */
const MAX_STEPS = 30_000;
const MAX_DEPTH = 60;

class Unknown extends Error {}
const giveUp = (): never => { throw new Unknown(); };

function place(ref: string): { row: number; column: number } {
  const [, letters, digits] = /^\$?([A-Z]+)\$?(\d+)$/.exec(ref.toUpperCase())!;
  return { row: Number(digits) - 1, column: [...letters].reduce((n, letter) => n * 26 + letter.charCodeAt(0) - 64, 0) - 1 };
}

/** Lo que da la fórmula `text`, o nada si no se sabe seguro. */
export function formulaResult(text: string, read: CellReader): number | undefined {
  if (!looksLikeFormula(text)) return undefined;
  const known = new Map<string, number>();
  const busy = new Set<string>();
  let steps = 0;

  /** Número de una celda. Vacía vale 0; en un rango, lo que no es un número no cuenta (`undefined`). */
  function cell(row: number, column: number, depth: number, inRange: boolean): number | undefined {
    if (++steps > MAX_STEPS) giveUp();
    const raw = read(row, column);
    if (raw === undefined) return giveUp();
    const value = raw.trim();
    if (looksLikeFormula(value)) {
      const key = `${row}:${column}`;
      const had = known.get(key);
      if (had !== undefined) return had;
      if (busy.has(key) || depth >= MAX_DEPTH) giveUp();
      busy.add(key);
      const result = evaluate(value.slice(1), depth + 1);
      busy.delete(key);
      known.set(key, result);
      return result;
    }
    if (!value) return inRange ? undefined : 0;
    if (PLAIN.test(value) && !AMBIGUOUS.test(value)) return Number(value.replace(',', '.'));
    // Un rótulo se salta en un rango, pero «10 €» o «1.200» son cantidades que no sabemos leer.
    return inRange && !/\d/.test(value) ? undefined : giveUp();
  }

  function evaluate(source: string, depth: number): number {
    // «SUMA(2,5)» puede ser dos números o uno con decimales.
    if (/\d,\d/.test(source)) giveUp();
    const tokens: { kind: 'ref' | 'name' | 'number' | 'sign'; text: string }[] = [];
    TOKEN.lastIndex = 0;
    const end = source.trimEnd().length;
    while (TOKEN.lastIndex < end) {
      const match = TOKEN.exec(source);
      if (!match) return giveUp();
      if (tokens.push(match[1] ? { kind: 'ref', text: match[1] } : match[2] ? { kind: 'name', text: match[2].toUpperCase() }
        : match[3] ? { kind: 'number', text: match[3] } : { kind: 'sign', text: match[4] }) > 400) giveUp();
    }
    let at = 0;
    let nested = 0;
    const sign = (...options: string[]) => (tokens[at]?.kind === 'sign' && options.includes(tokens[at].text) ? tokens[at++].text : undefined);
    const sum = (): number => {
      if (++nested > 100) giveUp();
      let total = product();
      for (let op = sign('+', '-'); op; op = sign('+', '-')) total = op === '+' ? total + product() : total - product();
      nested -= 1;
      return total;
    };
    const product = (): number => {
      let total = factor();
      for (let op = sign('*', '/'); op; op = sign('*', '/')) total = op === '*' ? total * factor() : total / factor();
      return total;
    };
    const factor = (): number => {
      let negative = false;
      for (let op = sign('+', '-'); op; op = sign('+', '-')) if (op === '-') negative = !negative;
      const value = single();
      return negative ? -value : value;
    };
    const single = (): number => {
      if (sign('(')) { const value = sum(); return sign(')') ? value : giveUp(); }
      const token = tokens[at++];
      if (token?.kind === 'number') return Number(token.text);
      if (token?.kind === 'ref') { const { row, column } = place(token.text); return cell(row, column, depth, false) ?? 0; }
      const run = token?.kind === 'name' ? FUNCTIONS[ALIASES[token.text] ?? token.text] : undefined;
      if (!run || !sign('(')) return giveUp();
      const values: number[] = [];
      do {
        if (tokens[at]?.kind === 'ref' && tokens[at + 1]?.text === ':') {
          const [from, to] = [tokens[at], tokens[at + 2]];
          if (to?.kind !== 'ref') giveUp();
          at += 3;
          const [a, b] = [place(from.text), place(to.text)];
          for (let row = Math.min(a.row, b.row); row <= Math.max(a.row, b.row); row += 1) {
            for (let column = Math.min(a.column, b.column); column <= Math.max(a.column, b.column); column += 1) {
              const value = cell(row, column, depth, true);
              if (value !== undefined) values.push(value);
            }
          }
        } else if (tokens[at]?.kind === 'ref' && [',', ';', ')'].includes(tokens[at + 1]?.text)) {
          const { row, column } = place(tokens[at++].text);
          const value = cell(row, column, depth, true);
          if (value !== undefined) values.push(value);
        } else values.push(sum());
      } while (sign(',', ';'));
      return sign(')') ? run(values) ?? giveUp() : giveUp();
    };
    const result = sum();
    return at === tokens.length && Number.isFinite(result) ? result : giveUp();
  }

  try { return evaluate(text.slice(1), 0); } catch (error) {
    if (error instanceof Unknown) return undefined;
    throw error;
  }
}

const format = new Intl.NumberFormat('es-ES', { maximumFractionDigits: 6 });
/** Un resultado para leerlo; redondeado, lleva «≈». */
export function shownResult(value: number): string {
  const rounded = Number(value.toFixed(6));
  return `${Math.abs(rounded - value) > 1e-9 ? '≈ ' : ''}${format.format(rounded === 0 ? 0 : rounded)}`;
}

/** Funciones, otros libros (`[libro.xlsx]`) y direcciones que, en otro programa, piden o abren algo de fuera. */
const OUTSIDE = /\b(?:WEBSERVICE|SERVICIOWEB|HYPERLINK|HIPERVINCULO|IMPORT\w+|IMAGE|IMAGEN|RTD|DDE|FILTERXML)\s*\(|\||\[|\\\\|:\/\//i;
export function formulaNotes(before: string, after: string): string[] {
  if (!looksLikeFormula(after)) return looksLikeFormula(before) && after ? ['Deja de ser una fórmula: queda el texto tal cual.'] : [];
  const notes: string[] = [];
  if (before && !looksLikeFormula(before)) notes.push('Pasa a ser una fórmula.');
  if (OUTSIDE.test(after) && !OUTSIDE.test(before)) notes.push('Puede pedir o abrir algo de fuera si la guardas como fórmula y la abres en otro programa.');
  return notes;
}

/** Las filas a las que mira cada fórmula de la hoja: al mover filas, su texto no se ajusta solo. */
export function formulaRows(rows: readonly (readonly string[])[]): { row: number; column: number; looks: number[] }[] {
  const found: { row: number; column: number; looks: number[] }[] = [];
  rows.forEach((cells, row) => cells.forEach((value, column) => {
    if (!looksLikeFormula(value)) return;
    const looks = [...value.matchAll(/\$?\b[A-Za-z]{1,3}\$?([1-9]\d{0,6})\b(?!\()/g)].map((match) => Number(match[1]) - 1);
    if (looks.length) found.push({ row, column, looks });
  }));
  return found;
}
