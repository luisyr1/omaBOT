// Lo que un cambio propuesto hace con el formato (#1248). El documento enseña las propuestas con su
// aspecto y sin signos, así que lo que un signo cambia y no se ve en el texto se dice aquí con palabras.

import { lookalikeNotes, revealAddress } from './hidden-text.ts';
import { formatLines, lineIndexAt, readFormat, type FormatLine } from './document-format.ts';

export interface TextChange { start: number; removed: string; inserted: string }

/** El trozo del documento que decide el formato de un cambio, antes y después, y dónde cae en él. */
export interface ChangeScope { at: number; before: string; after: string }

const FENCE = /^\s*`{3,}/m;

/**
 * Sus bloques y los de los lados; una valla puede cambiar todo lo que sigue. Sin `text`, o si el
 * cambio ya no encaja en él, se lee suelto.
 */
export function changeScope({ start, removed, inserted }: TextChange, text?: string): ChangeScope {
  const end = start + removed.length;
  if (text === undefined || text.slice(start, end) !== removed) return { at: 0, before: removed, after: inserted };
  const lines = formatLines(text);
  const edge = (offset: number, by: 1 | -1) => {
    let i = lineIndexAt(lines, offset);
    while (lines[i + by]?.group === lines[i].group) i += by;
    return i;
  };
  const from = lines[edge(Math.max(0, start - 1), -1)].start;
  const next = lines[edge(end, 1) + 1];
  const last = next && !FENCE.test(removed) && !FENCE.test(inserted) ? lines[edge(next.start, 1)] : undefined;
  const to = last ? last.start + last.text.length + last.eol.length : text.length;
  return { at: start - from, before: text.slice(from, to), after: text.slice(from, start) + inserted + text.slice(end, to) };
}

type Style = 'strong' | 'em' | 'code';
const STYLES: [Style, string][] = [['strong', 'negrita'], ['em', 'cursiva'], ['code', 'código']];
const HAS: Record<Style, number> = { strong: 1, em: 2, code: 4 };

interface Word { text: string; /** Formato de cada letra. */ styles: number[]; block: string; level: number; line: number; /** Sitio en el texto que se ve. */ from: number; to: number }
interface Look { shown: string; words: Word[]; links: { label: string; url: string }[]; signs: Record<'em' | 'ul' | 'rule', Set<string>> }

const blockName = (block: string) => (/^h\d$/.test(block) ? `título ${block[1]}` : ({ ul: 'lista con viñetas', ol: 'lista numerada', quote: 'cita', code: 'bloque de código',
  thead: 'cabecera de tabla', trow: 'fila de tabla', fence: 'línea que abre o cierra código', tsep: 'tabla', rule: 'separador' } as Record<string, string>)[block] ?? 'texto normal');

/** Un `_` suelto es un signo más: `uno_` y `uno` son la misma palabra. */
const WORDS = /\s+|[\p{L}\p{N}\p{M}]+|[^\s\p{L}\p{N}\p{M}]/gu;

/** Lo que se ve de unas líneas ya sin signos, y los signos que no se notan en su aspecto. */
function lookOf(lines: readonly FormatLine[]): Look {
  const look: Look = { shown: '', words: [], links: [], signs: { em: new Set(), ul: new Set(), rule: new Set() } };
  for (const [index, line] of lines.entries()) {
    const literal = line.block === 'fence' || line.block === 'tsep';
    const styles = new Array<number>(line.text.length).fill(0);
    const hidden = new Array<boolean>(line.text.length).fill(false);
    for (const { from, to, kind, url } of line.spans) {
      if (kind === 'link') look.links.push({ label: line.text.slice(from, to), url: url ?? '' });
      else if (kind !== 'mark') for (let i = from; i < to; i++) styles[i] |= HAS[kind];
      else if (!literal) {
        for (let i = from; i < to; i++) hidden[i] = true;
        if (to - from === 1 && '*_'.includes(line.text[from])) look.signs.em.add(line.text[from]);
      }
    }
    if (line.block === 'ul') look.signs.ul.add(line.text.slice(line.lead).trimStart()[0]);
    if (line.block === 'rule') { look.signs.rule.add(line.text.trim()); hidden.fill(true); }
    // El número de una lista sí se ve.
    if (line.block === 'ol') hidden.fill(false, line.lead, line.prefix);
    if (line.block === 'ul' || line.block === 'ol') hidden.fill(true, 0, line.lead);
    let text = '';
    const kept: number[] = [];
    for (let i = 0; i < line.text.length; i++) if (!hidden[i]) { text += line.text[i]; kept.push(styles[i]); }
    const level = line.block === 'quote' ? line.text.slice(0, line.prefix).split('>').length : line.indent;
    const base = look.shown.length;
    let at = 0;
    for (const piece of text.match(WORDS) ?? []) {
      if (piece.trim()) look.words.push({ text: piece, styles: kept.slice(at, at + piece.length), block: line.block, level, line: index, from: base + at, to: base + at + piece.length });
      at += piece.length;
    }
    look.shown += `${text}\n`;
  }
  return look;
}

const without = (a: Set<string>, b: Set<string>) => [...a].filter((sign) => !b.has(sign));
const quote = (text: string) => { const line = text.trim().replace(/\s+/g, ' '); return `«${line.length > 60 ? `${line.slice(0, 60)}…` : line}»`; };

const sameWord = (a: Word, b: Word) => a.text === b.text && a.block === b.block && a.level === b.level && a.styles.every((style, i) => style === b.styles[i]);

/** Parejas de palabras que siguen, sin las que tampoco cambian de formato. `null` si son demasiadas. */
function keptWords(a: Word[], b: Word[]): [Word, Word][] | null {
  let head = 0;
  while (head < a.length && head < b.length && sameWord(a[head], b[head])) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && sameWord(a[a.length - 1 - tail], b[b.length - 1 - tail])) tail += 1;
  const [before, after] = [a.slice(head, a.length - tail), b.slice(head, b.length - tail)];
  if (before.length * after.length > 250_000) return null;
  const width = after.length + 1;
  const common = new Uint16Array((before.length + 1) * width);
  for (let i = before.length - 1; i >= 0; i--) for (let j = after.length - 1; j >= 0; j--) {
    common[i * width + j] = before[i].text === after[j].text ? common[(i + 1) * width + j + 1] + 1 : Math.max(common[(i + 1) * width + j], common[i * width + j + 1]);
  }
  const pairs: [Word, Word][] = [];
  for (let i = 0, j = 0; i < before.length && j < after.length;) {
    if (before[i].text === after[j].text) pairs.push([before[i++], after[j++]]);
    else if (common[(i + 1) * width + j] >= common[i * width + j + 1]) i += 1;
    else j += 1;
  }
  return pairs;
}

function linkNotes(before: Look['links'], after: Look['links'], reveal: (text: string) => string): string[] {
  const address = (url: string) => reveal(revealAddress(url));
  const key = ({ label, url }: { label: string; url: string }) => `${label}\u0000${url}`;
  if (before.map(key).join('\u0001') === after.map(key).join('\u0001')) return [];
  const notes: string[] = [];
  const count = (list: Look['links'], url: string) => list.filter((link) => link.url === url).length;
  const left = before.map(key);
  const to = (link: Look['links'][number]) => `El enlace ${quote(reveal(link.label))} lleva a ${address(link.url)}`;
  for (const link of after) {
    const at = left.indexOf(key(link));
    if (at >= 0) { left.splice(at, 1); continue; }
    notes.push(count(before, link.url) ? to(link) : `Enlace nuevo: ${address(link.url)}`);
  }
  for (const link of before) {
    if (!left.includes(key(link))) continue;
    if (!count(after, link.url)) notes.push(`Enlace que se quita: ${address(link.url)}`);
    else if (count(after, link.url) < count(before, link.url)) notes.push(`Deja de ser un enlace: ${quote(reveal(link.label))}, que llevaba a ${address(link.url)}`);
  }
  // Los mismos enlaces en otro orden: el texto puede ser igual y llevar a otra parte.
  return [...new Set(notes.length ? notes : after.map(to))];
}

/** Líneas en blanco de un trozo. Lo que hay tras el último salto no es otra línea. */
const blankLines = (lines: readonly FormatLine[]) => lines.filter((line) => !line.text.trim() && (line.text || line.eol)).length;

/** Lo que el cambio hace y no se nota al verlo con formato. `reveal` escribe lo que no se ve. */
export function formatNotes(change: TextChange, scope: ChangeScope, reveal: (text: string) => string = (text) => text): string[] {
  const [old, fresh] = [readFormat(scope.before), readFormat(scope.after)];
  const [before, after] = [lookOf(old), lookOf(fresh)];
  const notes = [...linkNotes(before.links, after.links, reveal), ...lookalikeNotes(change.removed, change.inserted)];
  const kept = keptWords(before.words, after.words);
  if (!kept) notes.push('El cambio es largo: repasa también sus títulos, listas, negritas y cursivas.');
  // Las palabras seguidas con el mismo cambio se dicen juntas.
  const say = (told: (a: Word, b: Word) => string | null, phrase: (kind: string, text: string) => string) => {
    const groups: { kind: string; from: Word; to: Word }[] = [];
    let last: (typeof groups)[number] | undefined;
    for (const [a, b] of kept ?? []) {
      const kind = told(a, b);
      if (last && last.kind === kind && b.line === last.to.line && !after.shown.slice(last.to.to, b.from).trim()) last.to = b;
      else {
        last = kind === null ? undefined : { kind, from: b, to: b };
        if (last) groups.push(last);
      }
    }
    for (const { kind, from, to } of groups) notes.push(phrase(kind, quote(reveal(after.shown.slice(from.from, to.to)))));
  };
  for (const [style, name] of STYLES) {
    const has = (word: Word, i: number) => !!(word.styles[i] & HAS[style]);
    say((a, b) => (b.styles.some((_, i) => has(b, i) && !has(a, i)) ? '+' : null), (_, text) => `Pasa a ${name}: ${text}`);
    say((a, b) => (a.styles.some((_, i) => has(a, i) && !has(b, i)) ? '-' : null), (_, text) => `Deja de ir en ${name}: ${text}`);
  }
  say((a, b) => (blockName(a.block) !== blockName(b.block) ? `de ${blockName(a.block)} a ${blockName(b.block)}` : null), (kind, text) => `Pasa ${kind}: ${text}`);
  say((a, b) => (a.block === b.block && a.level !== b.level ? 'nivel' : null), (_, text) => `Cambia de nivel: ${text}`);
  // Un texto entero que se pone o se quita ya se ve con sus líneas en blanco.
  const whole = (!change.removed && change.inserted.trim()) || (!change.inserted && change.removed.trim());
  const blanks = whole ? 0 : blankLines(fresh) - blankLines(old);
  if (blanks) notes.push(`Se ${blanks > 0 ? 'añade' : 'quita'}${Math.abs(blanks) === 1 ? ' una línea' : `n ${Math.abs(blanks)} líneas`} en blanco`);
  const spaces = change.removed.replace(/\s+/g, '') === change.inserted.replace(/\s+/g, '');
  if (spaces && !blanks) notes.push('Solo cambian espacios o saltos de línea.');
  else if (spaces) { /* Ya está dicho. */ }
  else if (change.removed) {
    for (const kind of ['em', 'ul', 'rule'] as const) {
      const [old, fresh] = [without(before.signs[kind], after.signs[kind]), without(after.signs[kind], before.signs[kind])];
      if (old.length && fresh.length) notes.push(`Cambian los signos de Markdown, aunque se vea igual: ${fresh.join(' ')} en lugar de ${old.join(' ')}`);
    }
    if (!notes.length && before.shown === after.shown) {
      notes.push(`Cambian signos de Markdown que no se ven: ${change.inserted.trim() ? `«${reveal(change.inserted.trim())}» en lugar de ` : 'se quita '}«${reveal(change.removed.trim())}»`);
    }
  } else if (change.inserted.trim() && !notes.length && before.shown === after.shown) notes.push(`Se añaden signos de Markdown que no se ven: «${reveal(change.inserted.trim())}»`);
  return notes;
}
