// Markdown ligero y seguro para las respuestas de los bots: se escapa TODO el HTML y luego
// se reconocen bloques de código, código en línea, negrita, cursiva, enlaces, títulos, citas,
// separadores y listas (también anidadas).

import { flowchartSvg } from './library-mermaid.ts';
import { asFilePath, inlineFileParts } from './library-view.ts';
import { mentionParts } from './chat-layout.ts';
import { highlightCode } from './code-highlight.ts';

function escape(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

type RenderedPart = { text: string } | { html: string; tag?: 'open' | 'close' } |
  { file: string; path: string; afterOpen: boolean; beforeClose: boolean };
type InlinePart = RenderedPart | { url: string; clickable: boolean };
type Delimiter = '*' | '**' | '***' | '_';
const EMPHASIS_TAGS: Record<Delimiter, readonly [string, string]> = {
  '*': ['<em>', '</em>'], '**': ['<strong>', '</strong>'],
  '***': ['<strong><em>', '</em></strong>'], '_': ['<em>', '</em>'],
};

/** Reconoce énfasis entre piezas opacas. Solo los delimitadores emparejados se vuelven HTML. */
function emphasis(parts: InlinePart[], renderText = escape): string {
  const out: RenderedPart[] = [];
  type Opener = { mark: Delimiter; at: number; previous: Opener | undefined };
  const stack: Opener[] = [];
  const last = new Map<Delimiter, Opener>();
  const close = (opener: Opener) => {
    // Descarta aperturas cruzadas sin convertirlas en HTML.
    for (let top = stack.pop(); top; top = stack.pop()) {
      if (top.previous) last.set(top.mark, top.previous);
      else last.delete(top.mark);
      if (top === opener) break;
    }
    const [start, end] = EMPHASIS_TAGS[opener.mark];
    out[opener.at] = { html: start, tag: 'open' };
    out.push({ html: end, tag: 'close' });
  };
  for (const [i, part] of parts.entries()) {
    if ('url' in part) {
      const { url } = part;
      const end = url.at(-1);
      let cut = url.length;
      if (end === '*' || end === '_') while (url[cut - 1] === end) cut--;
      const mark = url.slice(cut) as Delimiter;
      const opener = last.get(mark);
      const visible = opener ? url.slice(0, cut) : url;
      const ambiguous = end === '*' && !opener && ['*', '**', '***'].some((star) => last.has(star as Delimiter));
      out.push({ html: part.clickable && !ambiguous ? link(visible, visible, true) : escape(visible) });
      if (opener && visible !== url) close(opener);
      continue;
    }
    if ('html' in part || 'file' in part) {
      out.push(part);
      continue;
    }
    let from = 0;
    for (const match of part.text.matchAll(/\*+|_+/g)) {
      const { index } = match;
      const mark = match[0] as Delimiter;
      if (!Object.hasOwn(EMPHASIS_TAGS, mark)) continue;
      if (index > from) out.push({ text: part.text.slice(from, index) });
      from = index + mark.length;
      const before = part.text[index - 1] ?? (i > 0 ? '\uFFFC' : ' ');
      const after = part.text[from] ?? (i < parts.length - 1 ? '\uFFFC' : ' ');
      const bounded = mark === '*' || mark === '_';
      const opener = last.get(mark);
      if (opener && !/\s/.test(before) && (!bounded || !/\w/.test(after))) {
        close(opener);
      } else {
        if (!/\s/.test(after) && (!bounded || !/\w/.test(before))) {
          const next = { mark, at: out.length, previous: opener };
          stack.push(next);
          last.set(mark, next);
        }
        out.push({ text: mark });
      }
    }
    if (from < part.text.length) out.push({ text: part.text.slice(from) });
  }
  // Mantiene juntas las piezas literales para que rutas y menciones no pierdan sus límites.
  const html: string[] = [];
  let text: string[] = [];
  const isTag = (part: RenderedPart | undefined, tag: 'open' | 'close') =>
    part && 'html' in part && part.tag === tag;
  for (const [i, part] of out.entries()) {
    if ('text' in part) text.push(part.text);
    else {
      if (text.length) html.push(renderText(text.join('')));
      text = [];
      if ('html' in part) html.push(part.html);
      else if ((!part.afterOpen || isTag(out[i - 1], 'open')) &&
               (!part.beforeClose || isTag(out[i + 1], 'close'))) html.push(fileButton(part.file, part.path));
      else html.push(escape(part.file));
    }
  }
  if (text.length) html.push(renderText(text.join('')));
  return html.join('');
}

// `[texto](https://…)` o una URL suelta. Solo http(s): cualquier otro esquema queda como texto.
// Sin corchetes dentro del texto y con tope en la dirección: miles de aperturas sin cerrar no
// vuelven a recorrer el resto de la línea una y otra vez.
const LINK = /\[([^[\]\n]{1,1000})\]\((https?:\/\/[^\s)]{1,2048})\)|(https?:\/\/[^\s<>()]+)/g;

/** Trocea el texto en partes sueltas y enlaces http(s). */
function scanLinks(text: string, explicit = true): { text: string; url?: string; bare?: boolean }[] {
  const parts: ReturnType<typeof scanLinks> = [];
  let from = 0;
  for (const m of text.matchAll(explicit ? LINK : /(https?:\/\/[^\s<>()]+)/g)) {
    let raw = m[0];
    const bare = !explicit || m[1] === undefined;
    let url = bare ? raw : m[2];
    if (bare) {
      // La puntuación final suele cerrar la frase, no la URL.
      let end = url.length;
      while (end && '.,;:!?\'"'.includes(url[end - 1])) end--;
      url = url.slice(0, end);
      raw = url;
    }
    // `![alt](url)` es una imagen: ni se carga ni se enlaza.
    if (!bare && text[m.index - 1] === '!') continue;
    if (m.index > from) parts.push({ text: text.slice(from, m.index) });
    parts.push({ text: bare ? url : m[1], url, bare });
    from = m.index + raw.length;
  }
  if (from < text.length) parts.push({ text: text.slice(from) });
  return parts;
}

export function linkParts(text: string): { text: string; url?: string }[] {
  return scanLinks(text).map(({ text, url }) => url ? { text, url } : { text });
}

function link(text: string, url: string, bare: boolean): string {
  return `<a class="md-link" href="${escape(url)}" title="${escape(url)}">${bare ? escape(text) : emphasis([{ text }])}</a>`;
}

function fileButton(text: string, path: string): string {
  return `<button type="button" class="md-file" data-library-path="${escape(path)}">${escape(text)}</button>`;
}

function inline(s: string, filePaths: boolean, links: boolean, mentions: readonly string[]): string {
  const prose = (value: string) => mentionParts(value, mentions).map((part) =>
    part.mention ? `<span class="mention-pill">${escape(part.text)}</span>` : escape(part.text)).join('');
  const files = (value: string): InlinePart[] => {
    if (!filePaths) return [{ text: value }];
    const parts: InlinePart[] = [];
    const append = (start: number, end: number) => {
      let at = start;
      for (const part of inlineFileParts(value.slice(start, end))) {
        const next = at + part.text.length;
        // «48.200», «1.2.3» o «10.30»: una cifra, no un fichero.
        parts.push(part.path && !/^\d+(?:\.\d+)+$/.test(part.text) ? {
          file: part.text, path: part.path,
          afterOpen: value[at - 1] === '*', beforeClose: value[next] === '*',
        } : { text: part.text });
        at = next;
      }
    };
    let from = 0;
    for (const { 0: word, index } of value.matchAll(/\S+/g)) {
      // Un camino atravesado por asteriscos no autoriza abrir ni su prefijo ni su sufijo.
      // Conserva los marcadores exteriores para poder emparejarlos con el resto de la línea.
      const left = word.match(/^\*+/)?.[0].length ?? 0;
      // La puntuación que cierra la frase va después del marcador: `**Redactor**.` es negrita.
      let right = word.length;
      while (right > left && /[.,;:!?)]/.test(word[right - 1])) right--;
      while (right > left && word[right - 1] === '*') right--;
      const body = word.slice(left, right);
      if (!body.includes('*') || !/[./]/.test(body)) continue;
      append(from, index + left);
      parts.push({ html: escape(body) });
      from = index + right;
    }
    append(from, value.length);
    return parts;
  };
  // `código` primero para no tocar lo que hay dentro.
  const parts = s.split(/(`[^`\n]+`)/g).flatMap<InlinePart>((p) => {
    if (p.length > 2 && p.startsWith('`') && p.endsWith('`')) {
      const body = p.slice(1, -1);
      const path = filePaths ? asFilePath(body, true) : null;
      return [{ html: path ? fileButton(body, path) : `<code>${escape(body)}</code>` }];
    }
    return scanLinks(p, links).flatMap<InlinePart>(({ text, url, bare }) =>
      url ? [bare ? { url, clickable: links } : { html: link(text, url, false) }] : files(text));
  });
  return emphasis(parts, prose);
}

/**
 * Abre en el navegador del sistema los enlaces del Markdown en lugar de navegar dentro de la
 * ventana de la app. Se instala una vez en el documento.
 */
export function installLinkHandler(open: (url: string) => void, root: Document = document) {
  root.addEventListener('click', (event) => {
    if (!(event.target instanceof Element)) return;
    const a = event.target.closest<HTMLAnchorElement>('a.md-link');
    if (!a) return;
    event.preventDefault();
    const url = a.getAttribute('href') ?? '';
    if (/^https?:\/\//.test(url)) open(url);
  });
}

export function installCodeCopyHandler(root: Document = document, write = (value: string) => navigator.clipboard.writeText(value)) {
  root.addEventListener('click', async (event) => {
    if (!(event.target instanceof Element)) return;
    const button = event.target.closest<HTMLButtonElement>('button.md-copy');
    const original = button?.getAttribute('data-code');
    const status = button?.parentElement?.querySelector('[role="status"]');
    if (original == null || !status) return;
    status.textContent = '';
    try {
      await write(JSON.parse(original));
      status.textContent = 'Código copiado';
    } catch {
      const code = button?.parentElement?.nextElementSibling?.querySelector('code');
      status.textContent = code?.textContent
        ? 'No se pudo copiar. Selecciona el código y pulsa Ctrl+C (⌘+C en Mac).'
        : 'No se pudo copiar';
    }
  });
}

function tableCells(line: string | undefined) {
  if (!line || !line.includes('|')) return [];
  return line.trim().replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map((cell) => cell.trim().replace(/\\\|/g, '|'));
}

function renderCodeBlock(code: string[], language: string, original: string | undefined, scroll: string): string {
  const body = code.join('\n');
  if (original !== undefined) {
    const copy = escape(JSON.stringify(original));
    return `<div class="md-code-block"><div class="md-code-tools"><button type="button" class="md-copy" data-code="${copy}" aria-label="Copiar código">Copiar</button><span role="status"></span></div><pre${scroll}><code>${highlightCode(body, language, escape)}</code></pre></div>`;
  }
  return `<pre${scroll}><code>${escape(body)}</code></pre>`;
}

function indentColumns(text: string): number {
  let columns = 0;
  for (const char of text) {
    if (char === ' ') columns++;
    else if (char === '\t') columns = Math.floor(columns / 4 + 1) * 4;
    else break;
  }
  return columns;
}

function columnWidth(text: string): number {
  let columns = 0;
  for (const char of text) columns = char === '\t' ? Math.floor(columns / 4 + 1) * 4 : columns + 1;
  return columns;
}

/** Quita la sangría del contenedor sin descartar una línea que no llega a esa columna. */
function stripIndentColumns(line: string, target: number): string {
  let columns = 0;
  let at = 0;
  while (at < line.length && columns < target) {
    if (line[at] === ' ') {
      columns++;
      at++;
    } else if (line[at] === '\t') {
      const next = Math.floor(columns / 4 + 1) * 4;
      if (next > target) return ' '.repeat(next - target) + line.slice(at + 1);
      columns = next;
      at++;
    } else break;
  }
  return columns >= target ? line.slice(at) : line;
}

const LIST_ITEM = /^(\s*)([-*•]|\d+[.)])\s+/;
/** Separador: tres o más `-`, `*` o `_`. Va antes que las listas (`- - -`). */
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}>[ \t]?/;
/** Tope de citas y listas dentro de otras: un texto hostil no agota la pila. Más hondo, sigue plano. */
const MAX_DEPTH = 8;
const ITEM_FENCE = /^ {0,3}(`{3,})[\t ]*(\S*)/;
const ITEM_FENCE_CLOSE = /^ {0,3}(`{3,})[\t ]*$/;

function itemLine(line: string, contentIndent: number) {
  if (/^\s*$/.test(line)) return 'blank';
  if (LIST_ITEM.test(line)) return 'item';
  if (indentColumns(line) >= contentIndent) return 'inside';
  return /^\s*`{3}/.test(line) ? 'outside' : 'short';
}

function confirmsNextFence(lines: string[], from: number, length: number, contentIndent: number): boolean {
  for (let at = from; at < lines.length; at++) {
    const line = lines[at];
    const kind = itemLine(line, contentIndent);
    if (kind === 'item' || kind === 'outside') return false;
    if (!/^\s*`{3}/.test(line)) continue;
    const closing = stripIndentColumns(line, contentIndent).match(ITEM_FENCE_CLOSE);
    if (!closing) return false;
    if (closing[1].length >= length) return true;
  }
  return false;
}

function scanItemFence(lines: string[], from: number, length: number, contentIndent: number) {
  let firstBoundary: number | undefined;
  let nextContentIndent: number | undefined;
  let end = from;
  for (; end < lines.length; end++) {
    const line = lines[end];
    const kind = itemLine(line, contentIndent);
    if (kind === 'outside') break;
    if (kind === 'item') {
      if (indentColumns(line) < contentIndent) break;
      const marker = line.match(LIST_ITEM);
      if (marker) nextContentIndent = columnWidth(marker[0]);
    }
    if (kind === 'short' || kind === 'item') firstBoundary ??= end;
    if (kind === 'inside') {
      const content = stripIndentColumns(line, contentIndent);
      const closing = content.match(ITEM_FENCE_CLOSE);
      if (closing && closing[1].length >= length) {
        // Si esta valla también puede abrir el bloque de la última viñeta,
        // conserva el cierre válido salvo que el otro bloque tenga cierre propio.
        const nextOpening = nextContentIndent !== undefined && indentColumns(line) >= nextContentIndent
          ? stripIndentColumns(line, nextContentIndent).match(ITEM_FENCE) : null;
        if (nextContentIndent !== undefined && nextOpening &&
            confirmsNextFence(lines, end + 1, nextOpening[1].length, nextContentIndent)) break;
        return { end, closed: true };
      }
    }
    // Una viñeta bien sangrada puede ser código literal, pero no presta
    // el cierre de un bloque que se abre después de ella.
    if (nextContentIndent !== undefined && /^\s*`{3}/.test(line)) break;
  }
  // Solo un cierre confirma las líneas ambiguas. Al devolverlas, no se
  // ha explorado más allá de la primera apertura que podrían introducir.
  return { end: firstBoundary ?? end, closed: false };
}

interface MarkdownOptions {
  filePaths?: boolean; diagrams?: boolean; links?: boolean; mentions?: readonly string[];
  tables?: boolean; tableLabel?: string; scrollCodeBlocks?: boolean; chatCode?: 'complete' | 'streaming';
}

export function renderMarkdown(src: string, options: MarkdownOptions = {}): string {
  return renderBlocks(src, options, 0);
}

function renderBlocks(src: string, options: MarkdownOptions, depth: number): string {
  const format = (text: string) => inline(text, options.filePaths ?? false, options.links ?? true, options.mentions ?? []);
  const out: string[] = [];
  const rawLines = src.split('\n');
  const lines = rawLines.map((line, at) => at + 1 < rawLines.length ? line.replace(/\r$/, '') : line);
  let i = 0;
  let para: string[] = [];
  const flush = () => {
    if (para.length) out.push(`<p>${para.map(format).join('<br>')}</p>`);
    para = [];
  };
  /** Lista que empieza en `i`. Termina en la primera viñeta a la izquierda de `floor`. */
  function list(floor: number, level: number): string {
    const marker = lines[i].match(LIST_ITEM)?.[2] ?? '-';
    const ordered = /^\d/.test(marker);
    const startNumber = ordered ? marker.slice(0, -1) : '1';
    const items: string[] = [];
    while (i < lines.length) {
      const item = lines[i].match(LIST_ITEM);
      if (!item || RULE.test(lines[i]) || indentColumns(lines[i]) < floor) break;
      const continuationIndent = columnWidth(item[0]);
      const blocks = [format(lines[i].slice(item[0].length))];
      i++;
      let afterFence = false;
      let openFence = false;
      let paragraph: string[] = [];
      const flushItemParagraph = () => {
        if (paragraph.length) blocks.push(`<p>${paragraph.map(format).join('<br>')}</p>`);
        paragraph = [];
      };
      while (i < lines.length) {
        let next = i;
        let kind = itemLine(lines[next], continuationIndent);
        while (kind === 'blank' && ++next < lines.length) {
          kind = itemLine(lines[next], continuationIndent);
        }
        if (kind !== 'inside') break;
        const continuation = stripIndentColumns(lines[next], continuationIndent);
        const nestedFence = continuation.match(ITEM_FENCE);
        if (!nestedFence && !afterFence) break;
        if (next !== i) flushItemParagraph();
        i = next;
        if (nestedFence) {
          flushItemParagraph();
          const start = i + 1;
          const { end, closed } = scanItemFence(lines, start, nestedFence[1].length, continuationIndent);
          const code = lines.slice(start, end).map((part) => stripIndentColumns(part, continuationIndent));
          const original = closed && options.chatCode === 'complete'
            ? code.map((part, at) => part + (rawLines[start + at].endsWith('\r') ? '\r\n' : '\n')).join('') : undefined;
          i = closed ? end + 1 : end;
          const body = code.join('\n');
          const diagram = closed && options.diagrams && nestedFence[2].toLowerCase() === 'mermaid' ? flowchartSvg(body) : null;
          const scroll = (options.scrollCodeBlocks ?? (options.tables || options.chatCode)) ? ' tabindex="0" aria-label="Bloque de código"' : '';
          blocks.push(diagram ? `<div class="md-diagram">${diagram}</div>` : renderCodeBlock(code, nestedFence[2], original, scroll));
          if (!closed) {
            openFence = true;
            break;
          }
          afterFence = true;
          continue;
        }
        paragraph.push(continuation);
        i++;
      }
      flushItemParagraph();
      // Las viñetas que llegan a su columna son suyas. Tras una valla sin cerrar no se sabe de
      // quién son: siguen en esta lista.
      while (!openFence && level < MAX_DEPTH) {
        let next = i;
        while (next < lines.length && /^\s*$/.test(lines[next])) next++;
        if (next >= lines.length || RULE.test(lines[next]) || !LIST_ITEM.test(lines[next])
          || indentColumns(lines[next]) < continuationIndent) break;
        i = next;
        blocks.push(list(continuationIndent, level + 1));
      }
      items.push(`<li>${blocks.join('')}</li>`);
    }
    return ordered ? `<ol${startNumber === '1' ? '' : ` start="${startNumber}"`}>${items.join('')}</ol>` : `<ul>${items.join('')}</ul>`;
  }
  while (i < lines.length) {
    const line = lines[i];
    const fence = line.match(/^\s*(`{3,})[\t ]*(\S*)/);
    if (fence) {
      flush();
      const code: string[] = [];
      i++;
      const start = i;
      while (i < lines.length) {
        const closing = lines[i].match(/^\s*(`{3,})\s*$/);
        if (closing && closing[1].length >= fence[1].length) break;
        code.push(lines[i++]);
      }
      const closed = i < lines.length;
      const original = closed && options.chatCode === 'complete'
        ? rawLines.slice(start, i).map((part) => part + '\n').join('') : undefined;
      i++; // cierre (o fin del texto mientras llega en streaming)
      const body = code.join('\n');
      const diagram = closed && options.diagrams && fence[2].toLowerCase() === 'mermaid' ? flowchartSvg(body) : null;
      const scroll = (options.scrollCodeBlocks ?? (options.tables || options.chatCode)) ? ' tabindex="0" aria-label="Bloque de código"' : '';
      if (diagram) out.push(`<div class="md-diagram">${diagram}</div>`);
      else out.push(renderCodeBlock(code, fence[2], original, scroll));
      continue;
    }
    if (/^\s*$/.test(line)) {
      flush();
      i++;
      continue;
    }
    if (options.tables && line.includes('|')) {
      const headings = tableCells(line);
      const separator = tableCells(lines[i + 1]);
      if (headings.length && separator.length === headings.length && separator.every((cell) => /^:?-{3,}:?$/.test(cell))) {
        flush();
        i += 2;
        const body: string[] = [];
        for (let cells = tableCells(lines[i]); cells.length === headings.length; cells = tableCells(lines[++i])) {
          body.push(`<tr>${cells.map((cell) => `<td>${format(cell)}</td>`).join('')}</tr>`);
        }
        out.push(`<div class="md-table" role="region" aria-label="${escape(options.tableLabel ?? 'Tabla del mensaje')}" tabindex="0"><table><thead><tr>${headings.map((cell) => `<th scope="col">${format(cell)}</th>`).join('')}</tr></thead><tbody>${body.join('')}</tbody></table></div>`);
        continue;
      }
    }
    if (RULE.test(line)) {
      flush();
      out.push('<hr>');
      i++;
      continue;
    }
    if (depth < MAX_DEPTH && QUOTE.test(line)) {
      flush();
      const quoted: string[] = [];
      // El contenido pasa por el mismo escapado y las mismas reglas de enlaces.
      while (i < lines.length && QUOTE.test(lines[i])) quoted.push(rawLines[i++].replace(QUOTE, ''));
      out.push(`<blockquote>${renderBlocks(quoted.join('\n'), options, depth + 1)}</blockquote>`);
      continue;
    }
    const heading = line.match(/^#{1,6}\s+(.*)$/);
    if (heading) {
      flush();
      out.push(`<p class="h">${format(heading[1])}</p>`);
      i++;
      continue;
    }
    if (LIST_ITEM.test(line)) {
      flush();
      out.push(list(0, depth));
      continue;
    }
    para.push(line);
    i++;
  }
  flush();
  return out.join('');
}

/** Páginas de solo lectura: sin botones de fichero, diagramas, enlaces ni recursos remotos. */
export function renderPageMarkdown(src: string): string {
  return renderMarkdown(src, { filePaths: false, diagrams: false, links: false, tables: true, tableLabel: 'Tabla de la página', scrollCodeBlocks: false });
}
