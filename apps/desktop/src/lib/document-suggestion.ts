// Propuestas del bot dentro del propio documento (#1248): lo viejo se tacha en su sitio y lo nuevo se
// enseña al lado, con sus botones. Nada de eso es texto del documento: va en elementos con «shadow
// DOM», que no cuentan en `textContent`, así que lo que hay en pantalla sigue siendo el Markdown.

import css from './document-editor.css?inline';
import { decisionGuard, guardDecisions } from './decision-guard';
import { formattedNodes, shownNodes, sourceNodes, type EditorWidget } from './document-editor';
import { formatLines, lineIndexAt, readFormat, wordChanges, type FormatLine, type InlineChange } from './document-format';
import { changeScope, formatNotes, type TextChange } from './format-changes';
import type { MarkRange } from './draft-margin';
import { hasHidden, revealHidden, visibleParts } from './hidden-text';

export interface Suggestion { id: number; start: number; removed: string; inserted: string }

export interface SuggestionActions {
  decide: (id: number, accept: boolean) => void;
  /** Pasa al cambio siguiente (1) o al anterior (-1). */
  step: (id: number, by: 1 | -1) => void;
  leave: () => void;
}

let sheet: CSSStyleSheet | undefined;
const SHEET = `
  :host { all: initial; font: 500 16px/1.7 var(--sans); color: var(--text); }
  :host([data-part='text']) { font: inherit; margin-inline-start: 4px; }
  ins.doc { font: inherit; letter-spacing: inherit; }
  ins { border-radius: 3px; background: color-mix(in srgb, var(--green) 24%, transparent); box-shadow: 0 2px 0 var(--green); color: var(--text-strong); text-decoration: none; white-space: pre-wrap; }
  .box { display: grid; gap: 8px; margin: 4px 0 10px; padding: 8px 10px 8px 14px; border-inline-start: 3px solid var(--purple); border-radius: 0 10px 10px 0; background: color-mix(in srgb, var(--purple) 11%, transparent); white-space: normal; }
  .new { border-radius: 8px; padding: 6px 10px; background: color-mix(in srgb, var(--green) 13%, transparent); }
  .new .doc.write { min-height: 0; cursor: auto; font-size: 1em; }
  .hidden, .doc mark.hidden { padding: 0 3px; border-radius: 4px; background: var(--red); color: var(--on-accent); font: 600 0.8em var(--mono); }
  .notes { margin: 0; padding: 0; list-style: none; font-size: 13.5px; overflow-wrap: anywhere; }
  .notes li { padding: 3px 8px; border-radius: 6px; background: var(--warning-wash); color: var(--text-strong); }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .box:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .box { position: relative; }
  .row { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-size: 13px; color: var(--soft); }
  .row span { margin-inline-end: auto; padding-inline-end: 8px; }
  button { min-height: 32px; padding: 4px 13px; border: 1px solid var(--control-line); border-radius: 9px; background: var(--surface); color: var(--text-strong); font: 600 13px var(--sans); cursor: pointer; }
  button:hover { background: var(--bg-dark); }
  button.yes { border-color: transparent; background: var(--green); color: var(--on-accent); }
  button:focus-visible { outline: 2px solid var(--cyan); outline-offset: 2px; }
`;
function shadow(host: HTMLElement) {
  const root = host.shadowRoot ?? host.attachShadow({ mode: 'open' });
  try {
    if (!sheet) { sheet = new CSSStyleSheet(); sheet.replaceSync(css + SHEET); }
    root.adoptedStyleSheets = [sheet];
  } catch {
    // Un motor sin hojas compartidas (o una ventana distinta de la que creó esta) lleva la suya.
    const style = document.createElement('style');
    style.textContent = css + SHEET;
    return { replaceChildren: (...nodes: Node[]) => root.replaceChildren(style, ...nodes) };
  }
  return root;
}

/** `text` con lo que no se ve escrito como código y resaltado. */
function visible(text: string): Node[] {
  return visibleParts(text).map((part) => {
    if (!part.hidden) return document.createTextNode(part.text);
    const mark = document.createElement('mark');
    mark.className = 'hidden';
    mark.title = 'Carácter que no se ve en el texto';
    mark.textContent = part.text;
    return mark;
  });
}
function showHidden(root: Node) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (walker.nextNode()) texts.push(walker.currentNode as Text);
  for (const node of texts) if (hasHidden(node.data)) node.replaceWith(...visible(node.data));
}

/** Lo que un cambio trae y no salta a la vista: formato, a dónde lleva un enlace, letras ocultas o solo espacios. */
export const changeNotes = (item: TextChange, text?: string): readonly string[] => readChange(item, text).notes;

interface ReadChange { at: number; after: FormatLine[]; separators: boolean; notes: string[]; words: InlineChange[] | null }
const seen = new Map<string, ReadChange>();
/** Leer el formato y comparar palabras es lo caro: el mismo cambio se consulta en cada tecla. */
function readChange(item: TextChange, text?: string): ReadChange {
  const { removed, inserted } = item;
  const scope = changeScope(item, text);
  const key = [scope.at, removed, inserted, scope.before].join('\u0000');
  let read = seen.get(key);
  if (!read) {
    if (seen.size > 200) seen.clear();
    const notes = formatNotes(item, scope, revealHidden);
    const count = (source: string) => visibleParts(source).filter((part) => part.hidden).map((part) => part.text);
    const [had, has] = [count(removed), count(inserted)];
    if (had.join() !== has.join()) {
      if (has.length) notes.push(`Trae ${has.length === 1 ? 'un carácter que no se ve' : `${has.length} caracteres que no se ven`}: ${[...new Set(has)].join(' ')}`);
      if (had.length) notes.push(`Había ${had.length === 1 ? 'un carácter que no se ve' : `${had.length} caracteres que no se ven`}: ${[...new Set(had)].join(' ')}`);
    }
    const separators = readFormat(scope.before).some((line) => line.block === 'tsep' && line.start < scope.at + removed.length && line.start + line.text.length > scope.at);
    read = { at: scope.at, after: readFormat(scope.after), separators, notes, words: removed && inserted ? wordChanges(removed, inserted) : null };
    seen.set(key, read);
  }
  return read;
}

/** Lo nuevo de un cambio entre palabras, tal como quedará en su línea. */
function newWords({ after }: ReadChange, from: number, to: number): Node[] {
  const line = after[lineIndexAt(after, from)];
  return shownNodes(line, from - line.start, to - line.start);
}

/** Las líneas nuevas con su aspecto. Si el cambio empieza o acaba a media línea, con sus signos: sueltas se leerían mal. */
function newLines({ at, after, separators }: ReadChange, inserted: string): Node[] {
  const text = inserted.replace(/\r?\n$/, '');
  const lines = after.filter((line) => line.start >= at && line.start < at + inserted.length && line.start + line.text.length <= at + inserted.length);
  const last = lines.at(-1);
  if (lines[0]?.start !== at || !last || last.start + last.text.length < at + text.length) return sourceNodes(text);
  return formattedNodes([...lines.slice(0, -1), { ...last, eol: '' }], separators);
}

function button(label: string, name: string, run: () => void, main = false) {
  const el = document.createElement('button');
  el.type = 'button';
  el.textContent = label;
  el.setAttribute('aria-label', name);
  if (main) el.className = 'yes';
  el.setAttribute('aria-describedby', 'cambio');
  el.addEventListener('click', run);
  return el;
}

function controls(host: HTMLElement, item: Suggestion, read: ReadChange, actions: SuggestionActions) {
  const box = document.createElement('div');
  box.className = 'box';
  box.setAttribute('role', 'group');
  box.tabIndex = -1;
  box.setAttribute('aria-describedby', 'cambio');
  // Una pulsación, una decisión: ni Intro mantenido ni un doble clic deciden también el siguiente.
  box.dataset.decision = `${item.id} ${item.removed} ${item.inserted}`;
  guardDecisions(box);
  box.setAttribute('aria-label', `Cambio ${item.id} propuesto por el bot`);
  if (!read.words && item.inserted.trim()) {
    const fresh = document.createElement('div');
    fresh.className = 'new';
    // Con su aspecto, como el resto del documento; lo que así no se vea lo dicen las notas.
    const source = document.createElement('div');
    source.className = 'doc write';
    source.append(...newLines(read, item.inserted));
    showHidden(source);
    fresh.append(source);
    box.append(fresh);
  }
  const { notes } = read;
  if (notes.length) {
    const list = document.createElement('ul');
    list.className = 'notes';
    list.append(...notes.map((note) => { const li = document.createElement('li'); li.append(...visible(note)); return li; }));
    box.append(list);
  }
  const told = document.createElement('p');
  told.id = 'cambio';
  told.className = 'sr-only';
  told.textContent = [item.removed.trim() && `Se quita: ${revealHidden(item.removed.trim())}.`, item.inserted.trim() && `Se pone: ${revealHidden(item.inserted.trim())}.`, ...notes].filter(Boolean).join(' ');
  box.append(told);
  const row = document.createElement('div');
  row.className = 'row';
  const title = document.createElement('span');
  // Una línea en blanco que se quita no se puede tachar a la vista: eso lo dicen las notas.
  title.textContent = `Cambio ${item.id}${!item.removed ? ': se añade' : item.inserted.trim() ? '' : item.removed.trim() ? ': se quita lo tachado' : !item.inserted ? ': se quita' : ''}`;
  row.append(title,
    button('Aceptar', `Aceptar el cambio ${item.id}`, () => actions.decide(item.id, true), true),
    button('Rechazar', `Rechazar el cambio ${item.id}`, () => actions.decide(item.id, false)));
  box.append(row);
  box.addEventListener('keydown', (event) => {
    if (event.key === 'F8') actions.step(item.id, event.shiftKey ? -1 : 1);
    else if (event.key === 'Escape') actions.leave();
    else return;
    event.preventDefault();
    event.stopPropagation();
  });
  shadow(host).replaceChildren(box);
}

/** El aspecto de lo nuevo depende también de lo que tenga alrededor. */
const notesKey = ({ notes, after, at }: ReadChange) => `${at}${notes.join()}${after.map((line) => line.block).join()}`;

/** Tachados y añadidos de cada propuesta, colocados sobre `text`. */
export function suggestionView(text: string, items: readonly Suggestion[], actions: SuggestionActions): { ranges: MarkRange[]; widgets: EditorWidget[] } {
  const ranges: MarkRange[] = [];
  const widgets: EditorWidget[] = [];
  if (!items.length) return { ranges, widgets };
  const lines = formatLines(text);
  for (const item of items) {
    const { id, start, removed, inserted } = item;
    const read = readChange(item, text);
    const changes = read.words;
    if (changes) {
      let shift = 0;
      changes.forEach((change, i) => {
        const at = start + change.at;
        if (change.removed) ranges.push({ start: at, end: at + change.removed, kind: 'change' });
        const from = read.at + change.at + shift;
        shift += change.inserted.length - change.removed;
        // Si solo cambian signos no hay nada que enseñar aquí: lo dicen las notas.
        if (newWords(read, from, from + change.inserted.length).length) widgets.push({
          key: `t${id}.${i}:${change.inserted}:${notesKey(read)}`, at: at + change.removed, place: 'inline', part: 'text', id,
          build: (host) => {
            const ins = document.createElement('ins');
            ins.className = 'doc';
            ins.append(...newWords(read, from, from + change.inserted.length));
            showHidden(ins);
            shadow(host).replaceChildren(ins);
          },
        });
      });
    } else if (removed) ranges.push({ start, end: start + removed.length, kind: 'change' });
    // Los botones van bajo la última línea tocada. Una línea nueva cuelga de la anterior a su sitio.
    const size = removed.replace(/\r?\n$/, '').length;
    let at = removed ? start + size : Math.max(0, start - (text[start - 1] === '\n' ? 1 : 0));
    let place: EditorWidget['place'] = !removed && start === 0 ? 'before' : 'after';
    let line = lineIndexAt(lines, at);
    if (lines[line].cells.length || lines[line].block === 'tsep') {
      // Dentro de una tabla descolocaría las columnas: van debajo de ella.
      const { group } = lines[line];
      while (lines[line + 1]?.group === group) line += 1;
      if (lines[line + 1]) { line += 1; place = 'before'; }
      at = lines[line].start;
    }
    widgets.push({ key: `c${id}:${changes ? 'w' : 'b'}${removed.length}:${inserted}:${notesKey(read)}`, at, place, part: 'controls', id, build: (host) => controls(host, item, read, actions) });
  }
  return { ranges, widgets };
}

/**
 * Lleva el foco a un cambio, no a su botón «Aceptar»: una tecla que ya venía de camino no puede
 * aceptarlo. `false` si no está en pantalla.
 */
export function focusSuggestion(root: ParentNode | undefined, id: number): boolean {
  const host = root?.querySelector<HTMLElement>(`[data-part='controls'][data-suggestion='${id}']`);
  const target = host?.shadowRoot?.querySelector<HTMLElement>('.box');
  if (!host || !target) return false;
  decisionGuard.replaced();
  target.focus({ preventScroll: true });
  host.scrollIntoView?.({ block: 'center' });
  return true;
}
