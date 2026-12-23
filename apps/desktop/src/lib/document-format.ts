// Formato del borrador mientras se escribe (#1248). El Markdown es la única fuente de verdad: aquí
// solo se dice qué tramos del texto son título, negrita, marca…, siempre como posiciones sobre él.
// Nada convierte el texto a otra cosa y vuelta, así que no hay ida y vuelta que pueda perder algo.
// El énfasis y los enlaces siguen las reglas de markdown.ts (lo comprueba document-format.test.ts).

export type InlineKind = 'mark' | 'strong' | 'em' | 'code' | 'link';
/** Tramo [from, to) dentro de su línea. `mark` son los signos de Markdown: se atenúan o se ocultan. */
export interface FormatSpan { from: number; to: number; kind: InlineKind; url?: string }
/** Pareja de signos que da énfasis a lo que hay entre `open` y `close`. */
export interface EmphasisPair { open: number; close: number; mark: '*' | '**' | '***' | '_' }

export type BlockKind = 'p' | 'blank' | 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6' | 'ul' | 'ol' | 'quote'
  | 'fence' | 'code' | 'rule' | 'thead' | 'tsep' | 'trow';

export interface FormatLine {
  /** Posición en el texto completo. */
  start: number;
  /** Texto sin el salto; `text + eol` es, letra a letra, lo que hay en el Markdown. */
  text: string;
  eol: '' | '\n' | '\r\n';
  block: BlockKind;
  /** Largo de la sangría y de la marca de bloque (`## `, `- `, `> `): el contenido empieza después. */
  lead: number;
  prefix: number;
  /** Columnas de sangría, para colgar las listas anidadas. */
  indent: number;
  spans: FormatSpan[];
  /** Celdas de una fila de tabla, con sus barras: juntas cubren la línea entera. */
  cells: { from: number; to: number }[];
  /** Número de bloque: las filas de una tabla o las líneas de un código comparten el suyo. */
  group: number;
}

// Las mismas expresiones que markdown.ts: solo http(s), y una imagen no se carga ni se enlaza.
/** Topes de `LINK` en markdown.ts: más largo, el chat no lo enlaza. */
const MAX_LABEL = 1000;
const MAX_ADDRESS = 2048;
export const LINK_URL = new RegExp(`^https?://[^\\s)]{1,${MAX_ADDRESS}}$`);
const EMPHASIS: Record<string, InlineKind[]> = { '*': ['em'], '**': ['strong'], '***': ['strong', 'em'], _: ['em'] };

type Piece = { from: number; to: number; opaque?: true; bare?: true; ambiguous?: boolean };

/** Mismo emparejamiento que `emphasis` de markdown.ts, pero anotando posiciones. */
function pairs(text: string, pieces: Piece[]): EmphasisPair[] {
  type Opener = { mark: string; at: number; previous?: Opener };
  const found: EmphasisPair[] = [];
  const stack: Opener[] = [];
  const last = new Map<string, Opener>();
  const close = (opener: Opener, at: number) => {
    for (let top = stack.pop(); top; top = stack.pop()) {
      if (top.previous) last.set(top.mark, top.previous);
      else last.delete(top.mark);
      if (top === opener) break;
    }
    found.push({ open: opener.at, close: at, mark: opener.mark as EmphasisPair['mark'] });
  };
  for (const [i, piece] of pieces.entries()) {
    if (piece.bare) {
      const url = text.slice(piece.from, piece.to);
      const end = url.at(-1);
      let cut = url.length;
      if (end === '*' || end === '_') while (url[cut - 1] === end) cut--;
      const opener = last.get(url.slice(cut));
      // Con un asterisco final que no se sabe de quién es, no se enlaza: como en el chat.
      piece.ambiguous = end === '*' && !opener && ['*', '**', '***'].some((star) => last.has(star));
      if (opener && cut < url.length) close(opener, piece.from + cut);
      continue;
    }
    if (piece.opaque) continue;
    const part = text.slice(piece.from, piece.to);
    for (const match of part.matchAll(/\*+|_+/g)) {
      const mark = match[0];
      if (!Object.hasOwn(EMPHASIS, mark)) continue;
      const before = part[match.index - 1] ?? (i > 0 ? '￼' : ' ');
      const after = part[match.index + mark.length] ?? (i < pieces.length - 1 ? '￼' : ' ');
      const bounded = mark === '*' || mark === '_';
      const opener = last.get(mark);
      if (opener && !/\s/.test(before) && (!bounded || !/\w/.test(after))) close(opener, piece.from + match.index);
      else if (!/\s/.test(after) && (!bounded || !/\w/.test(before))) {
        const next = { mark, at: piece.from + match.index, previous: opener };
        stack.push(next);
        last.set(mark, next);
      }
    }
  }
  return found;
}

interface FoundLink { index: number; end: number; label?: number; url: string }

/**
 * Enlaces de `text` con las reglas de `LINK` en markdown.ts, leyendo cada letra un número fijo de
 * veces: con la expresión regular, miles de corchetes abiertos la harían releer el resto en cada uno.
 */
function findLinks(text: string): FoundLink[] {
  const found: FoundLink[] = [];
  const bare = /https?:\/\/[^\s<>()]+/g;
  const stops = /[\s)]/g;
  let stop = -1;
  const stopAfter = (at: number) => {
    if (stop < at) { stops.lastIndex = at; stop = stops.exec(text)?.index ?? text.length; }
    return stop;
  };
  let loose: RegExpExecArray | null | undefined;
  let written: FoundLink | null | undefined;
  /** Corchete de cierre desde el que se busca y principio del texto que puede cerrar. */
  let close = -1;
  let from = 0;
  for (let at = 0; at < text.length;) {
    if (loose === undefined || (loose && loose.index < at)) { bare.lastIndex = at; loose = bare.exec(text); }
    if (written === undefined || (written && written.index < at)) {
      written = null;
      from = at;
      close = at - 1;
      while ((close = text.indexOf(']', Math.max(close + 1, from))) >= 0) {
        // El texto no lleva corchetes: abre el último antes del cierre. Se busca solo desde el cierre anterior.
        const open = from + text.slice(from, close).lastIndexOf('[');
        const opened = open >= from;
        from = close + 1;
        if (!opened || open + 1 >= close || close - open - 1 > MAX_LABEL || text[close + 1] !== '(') continue;
        const scheme = text.startsWith('https://', close + 2) ? 8 : text.startsWith('http://', close + 2) ? 7 : 0;
        const end = scheme ? stopAfter(close + 2) : 0;
        if (!scheme || end <= close + 2 + scheme || end - close - 2 - scheme > MAX_ADDRESS || text[end] !== ')') continue;
        written = { index: open, end: end + 1, label: close, url: text.slice(close + 2, end) };
        break;
      }
      if (!written) close = text.length;
    }
    if (written && (!loose || written.index < loose.index)) { found.push(written); at = written.end; }
    else if (loose) {
      let end = loose.index + loose[0].length;
      while (/[.,;:!?'"]/.test(text[end - 1])) end -= 1;
      found.push({ index: loose.index, end, url: text.slice(loose.index, end) });
      at = end;
      loose = undefined;
    } else break;
  }
  return found;
}

/** Formato en línea de `text`, con posiciones relativas a él. */
export function inlineFormat(text: string): { spans: FormatSpan[]; pairs: EmphasisPair[] } {
  const spans: FormatSpan[] = [];
  const pieces: Piece[] = [];
  const inner: EmphasisPair[] = [];
  /** Direcciones sueltas, por dónde empiezan. */
  const loose = new Map<number, FormatSpan>();
  const words = (from: number, to: number) => { if (to > from) pieces.push({ from, to }); };
  let base = 0;
  for (const part of text.split(/(`[^`\n]+`)/g)) {
    const from = base;
    base += part.length;
    if (part.length > 2 && part.startsWith('`') && part.endsWith('`')) {
      pieces.push({ from, to: base, opaque: true });
      spans.push({ from, to: from + 1, kind: 'mark' }, { from: from + 1, to: base - 1, kind: 'code' }, { from: base - 1, to: base, kind: 'mark' });
      continue;
    }
    let at = 0;
    for (const link of findLinks(part)) {
      const start = from + link.index;
      if (link.label !== undefined && part[link.index - 1] === '!') continue;
      words(from + at, start);
      at = link.end;
      if (link.label === undefined) {
        const span: FormatSpan = { from: start, to: from + link.end, kind: 'link', url: link.url };
        pieces.push({ from: start, to: span.to, bare: true });
        spans.push(span);
        loose.set(start, span);
      } else {
        const label = start + 1;
        const end = from + link.label;
        pieces.push({ from: start, to: from + link.end, opaque: true });
        spans.push({ from: start, to: label, kind: 'mark' }, { from: label, to: end, kind: 'link', url: link.url },
          { from: end, to: from + link.end, kind: 'mark' });
        inner.push(...pairs(text, [{ from: label, to: end }]));
      }
    }
    words(from + at, base);
  }
  const all = [...pairs(text, pieces), ...inner];
  const dropped = new Set(pieces.filter((piece) => piece.ambiguous).map((piece) => loose.get(piece.from)));
  const endings = new Map([...loose.values()].map((span) => [span.to, span]));
  for (const { open, close, mark } of all) {
    const size = mark.length;
    spans.push({ from: open, to: open + size, kind: 'mark' }, { from: close, to: close + size, kind: 'mark' });
    for (const kind of EMPHASIS[mark]) spans.push({ from: open + size, to: close, kind });
    // Una dirección suelta que cerraba el énfasis (`*https://…*`) termina antes del signo.
    const url = endings.get(close + size);
    if (url && url.from < close) {
      url.to = close;
      url.url = url.url?.slice(0, -size);
    }
  }
  return { spans: dropped.size ? spans.filter((span) => !dropped.has(span)) : spans, pairs: all };
}

const LIST = /^(\s*)([-*•]|\d+[.)])\s+/;
const QUOTE = /^( {0,3})((?:> ?)+)/;
const RULE = /^\s{0,3}(?:(?:-\s*){3,}|(?:\*\s*){3,}|(?:_\s*){3,})$/;

function columns(text: string): number {
  let count = 0;
  for (const char of text) count = char === '\t' ? Math.floor(count / 4 + 1) * 4 : count + 1;
  return count;
}

function cellsOf(line: string | undefined): string[] {
  if (!line || !line.includes('|')) return [];
  return line.trim().replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map((cell) => cell.trim());
}

/** Trozos que cubren la fila entera; cada barra va al principio de su celda y la última, al final. */
function cellRanges(line: string): { from: number; to: number }[] {
  const lead = line.length - line.trimStart().length;
  const end = line.trimEnd().length;
  const bars = [...line.matchAll(/(?<!\\)\|/g)].map((match) => match.index).filter((at) => at > lead && at < end - 1);
  const cuts = [0, ...bars, line.length];
  return cuts.slice(0, -1).map((from, i) => ({ from, to: cuts[i + 1] }));
}

let latest: { source: string; lines: FormatLine[] } | undefined;

/** Líneas del Markdown con su formato. Unidas, `text + eol` son exactamente `source`. */
export function formatLines(source: string): FormatLine[] {
  // El editor, la barra y las órdenes preguntan por el mismo texto en cada tecla.
  if (latest?.source !== source) latest = { source, lines: latest ? reread(latest.source, latest.lines, source) : readLines(source, 0) };
  return latest.lines;
}

/** Lo mismo para un trozo suelto, sin olvidar el documento que se está editando. */
export const readFormat = (source: string): FormatLine[] => readLines(source, 0);

/**
 * Vuelve a leer solo alrededor de lo que ha cambiado. Cada bloque se lee sin memoria de los
 * anteriores, así que valen los de antes del cambio y, en cuanto un bloque nuevo empieza donde
 * empezaba uno viejo ya pasado el cambio, todos los que siguen.
 */
function reread(before: string, old: FormatLine[], after: string): FormatLine[] {
  const limit = Math.min(before.length, after.length);
  let head = 0;
  while (head < limit && before.charCodeAt(head) === after.charCodeAt(head)) head += 1;
  let tail = 0;
  while (tail < limit - head && before.charCodeAt(before.length - 1 - tail) === after.charCodeAt(after.length - 1 - tail)) tail += 1;
  // Una línea de margen: un párrafo pasa a ser cabecera de tabla por lo que diga la siguiente.
  let from = Math.max(0, lineIndexAt(old, head) - 1);
  while (from > 0 && old[from - 1].group === old[from].group) from -= 1;
  const delta = after.length - before.length;
  let at = lineIndexAt(old, before.length - tail) + 1;
  let met = false;
  const resume = (start: number) => {
    while (at < old.length && old[at].start + delta < start) at += 1;
    met = at < old.length && old[at].start + delta === start && old[at].group !== old[at - 1].group;
    return met;
  };
  const fresh = readLines(after, old[from].start, resume);
  const rest = met ? old.slice(at) : [];
  return [...old.slice(0, from), ...fresh, ...(delta ? rest.map((line) => ({ ...line, start: line.start + delta })) : rest)];
}

let groups = 0;

/** Lee desde `begin`, que ha de ser principio de bloque, hasta el final o hasta donde diga `stop`. */
function readLines(source: string, begin: number, stop?: (start: number) => boolean): FormatLine[] {
  // Las líneas se parten según se piden: tras un cambio pequeño no se recorre el resto del texto.
  const split: { text: string; eol: FormatLine['eol']; start: number }[] = [];
  let next: number | null = begin;
  const line = (i: number) => {
    while (split.length <= i && next !== null) {
      const start: number = next;
      const at = source.indexOf('\n', start);
      if (at < 0) { split.push({ text: source.slice(start), eol: '', start }); next = null; break; }
      const crlf = at > start && source[at - 1] === '\r';
      split.push({ text: source.slice(start, crlf ? at - 1 : at), eol: crlf ? '\r\n' : '\n', start });
      next = at + 1;
    }
    return split[i];
  };
  const out: FormatLine[] = [];
  let group = 0;
  const add = (i: number, block: BlockKind, more: Partial<FormatLine> = {}, inline = true) => {
    const { text, eol, start } = line(i);
    const prefix = more.prefix ?? 0;
    const lead = more.lead ?? 0;
    const spans: FormatSpan[] = prefix > lead ? [{ from: lead, to: prefix, kind: 'mark' }] : [];
    if (inline) for (const span of inlineFormat(text.slice(prefix)).spans) spans.push({ ...span, from: span.from + prefix, to: span.to + prefix });
    out.push({ start, text, eol, block, lead, prefix, indent: 0, cells: [], group, ...more, spans: more.spans ?? spans });
  };
  for (let i = 0; line(i);) {
    if (i && stop?.(line(i).start)) break;
    const text = line(i).text;
    group = ++groups;
    const fence = text.match(/^\s*(`{3,})[\t ]*(\S*)/);
    if (fence) {
      const opening = (at: number) => add(at, 'fence', { spans: [{ from: 0, to: line(at).text.length, kind: 'mark' }] }, false);
      opening(i++);
      for (; line(i); i++) {
        const closing = line(i).text.match(/^\s*(`{3,})\s*$/);
        if (closing && closing[1].length >= fence[1].length) { opening(i++); break; }
        add(i, 'code', { spans: [] }, false);
      }
      continue;
    }
    if (/^\s*$/.test(text)) { add(i++, 'blank', {}, false); continue; }
    if (text.includes('|')) {
      const head = cellsOf(text);
      const separator = cellsOf(line(i + 1)?.text);
      if (head.length && separator.length === head.length && separator.every((cell) => /^:?-{3,}:?$/.test(cell))) {
        const row = (at: number, block: BlockKind) => {
          const { text } = line(at);
          const cells = cellRanges(text);
          const spans: FormatSpan[] = [];
          for (const { from, to } of cells) {
            const cell = text.slice(from, to);
            const before = cell.match(/^\s*(?:\|\s*)?/)![0].length;
            let inner = cell.slice(before).trimEnd();
            if (inner.endsWith('|') && !inner.endsWith('\\|')) inner = inner.slice(0, -1).trimEnd();
            const after = cell.length - before - inner.length;
            if (before) spans.push({ from, to: from + before, kind: 'mark' });
            if (after) spans.push({ from: to - after, to, kind: 'mark' });
            for (const span of inlineFormat(cell.slice(before, cell.length - after)).spans) {
              spans.push({ ...span, from: span.from + from + before, to: span.to + from + before });
            }
          }
          add(at, block, { cells, spans }, false);
        };
        row(i++, 'thead');
        add(i, 'tsep', { spans: [{ from: 0, to: line(i).text.length, kind: 'mark' }] }, false);
        for (i += 1; line(i) && cellsOf(line(i).text).length === head.length; i++) row(i, 'trow');
        continue;
      }
    }
    const heading = text.match(/^(#{1,6})\s+/);
    if (heading) { add(i++, `h${heading[1].length}` as BlockKind, { prefix: heading[0].length }); continue; }
    if (RULE.test(text)) { add(i++, 'rule', { spans: [{ from: 0, to: text.length, kind: 'mark' }] }, false); continue; }
    const item = text.match(LIST);
    if (item) {
      add(i++, /^\d/.test(item[2]) ? 'ol' : 'ul', { lead: item[1].length, prefix: item[0].length, indent: columns(item[1]) });
      continue;
    }
    const quote = text.match(QUOTE);
    if (quote) { add(i++, 'quote', { prefix: quote[0].length }); continue; }
    add(i++, 'p');
  }
  return out;
}

export function lineIndexAt(lines: readonly { start: number }[], offset: number): number {
  let low = 0;
  let high = lines.length - 1;
  while (low < high) {
    const middle = (low + high + 1) >> 1;
    if (lines[middle].start <= offset) low = middle;
    else high = middle - 1;
  }
  return low;
}

// --- Órdenes de formato: siempre «sustituir [from, to) por este texto» ---

/** Cambio sobre el Markdown y dónde queda la selección. */
export interface TextEdit { from: number; to: number; insert: string; start: number; end: number }

/** Junta cambios sueltos (en orden, sin solaparse) en uno solo que cubre de la primera a la última. */
function joined(text: string, edits: { from: number; to: number; insert: string }[], start: number, end: number): TextEdit | null {
  const real = edits.filter(({ from, to, insert }) => text.slice(from, to) !== insert);
  if (!real.length) return null;
  const from = real[0].from;
  let at = from;
  let insert = '';
  for (const edit of real) {
    insert += text.slice(at, edit.from) + edit.insert;
    at = edit.to;
  }
  /** Una posición de antes, en el texto de después. */
  const moved = (offset: number) => real.reduce((sum, edit) => edit.to <= offset ? sum + edit.insert.length - (edit.to - edit.from)
    : edit.from < offset ? sum + Math.min(edit.insert.length, offset - edit.from) - (offset - edit.from) : sum, offset);
  return { from, to: at, insert, start: moved(start), end: moved(end) };
}

const WORD = /[\p{L}\p{N}_]/u;

function wordAround(text: string, at: number): [number, number] {
  let from = at;
  let to = at;
  while (from > 0 && WORD.test(text[from - 1])) from -= 1;
  while (to < text.length && WORD.test(text[to])) to += 1;
  return [from, to];
}

/** Parejas de énfasis de la línea, en posiciones del documento. */
function linePairs(line: FormatLine): EmphasisPair[] {
  if (['code', 'fence', 'rule', 'tsep', 'blank'].includes(line.block)) return [];
  const zones = line.cells.length ? line.cells : [{ from: line.prefix, to: line.text.length }];
  return zones.flatMap(({ from, to }) => inlineFormat(line.text.slice(from, to)).pairs
    .map((pair) => ({ ...pair, open: pair.open + from + line.start, close: pair.close + from + line.start })));
}

const carries = (mark: string, kind: 'strong' | 'em') => EMPHASIS[mark].includes(kind);

function enclosing(line: FormatLine, from: number, to: number, kind: 'strong' | 'em') {
  return linePairs(line).find((pair) => carries(pair.mark, kind) && pair.open <= from && pair.close + pair.mark.length >= to);
}

/** Pone o quita negrita o cursiva a la selección; sin selección, a la palabra del cursor. */
export function toggleEmphasis(text: string, start: number, end: number, kind: 'strong' | 'em'): TextEdit | null {
  const lines = formatLines(text);
  const sign = kind === 'strong' ? '**' : '*';
  const first = lineIndexAt(lines, start);
  const zones: { line: FormatLine; from: number; to: number }[] = [];
  for (let i = first; i < lines.length && lines[i].start <= end; i++) {
    const line = lines[i];
    if (['code', 'fence', 'rule', 'tsep'].includes(line.block)) continue;
    let from = Math.max(start, line.start + line.prefix);
    let to = Math.min(end, line.start + line.text.length);
    if (start === end && from <= to) [from, to] = wordAround(text, start);
    while (from < to && /\s/.test(text[from])) from += 1;
    while (to > from && /\s/.test(text[to - 1])) to -= 1;
    if (from < to) zones.push({ line, from, to });
  }
  if (!zones.length) {
    // Nada que envolver: deja los signos puestos y el cursor dentro.
    const line = lines[first];
    if (start !== end || ['code', 'fence', 'rule', 'tsep'].includes(line.block)) return null;
    const at = Math.max(start, line.start + line.prefix);
    return { from: at, to: at, insert: sign + sign, start: at + sign.length, end: at + sign.length };
  }
  const already = zones.map(({ line, from, to }) => enclosing(line, from, to, kind));
  const edits: { from: number; to: number; insert: string }[] = [];
  if (already.every(Boolean)) {
    for (const pair of new Set(already.map((pair) => pair!))) {
      const keep = pair.mark === '***' ? (kind === 'strong' ? '*' : '**') : '';
      edits.push({ from: pair.open, to: pair.open + pair.mark.length, insert: keep },
        { from: pair.close, to: pair.close + pair.mark.length, insert: keep });
    }
  } else {
    zones.forEach(({ from, to }, i) => {
      if (!already[i]) edits.push({ from, to: from, insert: sign }, { from: to, to, insert: sign });
    });
  }
  const edit = joined(text, edits.sort((a, b) => a.from - b.from), start, end);
  // Lo recién envuelto queda seleccionado sin los signos, para poder repetir la orden.
  if (edit && !already.every(Boolean) && zones.length === 1) {
    edit.start = zones[0].from + sign.length;
    edit.end = zones[0].to + sign.length;
    if (start === end) edit.start = edit.end = start + sign.length;
  } else if (edit && zones.length > 1) {
    edit.start = edit.from;
    edit.end = edit.from + edit.insert.length;
  }
  return edit;
}

function touched(lines: FormatLine[], start: number, end: number): FormatLine[] {
  const first = lineIndexAt(lines, start);
  let last = lineIndexAt(lines, end);
  // Una selección que acaba al principio de una línea no la incluye.
  if (last > first && lines[last].start === end) last -= 1;
  return lines.slice(first, last + 1);
}
const plain = (line: FormatLine) => !['code', 'fence', 'rule', 'thead', 'tsep', 'trow'].includes(line.block);

/** Convierte los párrafos tocados en título de nivel 1–6, o en texto normal con 0. */
export function setHeading(text: string, start: number, end: number, level: number): TextEdit | null {
  const lines = touched(formatLines(text), start, end).filter(plain);
  const wanted = lines.length > 1 ? lines.filter((line) => line.block !== 'blank') : lines;
  return joined(text, wanted.map((line) => ({
    from: line.start, to: line.start + (level || /^h/.test(line.block) ? line.prefix : 0), insert: level ? `${'#'.repeat(level)} ` : '',
  })), start, end);
}

/** Pone o quita viñetas en las líneas tocadas. */
export function toggleList(text: string, start: number, end: number): TextEdit | null {
  const lines = touched(formatLines(text), start, end).filter(plain);
  const wanted = lines.length > 1 ? lines.filter((line) => line.block !== 'blank') : lines;
  const off = wanted.length > 0 && wanted.every((line) => line.block === 'ul');
  return joined(text, wanted.map((line) => ({
    from: line.start + line.lead, to: line.start + line.prefix, insert: off ? '' : '- ',
  })), start, end);
}

export interface LinkAt { from: number; to: number; label: string; url: string }

/** Enlace `[texto](dirección)` o dirección suelta que contiene la selección. */
export function linkAt(text: string, start: number, end: number): LinkAt | null {
  const lines = formatLines(text);
  const line = lines[lineIndexAt(lines, start)];
  for (const span of line.spans) {
    if (span.kind !== 'link' || !span.url) continue;
    const from = line.start + span.from;
    const to = line.start + span.to;
    const label = text.slice(from, to);
    const written = text.slice(from - 1, to + span.url.length + 3) === `[${label}](${span.url})`;
    const whole = written ? { from: from - 1, to: to + span.url.length + 3 } : { from, to };
    if (whole.from <= start && whole.to >= end) return { ...whole, label, url: span.url };
  }
  return null;
}

/** Enlaza la selección; con `url` vacía, quita el enlace y deja su texto. */
export function setLink(text: string, start: number, end: number, url: string): TextEdit | null {
  const current = linkAt(text, start, end);
  if (!url) return current && { from: current.from, to: current.to, insert: current.label, start: current.from, end: current.from + current.label.length };
  if (!LINK_URL.test(url)) return null;
  const from = current?.from ?? start;
  const to = current?.to ?? end;
  // Ni saltos ni corchetes: romperían el enlace.
  const label = (current?.label ?? text.slice(start, end)).replace(/\s*\n\s*/g, ' ').replace(/[[\]]/g, '').trim() || url;
  const insert = `[${label}](${url})`;
  return { from, to, insert, start: from + 1, end: from + 1 + label.length };
}

/** Intro: sigue la lista o la cita; en un elemento vacío, sale de ella. */
export function newLine(text: string, start: number, end: number): TextEdit {
  const lines = formatLines(text);
  const line = lines[lineIndexAt(lines, start)];
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const put = (insert: string): TextEdit => ({ from: start, to: end, insert, start: start + insert.length, end: start + insert.length });
  if (!['ul', 'ol', 'quote'].includes(line.block) || start < line.start + line.prefix) return put(eol);
  if (start === end && !line.text.slice(line.prefix).trim()) {
    return { from: line.start, to: line.start + line.text.length, insert: '', start: line.start, end: line.start };
  }
  const marker = line.text.slice(0, line.prefix).replace(/\d+/, (n) => String(Number(n) + 1));
  return put(eol + marker);
}

/** Formato en la selección, para la barra. */
export function formatAt(text: string, start: number, end: number): { block: BlockKind; strong: boolean; em: boolean; link: boolean } {
  const lines = formatLines(text);
  const line = lines[lineIndexAt(lines, start)];
  const inside = end <= line.start + line.text.length;
  return {
    block: line.block,
    strong: inside && !!enclosing(line, start, end, 'strong'),
    em: inside && !!enclosing(line, start, end, 'em'),
    link: inside && !!linkAt(text, start, end),
  };
}

/** Letra a letra y sin cambiar el largo: buscar «informacion» encuentra «Información». */
const fold = (text: string) => text.replace(/[^\x00-\x7f]/g, (char) => {
  const base = char.normalize('NFD')[0].toLowerCase();
  return base.length === 1 ? base : char;
}).toLowerCase();

export function findAll(text: string, wanted: string, limit = 500): { start: number; end: number }[] {
  const needle = fold(wanted);
  // Algún alfabeto cambia de largo en minúsculas: ahí se busca tal cual, con posiciones fiables.
  const folded = fold(text);
  const [hay, pin] = folded.length === text.length && needle.length === wanted.length ? [folded, needle] : [text, wanted];
  const found: { start: number; end: number }[] = [];
  if (!pin) return found;
  for (let at = hay.indexOf(pin); at >= 0 && found.length < limit; at = hay.indexOf(pin, at + pin.length)) found.push({ start: at, end: at + pin.length });
  return found;
}

/** El carácter visible anterior o siguiente (un emoji o una letra con tilde combinada van enteros). */
export function characterStep(text: string, at: number, back: boolean): number {
  const from = back ? Math.max(0, at - 64) : at;
  const near = back ? text.slice(from, at) : text.slice(at, at + 64);
  if (!near) return at;
  if (typeof Intl !== 'undefined' && 'Segmenter' in Intl) {
    const pieces = [...new Intl.Segmenter('es', { granularity: 'grapheme' }).segment(near)];
    return back ? from + pieces.at(-1)!.index : at + pieces[0].segment.length;
  }
  const chars = [...near];
  return back ? at - chars.at(-1)!.length : at + chars[0].length;
}

/** Hasta dónde borra «palabra anterior» o «siguiente»: espacios y una tira de letras o de signos. */
export function wordStep(text: string, at: number, back: boolean): number {
  const kind = (char: string) => /\s/.test(char) ? 'space' : /[\p{L}\p{N}\p{M}_]/u.test(char) ? 'word' : 'sign';
  const step = (from: number) => characterStep(text, from, back);
  const read = (from: number, to: number) => back ? text.slice(to, from) : text.slice(from, to);
  let to = step(at);
  // Un salto se borra solo: no arrastra la palabra de la otra línea.
  if (to === at || /\n/.test(read(at, to))) return to;
  const run = (wanted: string) => {
    for (let next = to; ; to = next) {
      next = step(to);
      const char = read(to, next);
      if (next === to || /\n/.test(char) || kind(char) !== wanted) return;
    }
  };
  if (kind(read(at, to)) === 'space') {
    run('space');
    const next = step(to);
    if (next === to || /\n/.test(read(to, next))) return to;
    to = next;
    run(kind(back ? text[to] : text[to - 1]));
  } else run(kind(read(at, to)));
  return to;
}

/** Un cambio dentro de un fragmento: en `at` se quitan `removed` letras y entra `inserted`. */
export interface InlineChange { at: number; removed: number; inserted: string }

const WORDS = /\r?\n|[^\S\r\n]+|[\p{L}\p{N}\p{M}_]+|[^\s\p{L}\p{N}\p{M}_]/gu;

/**
 * Cambios palabra a palabra entre dos versiones de un fragmento, para verlos en su sitio. `null` si se
 * parecen poco, si lo nuevo trae líneas de más o si es demasiado largo: entonces se enseña entero.
 */
export function wordChanges(before: string, after: string): InlineChange[] | null {
  const a = before.match(WORDS) ?? [];
  const b = after.match(WORDS) ?? [];
  if (!a.length || !b.length || a.length * b.length > 250_000) return null;
  const width = b.length + 1;
  const common = new Uint16Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) {
    common[i * width + j] = a[i] === b[j] ? common[(i + 1) * width + j + 1] + 1 : Math.max(common[(i + 1) * width + j], common[i * width + j + 1]);
  }
  const words = (list: string[]) => list.filter((item) => item.trim()).length;
  let kept = 0;
  const out: InlineChange[] = [];
  for (let i = 0, j = 0, at = 0; i < a.length || j < b.length;) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      if (a[i].trim()) kept += 1;
      at += a[i].length;
      i += 1;
      j += 1;
      continue;
    }
    const change = { at, removed: 0, inserted: '' };
    while ((i < a.length || j < b.length) && !(i < a.length && j < b.length && a[i] === b[j])) {
      if (j >= b.length || (i < a.length && common[(i + 1) * width + j] >= common[i * width + j + 1])) { change.removed += a[i].length; at += a[i].length; i += 1; }
      else { change.inserted += b[j]; j += 1; }
    }
    // Un espacio o unos signos de énfasis entre dos cambios no los separan: se leen mejor juntos.
    const last = out.at(-1);
    const gap = last && before.slice(last.at + last.removed, change.at);
    if (last && gap !== undefined && /^[*_`]*[^\S\n]?[*_`]*$/.test(gap)) {
      last.inserted += gap + change.inserted;
      last.removed = change.at + change.removed - last.at;
    } else out.push(change);
  }
  // El espacio que ya estaba no cuenta como cambio.
  for (const change of out) {
    const same = () => change.removed && change.inserted && change.inserted.at(-1) === before[change.at + change.removed - 1] && /\s$/.test(change.inserted);
    while (same()) { change.inserted = change.inserted.slice(0, -1); change.removed -= 1; }
  }
  if (out.some(({ inserted, at, removed }) => /\n/.test(inserted) || /\n/.test(before.slice(at, at + removed)))) return null;
  return kept * 2 >= Math.max(words(a), words(b)) ? out : null;
}
