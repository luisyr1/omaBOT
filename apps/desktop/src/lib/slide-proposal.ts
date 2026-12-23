// Propuesta del bot sobre una presentación (#1248): textos que cambian y puntos o diapositivas que se añaden o se
// quitan, comparando con lo que se le envió. Cada cambio busca su sitio por identificador, no por posición; si el
// texto de ahora no es el que leyó el bot hay conflicto y no se toca.
import type { PresentationDraft, Slide } from './presentation-draft.ts';

export type SlideChangeState = 'open' | 'conflict' | 'done';
interface Base { id: number; status: 'pending' | 'accepted' | 'rejected'; slideId: string }
export type SlideChange =
  | (Base & { kind: 'text'; field: 'title' | 'notes' | 'element'; elementId?: string; before: string; after: string })
  /**
   * Se enseña detrás del punto `after`, o el primero. Al aceptarlo va tras el más cercano de `follows` que siga
   * ahí: así dos novedades seguidas quedan en su orden, se acepten como se acepten.
   */
  | (Base & { kind: 'add-point'; elementId: string; after: string | null; follows: string[]; text: string })
  | (Base & { kind: 'drop-point'; elementId: string; text: string })
  | (Base & { kind: 'add-slide'; after: string | null; follows: string[]; slide: Slide })
  | (Base & { kind: 'drop-slide'; slide: Slide });

/** Una diapositiva como la devuelve el bot; lo que no trae, no cambia. */
export interface ProposedSlide { id: string; title?: string; notes?: string; elements?: { id: string; text: string }[] }

/** Los que van delante de `id`, del más cercano al más lejano. */
export const preceding = (items: readonly { id: string }[], id: string) => items.slice(0, items.findIndex((item) => item.id === id)).map((item) => item.id).reverse();

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isKey = (value: unknown): value is string => typeof value === 'string' && value.trim() !== '';
const unique = (ids: string[]) => new Set(ids).size === ids.length;
const optionalText = (value: unknown): value is string | undefined => value === undefined || typeof value === 'string';

function slidesOf(value: unknown): ProposedSlide[] | null {
  const list = Array.isArray(value) ? value : isObject(value) ? value.slides : undefined;
  if (!Array.isArray(list) || !list.length) return null;
  const slides: ProposedSlide[] = [];
  for (const item of list) {
    if (!isObject(item) || !isKey(item.id) || !optionalText(item.title) || !optionalText(item.notes)) return null;
    const { elements } = item;
    if (elements !== undefined && !(Array.isArray(elements) && elements.every((element) => isObject(element) && isKey(element.id) && typeof element.text === 'string')
      && unique(elements.map((element) => element.id)))) return null;
    slides.push({ id: item.id, title: item.title, notes: item.notes, elements: elements?.map(({ id, text }: { id: string; text: string }) => ({ id, text })) });
  }
  return unique(slides.map((slide) => slide.id)) ? slides : null;
}

/** Diapositivas de la respuesta del bot: un bloque `json` o el texto entero. `null` si no se entiende. */
export function readPresentationProposal(text: string): ProposedSlide[] | null {
  const blocks = [...text.matchAll(/```(?:json)?\s*\r?\n([\s\S]*?)\r?\n\s*```/gi)].map((match) => match[1]);
  const first = text.indexOf('{');
  for (const candidate of [...blocks, text, first >= 0 ? text.slice(first, text.lastIndexOf('}') + 1) : '']) {
    try {
      const slides = slidesOf(JSON.parse(candidate));
      if (slides) return slides;
    } catch { /* No es JSON: se prueba con lo siguiente. */ }
  }
  return null;
}

/** Lo que cambia entre lo enviado y la respuesta. `reordered`: además trae otro orden, que no se aplica. */
export function slideChanges(base: readonly Slide[], proposed: readonly ProposedSlide[]): { changes: SlideChange[]; reordered: boolean } {
  const changes: SlideChange[] = [];
  let id = 1;
  const start = (slideId: string) => ({ id: id++, status: 'pending' as const, slideId });
  const theirs = new Map(proposed.map((slide) => [slide.id, slide]));
  const mine = new Set(base.map((slide) => slide.id));
  const added = (after: string | null) => {
    // Las nuevas van tras la última conocida que las precede.
    let last: string | null = null;
    for (const slide of proposed) {
      if (!mine.has(slide.id) && last === after) {
        changes.push({ ...start(slide.id), kind: 'add-slide', after, follows: preceding(proposed, slide.id), slide: { id: slide.id, title: slide.title ?? '', notes: slide.notes ?? '', elements: slide.elements ?? [] } });
      }
      if (mine.has(slide.id)) last = slide.id;
    }
  };
  added(null);
  for (const slide of base) {
    const next = theirs.get(slide.id);
    if (!next) changes.push({ ...start(slide.id), kind: 'drop-slide', slide });
    else {
      const text = (field: 'title' | 'notes' | 'element', before: string, after: string | undefined, elementId?: string) => {
        if (after !== undefined && after !== before) changes.push({ ...start(slide.id), kind: 'text', field, elementId, before, after });
      };
      text('title', slide.title, next.title);
      if (next.elements) {
        const points = new Map(next.elements.map((element) => [element.id, element.text]));
        const known = new Set(slide.elements.map((element) => element.id));
        const news = (after: string | null) => {
          let last: string | null = null;
          for (const element of next.elements!) {
            if (known.has(element.id)) last = element.id;
            else if (last === after) changes.push({ ...start(slide.id), kind: 'add-point', elementId: element.id, after, follows: preceding(next.elements!, element.id), text: element.text });
          }
        };
        news(null);
        for (const element of slide.elements) {
          if (points.has(element.id)) text('element', element.text, points.get(element.id), element.id);
          else changes.push({ ...start(slide.id), kind: 'drop-point', elementId: element.id, text: element.text });
          news(element.id);
        }
      }
      text('notes', slide.notes, next.notes);
    }
    added(slide.id);
  }
  const order = (ids: string[], other: { has(id: string): boolean }) => ids.filter((key) => other.has(key)).join('\n');
  const swapped = (a: readonly { id: string }[], b: readonly { id: string }[]) =>
    order(a.map((item) => item.id), new Set(b.map((item) => item.id))) !== order(b.map((item) => item.id), new Set(a.map((item) => item.id)));
  return { changes, reordered: swapped(base, proposed) || base.some((slide) => swapped(slide.elements, theirs.get(slide.id)?.elements ?? [])) };
}

export const sameSlide = (a: Slide, b: Slide) => a.title === b.title && a.notes === b.notes
  && a.elements.length === b.elements.length && a.elements.every((element, i) => element.id === b.elements[i].id && element.text === b.elements[i].text);

/** Lo que hay ahora donde va el cambio; nada si ese sitio ya no está. */
export function currentSlideText(change: SlideChange, slides: readonly Slide[]): string | undefined {
  const slide = slides.find((item) => item.id === change.slideId);
  if (change.kind === 'text' && change.field !== 'element') return slide?.[change.field];
  return 'elementId' in change ? slide?.elements.find((element) => element.id === change.elementId)?.text : undefined;
}

export function slideChangeState(change: SlideChange, slides: readonly Slide[]): SlideChangeState {
  if (change.status !== 'pending') return 'done';
  const slide = slides.find((item) => item.id === change.slideId);
  if (change.kind === 'add-slide') return !slide ? 'open' : sameSlide(slide, change.slide) ? 'done' : 'conflict';
  if (change.kind === 'drop-slide') return !slide ? 'done' : sameSlide(slide, change.slide) ? 'open' : 'conflict';
  if (!slide) return 'conflict';
  const now = currentSlideText(change, slides);
  if (change.kind === 'add-point') return now === undefined ? 'open' : now === change.text ? 'done' : 'conflict';
  if (change.kind === 'drop-point') return now === undefined ? 'done' : now === change.text ? 'open' : 'conflict';
  return now === change.before ? 'open' : now === change.after ? 'done' : 'conflict';
}

export function insertAfter<T extends { id: string }>(items: readonly T[], follows: string[], item: T): T[] {
  const near = follows.find((id) => items.some((other) => other.id === id));
  const at = near === undefined ? 0 : items.findIndex((other) => other.id === near) + 1;
  return [...items.slice(0, at), item, ...items.slice(at)];
}

function apply(slides: readonly Slide[], change: SlideChange): Slide[] {
  if (change.kind === 'add-slide') return insertAfter(slides, change.follows, { ...change.slide, elements: change.slide.elements.map((element) => ({ ...element })) });
  if (change.kind === 'drop-slide') return slides.filter((slide) => slide.id !== change.slideId);
  return slides.map((slide) => {
    if (slide.id !== change.slideId) return slide;
    if (change.kind === 'add-point') return { ...slide, elements: insertAfter(slide.elements, change.follows, { id: change.elementId, text: change.text }) };
    if (change.kind === 'drop-point') return { ...slide, elements: slide.elements.filter((element) => element.id !== change.elementId) };
    if (change.field !== 'element') return { ...slide, [change.field]: change.after };
    return { ...slide, elements: slide.elements.map((element) => (element.id === change.elementId ? { ...element, text: change.after } : element)) };
  });
}

/** Decide a la vez los cambios `ids`. Lo que esté en conflicto no se acepta: sigue pendiente. */
export function decideSlideChanges(draft: PresentationDraft, changes: readonly SlideChange[], ids: readonly number[], accept: boolean): { draft: PresentationDraft; changes: SlideChange[] } {
  const wanted = new Set(ids);
  let slides: Slide[] | undefined;
  const next = changes.map((change): SlideChange => {
    if (!wanted.has(change.id) || change.status !== 'pending') return change;
    if (!accept) return { ...change, status: 'rejected' };
    const now = slides ?? draft.slides;
    if (slideChangeState(change, now) !== 'open') return change;
    slides = apply(now, change);
    return { ...change, status: 'accepted' };
  });
  return { draft: slides ? { ...draft, slides } : draft, changes: next };
}
