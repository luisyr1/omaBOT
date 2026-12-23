// Editor del borrador (#1248): se escribe sobre el documento ya con formato, y el texto que hay en
// pantalla es, letra a letra, el Markdown. Cada línea es un bloque cuyos nodos de texto suman su
// texto y su salto; los signos (`#`, `**`…) están siempre ahí, solo que ocultos salvo en la línea
// del cursor. Así no hay conversión de ida y vuelta: `textContent` y el modelo son lo mismo.
//
// El navegador pone el cursor, la selección, el corrector y la composición (tildes, IME). Los
// cambios los hace el modelo: `beforeinput` se convierte en «sustituir este tramo» y se repinta
// solo lo que cambia. Lo que no se puede interceptar (la composición) se lee al acabar.

import { characterStep, formatLines, lineIndexAt, newLine, readFormat, wordStep, type FormatLine, type FormatSpan, type TextEdit } from './document-format';
import type { MarkRange } from './draft-margin';

/** Lo que hace falta de un `textarea`, para que el resto del editor no note la diferencia. */
export interface DocumentEditorElement extends HTMLElement {
  value: string;
  readonly selectionStart: number;
  readonly selectionEnd: number;
  setSelectionRange(start: number, end: number): void;
}

export interface DocumentEditorOptions {
  /** Con el cambio exacto, salvo cuando alguien asigna `value` por su cuenta. */
  onchange: (text: string, change?: { from: number; to: number; insert: string }) => void;
  /** Tras mover el cursor o cambiar la selección; `settled` es falso mientras se arrastra. */
  onselect?: (selection: { start: number; end: number; settled: boolean }) => void;
  /** Tecla que no es del editor; devuelve `true` si la ha atendido. */
  onkey?: (event: KeyboardEvent) => boolean;
}

/**
 * Algo que se enseña junto al texto sin formar parte de él. Lo que `build` ponga debe ir en el
 * «shadow DOM» de su elemento: así no cuenta en el texto del documento.
 */
export interface EditorWidget {
  /** Mientras no cambie, se conserva el elemento (y su foco). */
  key: string;
  at: number;
  place: 'inline' | 'before' | 'after';
  part: string;
  id: number;
  build: (host: HTMLElement) => void;
}

interface UndoStep { from: number; removed: string; inserted: string; before: [number, number]; after: [number, number]; kind: string; at: number }

const UNDO_LIMIT = 400;
/** Tras pulsar con el ratón, los signos de la línea esperan: moverían el texto bajo un doble clic. */
const REVEAL_MS = 320;

/** Bloques que son todo signos: sin ellos no queda nada a la vista. */
const ALL_SIGNS = new Set<string>(['fence', 'tsep', 'rule']);

const isText = (node: Node): node is Text => node.nodeType === 3;

function widgetHost({ part, id, build, place }: EditorWidget): HTMLElement {
  const host = document.createElement('span');
  host.className = `extra ${place}`;
  host.contentEditable = 'false';
  host.dataset.part = part;
  host.dataset.suggestion = String(id);
  build(host);
  return host;
}

/** Una línea pintada: sus nodos de texto suman, exactamente, su texto y su salto. */
function paintLine(line: FormatLine, marks: readonly MarkRange[] = [], extras: readonly EditorWidget[] = []): HTMLElement {
  const el = document.createElement('div');
  el.className = `line ${line.block}`;
  if (line.block === 'ul' || line.block === 'ol') el.style.setProperty('--cols', String(line.indent));
  const size = line.text.length;
  const local = marks.map((mark) => ({ ...mark, start: Math.max(0, mark.start - line.start), end: Math.min(size, mark.end - line.start) }))
    .filter((mark) => mark.end > mark.start);
  const list = line.block === 'ul' || line.block === 'ol';
  const cuts = [...new Set([0, size, ...line.spans.flatMap(({ from, to }) => [from, to]), ...local.flatMap((mark) => [mark.start, mark.end]),
    ...line.cells.map(({ from }) => from), ...(list ? [line.lead, line.prefix] : []),
    ...extras.filter(({ place }) => place === 'inline').map(({ at }) => at - line.start)])].sort((a, b) => a - b);
  // Tramos abiertos en cada punto, sin volver a mirar todos: una línea puede traer miles.
  const open = new Set<FormatSpan>();
  const opening = new Map<number, FormatSpan[]>();
  const closing = new Map<number, FormatSpan[]>();
  const note = (on: Map<number, FormatSpan[]>, at: number, span: FormatSpan) => { const list = on.get(at); if (list) list.push(span); else on.set(at, [span]); };
  for (const span of line.spans) if (span.to > span.from) { note(opening, span.from, span); note(closing, span.to, span); }
  const turn = (at: number) => {
    for (const span of closing.get(at) ?? []) open.delete(span);
    for (const span of opening.get(at) ?? []) open.add(span);
  };
  const cellStarts = new Set(line.cells.map(({ from }) => from));
  let parent: HTMLElement = el;
  const inline = (at: number) => {
    for (const extra of extras) if (extra.place === 'inline' && extra.at - line.start === at) parent.append(widgetHost(extra));
  };
  for (const extra of extras) if (extra.place === 'before') el.append(widgetHost(extra));
  inline(0);
  for (let i = 0; i < cuts.length - 1; i++) {
    const from = cuts[i];
    if (cellStarts.has(from)) {
      parent = document.createElement('span');
      parent.className = 'cell';
      el.append(parent);
    }
    let node: Node = document.createTextNode(line.text.slice(from, cuts[i + 1]));
    turn(from);
    const names = new Set<string>([...open].map((span) => span.kind));
    if (list && from < line.prefix) {
      names.delete('mark');
      names.add(from < line.lead ? 'lead' : 'bullet');
    }
    if (names.size) {
      const span = document.createElement('span');
      span.className = [...names].join(' ');
      span.append(node);
      node = span;
    }
    const over = local.filter((mark) => mark.start <= from && mark.end > from);
    if (over.length) {
      const mark = document.createElement('mark');
      mark.className = [...new Set(over.map(({ kind }) => kind))].join(' ');
      mark.dataset.ids = over.flatMap(({ id }) => (id === undefined ? [] : [id])).join(' ');
      mark.append(node);
      node = mark;
    }
    parent.append(node);
    inline(cuts[i + 1]);
  }
  if (line.eol) parent.append(document.createTextNode(line.eol));
  // Sin salto ni texto (el final de un documento que acaba en salto) no habría dónde poner el cursor.
  else if (!size) el.append(document.createElement('br'));
  for (const extra of extras) if (extra.place === 'after') el.append(widgetHost(extra));
  return el;
}


export function createDocumentEditor(root: HTMLElement, initial: string, options: DocumentEditorOptions) {
  let text = initial;
  let lines: FormatLine[] = [];
  let keys: string[] = [];
  /** El elemento de cada línea, en orden. */
  let els: HTMLElement[] = [];
  let widgets: readonly EditorWidget[] = [];
  let ranges: readonly MarkRange[] = [];
  let start = 0;
  let end = 0;
  let backward = false;
  let composing = false;
  let composed: { text: string; start: number; end: number } | null = null;
  let pending: { text: string; ranges: readonly MarkRange[]; widgets: readonly EditorWidget[] } | null = null;
  let pointer = false;
  let revealTimer: ReturnType<typeof setTimeout> | undefined;
  let revealed = '';
  let undo: UndoStep[] = [];
  let redo: UndoStep[] = [];

  let told = '';
  function tell(settled: boolean) {
    if (settled) told = `${start}:${end}`;
    options.onselect?.({ start, end, settled });
  }

  // --- Pintar ---

  function lineKey(line: FormatLine, marks: readonly MarkRange[] = [], extras: readonly EditorWidget[] = []) {
    if (!marks.length && !extras.length) return `${line.block}\n${line.text}${line.eol}`;
    return JSON.stringify([line.block, line.text, line.eol, marks.map(({ start: from, end: to, id, kind }) => [from - line.start, to - line.start, id, kind]),
      extras.map(({ key, at }) => [key, at - line.start])]);
  }

  function paint(rebuild = false) {
    const next = formatLines(text);
    const marksOn = new Map<number, MarkRange[]>();
    const extrasOn = new Map<number, EditorWidget[]>();
    const put = <T>(on: Map<number, T[]>, line: number, item: T) => { const list = on.get(line); if (list) list.push(item); else on.set(line, [item]); };
    for (const mark of ranges) {
      if (mark.end <= mark.start) continue;
      for (let i = lineIndexAt(next, mark.start); i < next.length && next[i].start < mark.end; i++) {
        if (mark.start < next[i].start + next[i].text.length) put(marksOn, i, mark);
      }
    }
    for (const extra of widgets) put(extrasOn, lineIndexAt(next, extra.at), extra);
    pinned = [...new Set([...[...marksOn].filter(([, marks]) => marks.some(({ kind }) => kind === 'change')).map(([i]) => i),
      ...[...extrasOn].filter(([, extras]) => extras.some(({ place }) => place === 'inline')).map(([i]) => i)])].filter((i) => ALL_SIGNS.has(next[i].block));
    const nextKeys = next.map((line, i) => lineKey(line, marksOn.get(i), extrasOn.get(i)));
    let from = 0;
    let tail = 0;
    if (!rebuild) {
      while (from < keys.length && from < nextKeys.length && keys[from] === nextKeys[from]) from += 1;
      while (tail < keys.length - from && tail < nextKeys.length - from && keys[keys.length - 1 - tail] === nextKeys[nextKeys.length - 1 - tail]) tail += 1;
    }
    const changed = rebuild || from < keys.length - tail || from < nextKeys.length - tail;
    if (changed) {
      const fresh: HTMLElement[] = [];
      for (let i = from; i < next.length - tail; i++) {
        // Entre dos marcas lejanas puede haber muchas líneas iguales: esas conservan su elemento.
        const same = !rebuild && keys.length === nextKeys.length && keys[i] === nextKeys[i];
        fresh.push(same ? els[i] : paintLine(next[i], marksOn.get(i), extrasOn.get(i)));
      }
      const old = els.slice(from, keys.length - tail);
      const after = els[keys.length - tail] ?? null;
      if (rebuild) root.replaceChildren(...fresh);
      else {
        const kept = new Set(fresh);
        for (const el of old) if (!kept.has(el)) el.remove();
        let anchor: ChildNode | null = after;
        for (let i = fresh.length - 1; i >= 0; i--) {
          if (fresh[i].parentNode !== root || fresh[i].nextSibling !== anchor) root.insertBefore(fresh[i], anchor);
          anchor = fresh[i];
        }
      }
      els = rebuild ? fresh : [...els.slice(0, from), ...fresh, ...(tail ? els.slice(-tail) : [])];
      revealed = '';
    }
    lines = next;
    keys = nextKeys;
    root.classList.toggle('empty', !text);
    reveal();
    return changed;
  }

  /** Líneas hechas solo de signos con un cambio propuesto: se enseñan, que si no no habría nada que ver. */
  let pinned: number[] = [];
  let shownEls: HTMLElement[] = [];
  /** Enseña los signos en las líneas donde está el cursor; una tabla o un código, enteros. */
  function reveal() {
    const on = new Set<number>(pinned);
    if (document.activeElement === root) for (const offset of [start, end]) {
      const at = lineIndexAt(lines, offset);
      on.add(at);
      if (['tsep', 'thead', 'trow', 'fence', 'code'].includes(lines[at].block)) {
        for (const step of [-1, 1]) for (let i = at + step; lines[i]?.group === lines[at].group; i += step) on.add(i);
      }
    }
    const signature = [...on].join();
    if (signature === revealed) return;
    revealed = signature;
    const now = [...on].map((i) => els[i]);
    for (const el of shownEls) if (!now.includes(el)) el.classList.remove('on');
    for (const el of now) el.classList.add('on');
    shownEls = now;
  }

  // --- Posiciones: del documento a la pantalla y al revés ---

  function toDom(offset: number): [Node, number] {
    const at = lineIndexAt(lines, offset);
    const el = els[at];
    if (!el) return [root, 0];
    let left = Math.min(offset - lines[at].start, lines[at].text.length);
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    let last: Text | null = null;
    for (let node = walker.nextNode() as Text | null; node; node = walker.nextNode() as Text | null) {
      if (left < node.length || (left === node.length && !(node.nextSibling === null && node.data.endsWith('\n')))) {
        // En el borde, mejor el texto que el signo que lo precede.
        const next = left === node.length && node.parentElement?.closest('.mark, .bullet') ? walker.nextNode() as Text | null : null;
        return next && !/^\r?\n$/.test(next.data) ? [next, 0] : [node, left];
      }
      left -= node.length;
      last = node;
    }
    return last ? [last, Math.max(0, last.length - lines[at].eol.length)] : [el, 0];
  }

  const lengthOf = (node: Node) => node.textContent?.length ?? 0;
  function toOffset(node: Node, at: number, collapsed: boolean): number | null {
    if (node === root) return at >= els.length ? text.length : lines[at]?.start ?? text.length;
    if (!root.contains(node)) return null;
    let sum = isText(node) ? at : [...node.childNodes].slice(0, at).reduce((total, child) => total + lengthOf(child), 0);
    let here = node;
    while (here.parentNode && here.parentNode !== root) {
      for (let previous = here.previousSibling; previous; previous = previous.previousSibling) sum += lengthOf(previous);
      here = here.parentNode;
    }
    const line = lines[els.indexOf(here as HTMLElement)];
    if (!line) return text.length;
    // El salto final no se ve: detrás de él, un cursor sigue al final de su línea.
    if (sum > line.text.length) return collapsed || !line.eol ? line.start + line.text.length : line.start + line.text.length + line.eol.length;
    return line.start + sum;
  }

  function readSelection(): boolean {
    const selection = document.getSelection();
    if (!selection?.anchorNode || !selection.focusNode) return false;
    const anchor = toOffset(selection.anchorNode, selection.anchorOffset, selection.isCollapsed);
    const focus = toOffset(selection.focusNode, selection.focusOffset, selection.isCollapsed);
    if (anchor === null || focus === null) return false;
    start = Math.min(anchor, focus);
    end = Math.max(anchor, focus);
    backward = focus < anchor;
    return true;
  }

  function writeSelection() {
    if (document.activeElement !== root) return;
    const selection = document.getSelection();
    if (!selection) return;
    const [from, to] = [toDom(start), toDom(end)];
    const [anchor, focus] = backward ? [to, from] : [from, to];
    if (selection.anchorNode === anchor[0] && selection.anchorOffset === anchor[1]
      && selection.focusNode === focus[0] && selection.focusOffset === focus[1]) return;
    selection.setBaseAndExtent(anchor[0], anchor[1], focus[0], focus[1]);
  }

  function select(from: number, to: number) {
    start = Math.max(0, Math.min(from, to, text.length));
    end = Math.min(text.length, Math.max(from, to, 0));
    backward = false;
    reveal();
    writeSelection();
    tell(true);
  }

  /** Lleva el cursor a la vista: al no escribir el navegador, tampoco desplaza él. */
  function showCaret() {
    if (document.activeElement !== root) return;
    const [node, at] = toDom(backward ? start : end);
    const range = document.createRange();
    range.setStart(node, at);
    range.collapse(true);
    const box = range.getClientRects()[0] ?? (isText(node) ? node.parentElement! : node as Element).getBoundingClientRect();
    let scroller = root.parentElement;
    while (scroller && !(scroller.scrollHeight > scroller.clientHeight && /auto|scroll/.test(getComputedStyle(scroller).overflowY))) scroller = scroller.parentElement;
    if (!scroller) return;
    const area = scroller.getBoundingClientRect();
    const top = area.top + 110;
    const bottom = Math.min(area.bottom, innerHeight) - 40;
    if (box.bottom > bottom) scroller.scrollTop += box.bottom - bottom;
    else if (box.top < top) scroller.scrollTop -= top - box.top;
  }

  // --- Cambiar el texto ---

  /** Las marcas acompañan al cambio mientras el documento recalcula las suyas. */
  function shiftRanges(from: number, to: number, size: number) {
    const delta = size - (to - from);
    ranges = ranges.flatMap((mark) => mark.end <= from ? [mark]
      : mark.start >= to ? [{ ...mark, start: mark.start + delta, end: mark.end + delta }] : []);
    widgets = widgets.flatMap((extra) => extra.at < from ? [extra] : extra.at >= to ? [{ ...extra, at: extra.at + delta }] : []);
  }

  function apply(from: number, to: number, insert: string, selection: [number, number], kind: string) {
    const removed = text.slice(from, to);
    const last = undo.at(-1);
    const now = Date.now();
    const joins = last && last.kind === kind && now - last.at < 1500;
    if (joins && kind === 'type' && !removed && from === last.from + last.inserted.length && !(/\s$/.test(last.inserted) && !/^\s/.test(insert))) {
      last.inserted += insert;
      Object.assign(last, { after: selection, at: now });
    } else if (joins && kind === 'erase' && !insert && to === last.from && !last.inserted) {
      Object.assign(last, { from, removed: removed + last.removed, after: selection, at: now });
    } else {
      undo.push({ from, removed, inserted: insert, before: [start, end], after: selection, kind, at: now });
      if (undo.length > UNDO_LIMIT) undo.shift();
    }
    redo = [];
    change(from, to, insert, selection);
  }

  function change(from: number, to: number, insert: string, selection: [number, number], rebuild = false) {
    text = text.slice(0, from) + insert + text.slice(to);
    shiftRanges(from, to, insert.length);
    [start, end] = selection;
    backward = false;
    paint(rebuild);
    writeSelection();
    showCaret();
    options.onchange(text, { from, to, insert });
    tell(true);
  }

  function edit(change_: TextEdit | null, kind = 'format') {
    if (!change_) return false;
    apply(change_.from, change_.to, change_.insert, [change_.start, change_.end], kind);
    return true;
  }
  function replace(insert: string, kind: string) {
    if (start === end && !insert) return;
    apply(start, end, insert, [start + insert.length, start + insert.length], start === end ? kind : `${kind}-over`);
  }

  function travel(from: UndoStep[], to: UndoStep[], back: boolean) {
    const step = from.pop();
    if (!step) return;
    to.push(step);
    // Lo siguiente que se escriba empieza paso nuevo.
    step.at = 0;
    if (back) change(step.from, step.from + step.inserted.length, step.removed, step.before);
    else change(step.from, step.from + step.removed.length, step.inserted, step.after);
  }

  /** Tramo que el navegador iba a cambiar (una palabra, hasta el principio de línea, una corrección). */
  function targetOf(event: InputEvent): [number, number] | null {
    const range = event.getTargetRanges?.()[0];
    if (!range) return null;
    const from = toOffset(range.startContainer, range.startOffset, false);
    const to = toOffset(range.endContainer, range.endOffset, range.collapsed);
    return from === null || to === null || to < from ? null : [from, to];
  }

  function onBeforeInput(event: InputEvent) {
    const type = event.inputType;
    if (composing || /Composition/.test(type)) return;
    event.preventDefault();
    readSelection();
    if (type === 'insertText') return void (event.data && replace(event.data, 'type'));
    // Según el motor, Intro llega de una forma o de otra; el salto a secas es Mayús+Intro.
    if (type === 'insertParagraph' || (type === 'insertLineBreak' && !shift)) return void edit(newLine(text, start, end), 'line');
    if (type === 'insertLineBreak') return replace(text.includes('\r\n') ? '\r\n' : '\n', 'line');
    if (type === 'insertReplacementText') {
      const word = event.data ?? event.dataTransfer?.getData('text/plain');
      const target = targetOf(event);
      if (word && target) apply(target[0], target[1], word, [target[0] + word.length, target[0] + word.length], 'fix');
      return;
    }
    if (type === 'historyUndo') return travel(undo, redo, true);
    if (type === 'historyRedo') return travel(redo, undo, false);
    if (!type.startsWith('delete')) return;
    if (start !== end) return replace('', 'erase');
    let [from, to] = [start, end];
    if (type === 'deleteContentBackward') from = characterStep(text, start, true);
    else if (type === 'deleteContentForward') to = characterStep(text, start, false);
    else if (type === 'deleteWordBackward') from = wordStep(text, start, true);
    else if (type === 'deleteWordForward') to = wordStep(text, start, false);
    else {
      const target = targetOf(event);
      if (target && target[0] !== target[1]) [from, to] = target;
      else if (/Backward/.test(type)) from = characterStep(text, start, true);
      else to = characterStep(text, start, false);
    }
    if (from !== to) apply(from, to, '', [from, from], 'erase');
  }

  /** Lo que ha quedado en pantalla tras un cambio que hizo el navegador. */
  function domText(): string {
    let out = '';
    const visit = (node: Node) => {
      if (isText(node)) out += node.data;
      else if (node.nodeName === 'BR') { if (node.parentNode !== root.lastElementChild && node.parentNode?.childNodes.length !== 1) out += '\n'; }
      else node.childNodes.forEach(visit);
    };
    visit(root);
    return out;
  }

  /** Pasa al modelo lo que el navegador escribió por su cuenta y repinta. */
  function absorb(data: string | null) {
    const origin = composed ?? { text, start, end };
    composed = null;
    // Al componer en una línea vacía o sobre varias líneas, el navegador se lleva algún salto de más:
    // manda dónde se empezó y lo que se confirmó, no lo que quedó en pantalla.
    const next = data === null ? domText() : origin.text.slice(0, origin.start) + data + origin.text.slice(origin.end);
    if (next === text) {
      // Composición cancelada, o un repintado que el navegador deshizo.
      paint(true);
      writeSelection();
      return;
    }
    let from = 0;
    const limit = Math.min(text.length, next.length);
    while (from < limit && text[from] === next[from]) from += 1;
    let tail = 0;
    while (tail < limit - from && text[text.length - 1 - tail] === next[next.length - 1 - tail]) tail += 1;
    // Con letras repetidas («aa» → «aaa») el cambio puede caer en varios sitios: el del cursor.
    if (data !== null) {
      from = origin.start;
      tail = text.length - origin.end;
    }
    const insert = next.slice(from, next.length - tail);
    const to = text.length - tail;
    const caret = from + insert.length;
    undo.push({ from, removed: text.slice(from, to), inserted: insert, before: [origin.start, origin.end], after: [caret, caret], kind: 'type', at: Date.now() });
    redo = [];
    change(from, to, insert, [caret, caret], true);
  }

  // --- Eventos ---

  const onCompositionStart = (event: CompositionEvent) => {
    readSelection();
    composing = true;
    composed = { text, start, end };
    // Recomponer una palabra ya escrita: el método de entrada la trae, y es lo que se va a sustituir.
    const again = event.data;
    if (again && start === end) {
      for (let from = Math.max(0, start - again.length); from <= start; from++) {
        if (text.startsWith(again, from)) { composed = { text, start: from, end: from + again.length }; break; }
      }
    }
  };
  const onCompositionEnd = (event: CompositionEvent) => {
    composing = false;
    const before = text;
    absorb(event.data ?? '');
    const waiting = pending;
    pending = null;
    // Lo que llegó a media composición solo vale si no se ha escrito nada: el cambio propio ya
    // avisa y trae sus marcas al día.
    if (waiting && text === before) update(waiting.text, waiting.ranges, waiting.widgets);
  };
  const onInput = (event: Event) => {
    // Quien asigna `value` avisa con su propio evento, como en un `textarea`.
    if (!event.isTrusted) return options.onchange(text);
    if (!composing) absorb(null);
  };

  const isUndo = (event: KeyboardEvent) => (event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 'z';
  /**
   * Las flechas de lado y el principio o el fin del documento van letra a letra por el Markdown: el
   * navegador se saltaría los signos que la línea de al lado aún tiene ocultos. Lo demás (arriba,
   * abajo, palabras, texto de derecha a izquierda) lo mueve él.
   */
  function step(event: KeyboardEvent): boolean {
    const { key, shiftKey, ctrlKey, metaKey, altKey } = event;
    if (altKey || metaKey) return false;
    const side = key === 'ArrowLeft' || key === 'ArrowRight';
    const edge = ctrlKey && (key === 'Home' || key === 'End');
    if (!edge && (!side || ctrlKey)) return false;
    const focus = backward ? start : end;
    const anchor = backward ? end : start;
    if (side && /[\u0590-\u08ff\u200f\u202a-\u202e\u2066-\u2069\ufb1d-\ufefc]/.test(lines[lineIndexAt(lines, focus)].text)) return false;
    const back = key === 'ArrowLeft' || key === 'Home';
    const to = edge ? (back ? 0 : text.length) : !shiftKey && start !== end ? (back ? start : end) : characterStep(text, focus, back);
    start = shiftKey ? Math.min(anchor, to) : to;
    end = shiftKey ? Math.max(anchor, to) : to;
    backward = shiftKey && to < anchor;
    reveal();
    writeSelection();
    showCaret();
    tell(true);
    return true;
  }

  let shift = false;
  function onKeyDown(event: KeyboardEvent) {
    shift = event.shiftKey;
    if (composing || event.isComposing) return;
    if (isUndo(event)) {
      event.preventDefault();
      if (event.shiftKey) travel(redo, undo, false);
      else travel(undo, redo, true);
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'y') {
      event.preventDefault();
      return travel(redo, undo, false);
    }
    readSelection();
    if (step(event)) return event.preventDefault();
    if (options.onkey?.(event)) {
      event.preventDefault();
      event.stopPropagation();
    }
  }

  const picked = () => text.slice(start, end);
  const onCopy = (event: ClipboardEvent) => {
    readSelection();
    if (start === end || !event.clipboardData) return;
    event.preventDefault();
    event.clipboardData.setData('text/plain', picked());
    if (event.type === 'cut') replace('', 'cut');
  };
  const asText = (data: DataTransfer | null) => (data?.getData('text/plain') ?? '').replace(/\r\n?/g, '\n');
  const onPaste = (event: ClipboardEvent) => {
    event.preventDefault();
    readSelection();
    const pasted = asText(event.clipboardData);
    if (pasted) replace(text.includes('\r\n') ? pasted.replace(/\n/g, '\r\n') : pasted, 'paste');
  };
  const onDrop = (event: DragEvent) => {
    event.preventDefault();
    const plain = asText(event.dataTransfer);
    const dropped = text.includes('\r\n') ? plain.replace(/\n/g, '\r\n') : plain;
    if (!dropped) return;
    const doc = document as Document & { caretRangeFromPoint?: (x: number, y: number) => Range | null };
    const at = doc.caretRangeFromPoint?.(event.clientX, event.clientY);
    const offset = at && toOffset(at.startContainer, at.startOffset, true);
    if (offset === null || offset === undefined) return;
    root.focus();
    apply(offset, offset, dropped, [offset, offset + dropped.length], 'drop');
  };
  // Arrastrar la propia selección la movería a espaldas del modelo; cortar y pegar hace lo mismo.
  const onDragStart = (event: DragEvent) => event.preventDefault();

  function onSelectionChange() {
    if (composing || document.activeElement !== root) return;
    if (!readSelection()) return;
    if (pointer) tell(false);
    else if (told !== `${start}:${end}`) {
      reveal();
      tell(true);
    }
  }
  const onPointerDown = () => { pointer = true; clearTimeout(revealTimer); };
  function onPointerUp() {
    if (!pointer) return;
    pointer = false;
    clearTimeout(revealTimer);
    revealTimer = setTimeout(() => {
      if (document.activeElement !== root || composing) return;
      readSelection();
      reveal();
      writeSelection();
    }, REVEAL_MS);
    if (document.activeElement === root) {
      readSelection();
      tell(true);
    }
  }
  const onFocus = () => {
    // Con teclado o desde un botón vuelve a donde estaba; con el ratón decide el clic.
    if (pointer) return;
    reveal();
    writeSelection();
    tell(true);
  };
  const onBlur = () => { clearTimeout(revealTimer); if (!composing) reveal(); };

  function update(value: string, marks: readonly MarkRange[], extras: readonly EditorWidget[] = []) {
    if (composing) { pending = { text: value, ranges: marks, widgets: extras }; return; }
    ranges = marks;
    widgets = extras;
    const outside = value !== text;
    if (outside) {
      // El cambio viene de fuera (aceptar una propuesta, volver a una versión): el cursor sigue a su
      // texto y, como en un `textarea`, deshacer no cruza ese punto.
      let head = 0;
      const limit = Math.min(value.length, text.length);
      while (head < limit && value[head] === text[head]) head += 1;
      let tail = 0;
      while (tail < limit - head && value[value.length - 1 - tail] === text[text.length - 1 - tail]) tail += 1;
      const moved = (offset: number) => offset <= head ? offset : offset >= text.length - tail ? offset + value.length - text.length : head;
      [start, end] = [moved(start), moved(end)];
      text = value;
      undo = [];
      redo = [];
    }
    if (paint() || outside) writeSelection();
    // La barra y los campos abiertos trabajan sobre la selección: tienen que saber que se ha movido.
    if (outside) tell(true);
  }

  /** La selección de ahora mismo: `selectionchange` llega un poco después de moverse. */
  const live = () => {
    if (!composing && document.activeElement === root) readSelection();
    return [start, end];
  };

  try { root.contentEditable = 'plaintext-only'; } catch { root.contentEditable = 'true'; }
  Object.defineProperties(root, {
    value: { configurable: true, get: () => text, set: (value: string) => update(String(value), []) },
    selectionStart: { configurable: true, get: () => live()[0] },
    selectionEnd: { configurable: true, get: () => live()[1] },
    setSelectionRange: { configurable: true, value: select },
    labels: { configurable: true, get: () => [document.getElementById(root.getAttribute('aria-labelledby') ?? '')].filter(Boolean) },
  });
  const listeners: [EventTarget, string, (event: any) => void][] = [
    [root, 'beforeinput', onBeforeInput], [root, 'input', onInput], [root, 'keydown', onKeyDown],
    [root, 'compositionstart', onCompositionStart], [root, 'compositionend', onCompositionEnd],
    [root, 'copy', onCopy], [root, 'cut', onCopy], [root, 'paste', onPaste],
    [root, 'drop', onDrop], [root, 'dragstart', onDragStart],
    [root, 'focus', onFocus], [root, 'blur', onBlur], [root, 'pointerdown', onPointerDown],
    [document, 'pointerup', onPointerUp], [document, 'pointercancel', onPointerUp], [document, 'selectionchange', onSelectionChange],
  ];
  // Lo que pasa en los botones de una propuesta no es escribir en el documento.
  const mine = (handler: (event: any) => void) => (event: Event) => { if (event.target === root || !(event.target as Element).closest?.('.extra')) handler(event); };
  for (const entry of listeners) if (entry[0] === root) entry[2] = mine(entry[2]);
  for (const [target, type, handler] of listeners) target.addEventListener(type, handler);
  paint(true);

  return {
    update,
    /** Aplica una orden de formato como un solo paso de deshacer. */
    edit: (command: (text: string, start: number, end: number) => TextEdit | null) => edit(command(text, start, end)),
    select,
    /** Caja de la selección en la ventana, para colocar algo a su lado. */
    selectionBox(): DOMRect | null {
      if (start === end) return null;
      const range = document.createRange();
      range.setStart(...toDom(start));
      range.setEnd(...toDom(end));
      const boxes = [...range.getClientRects()].filter((box) => box.width > 0);
      return boxes[0] ?? null;
    },
    showCaret,
    destroy() {
      clearTimeout(revealTimer);
      for (const [target, type, handler] of listeners) target.removeEventListener(type, handler);
    },
  };
}

/** Marcas en pantalla de un comentario, para medir o señalar. */
export const marksOf = (root: ParentNode | undefined, id: number) => [...(root?.querySelectorAll<HTMLElement>(`mark[data-ids~="${id}"]`) ?? [])];

/** Líneas pintadas con su Markdown a la vista, sin editor. */
export function sourceNodes(source: string): Node[] {
  return readFormat(source).filter((line) => line.text || line.eol).map((line) => {
    const el = paintLine(line);
    el.classList.add('on');
    return el;
  });
}

/** Líneas pintadas con su formato y sin signos, menos donde los signos son lo único que hay. */
export function formattedNodes(lines: readonly FormatLine[], separators: boolean): Node[] {
  return lines.map((line) => {
    const el = paintLine(line);
    if (line.block === 'fence' || (line.block === 'tsep' && (separators || line.text.includes(':')))) el.classList.add('on');
    return el;
  });
}

/** Lo que se ve de [from, to) de una línea, con su formato. Vacío si solo son signos. */
export function shownNodes(line: FormatLine, from: number, to: number): Node[] {
  if (ALL_SIGNS.has(line.block)) return [document.createTextNode(line.text.slice(from, to))];
  if (line.block === 'ul') from = Math.max(from, line.prefix);
  const spans = line.spans.filter((span) => span.to > from && span.from < to && !(line.block === 'ol' && span.to <= line.prefix));
  const cuts = [...new Set([from, to, ...spans.flatMap((span) => [Math.max(from, span.from), Math.min(to, span.to)])])].sort((a, b) => a - b);
  return cuts.slice(0, -1).flatMap((at, i): Node[] => {
    const kinds = spans.filter((span) => span.from <= at && span.to > at).map((span) => span.kind);
    if (kinds.includes('mark')) return [];
    const node = document.createTextNode(line.text.slice(at, cuts[i + 1]));
    if (!kinds.length) return [node];
    const el = document.createElement('span');
    el.className = kinds.join(' ');
    el.append(node);
    return [el];
  });
}

/** Vista «Leer»: el mismo formato, con elementos semánticos y sin signos. Solo nodos, nunca HTML. */
export function readingNodes(source: string): Node[] {
  const lines = formatLines(source);
  const out: Node[] = [];
  const make = <K extends keyof HTMLElementTagNameMap>(tag: K, ...children: Node[]) => {
    const el = document.createElement(tag);
    el.append(...children);
    return el;
  };
  /** Texto de [from, to) de la línea, con su formato y sin las marcas. */
  const inline = (line: FormatLine, from: number, to: number): Node[] => {
    const spans = line.spans.filter((span) => span.to > from && span.from < to);
    const cuts = [...new Set([from, to, ...spans.flatMap((span) => [Math.max(from, span.from), Math.min(to, span.to)])])].sort((a, b) => a - b);
    const nodes: Node[] = [];
    let anchor: { span: object; el: HTMLElement } | undefined;
    for (let i = 0; i < cuts.length - 1; i++) {
      const inside = spans.filter((span) => span.from <= cuts[i] && span.to > cuts[i]);
      if (inside.some((span) => span.kind === 'mark')) continue;
      let node: Node = document.createTextNode(line.text.slice(cuts[i], cuts[i + 1]));
      const has = (kind: string) => inside.some((span) => span.kind === kind);
      if (has('code')) node = make('code', node);
      if (has('em')) node = make('em', node);
      if (has('strong')) node = make('strong', node);
      const link = inside.find((span) => span.kind === 'link');
      if (link && anchor?.span !== link) {
        const el = make('a');
        // Las mismas reglas que en el chat: solo http(s), y se abre fuera de la app (installLinkHandler).
        el.className = 'md-link';
        el.setAttribute('href', link.url!);
        el.title = link.url!;
        nodes.push(el);
        anchor = { span: link, el };
      }
      if (link) anchor!.el.append(node);
      else nodes.push(node);
    }
    return nodes;
  };
  const body = (line: FormatLine) => inline(line, line.prefix, line.text.length);
  for (let i = 0; i < lines.length;) {
    const line = lines[i];
    const run = (same: (next: FormatLine) => boolean) => {
      const taken = [line];
      while (++i < lines.length && same(lines[i])) taken.push(lines[i]);
      return taken;
    };
    const withBreaks = (taken: FormatLine[]) => taken.flatMap((item, at) => (at ? [document.createElement('br') as Node, ...body(item)] : body(item)));
    if (/^h\d$/.test(line.block)) { out.push(make(line.block as 'h1', ...body(line))); i += 1; }
    else if (line.block === 'rule') { out.push(make('hr')); i += 1; }
    else if (line.block === 'p') out.push(make('p', ...withBreaks(run((next) => next.block === 'p'))));
    else if (line.block === 'quote') out.push(make('blockquote', make('p', ...withBreaks(run((next) => next.block === 'quote')))));
    else if (line.block === 'fence') {
      const code = run((next) => next.group === line.group).filter((item) => item.block === 'code');
      const pre = make('pre', make('code', document.createTextNode(code.map((item) => item.text).join('\n'))));
      pre.tabIndex = 0;
      pre.setAttribute('aria-label', 'Bloque de código');
      out.push(pre);
    } else if (line.block === 'thead') {
      const rows = run((next) => next.group === line.group).filter((item) => item.block !== 'tsep');
      const table = make('table');
      rows.forEach((row, at) => {
        const cells = row.cells.map(({ from, to }) => {
          const cell = make(at ? 'td' : 'th', ...inline(row, from, to));
          if (!at) cell.setAttribute('scope', 'col');
          return cell;
        });
        const group = at ? table.tBodies[0] ?? table.createTBody() : table.createTHead();
        group.append(make('tr', ...cells));
      });
      const box = make('div', table);
      box.className = 'table';
      box.tabIndex = 0;
      box.setAttribute('role', 'region');
      box.setAttribute('aria-label', 'Tabla del documento');
      out.push(box);
    } else if (line.block === 'ul' || line.block === 'ol') {
      const items = run((next) => next.block === 'ul' || next.block === 'ol');
      const open: { indent: number; list: HTMLElement; kind: string }[] = [];
      for (const item of items) {
        while (open.length && (item.indent < open.at(-1)!.indent || (item.indent === open.at(-1)!.indent && item.block !== open.at(-1)!.kind))) open.pop();
        if (!open.length || item.indent > open.at(-1)!.indent) {
          const list = make(item.block as 'ul' | 'ol');
          const first = Number.parseInt(item.text.slice(item.lead), 10);
          if (item.block === 'ol' && first !== 1) list.setAttribute('start', String(first));
          const parent = open.at(-1)?.list.lastElementChild;
          if (parent) parent.append(list);
          else out.push(list);
          open.push({ indent: item.indent, list, kind: item.block });
        }
        open.at(-1)!.list.append(make('li', ...body(item)));
      }
    } else i += 1;
  }
  return out;
}
