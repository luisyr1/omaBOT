// Diapositivas aprobadas (#925): aprobar guarda una copia del texto, los datos y las notas. Lo que venga después, a mano
// o del bot, cambia el borrador y nunca esa copia. El PPTX de lo aprobado se genera entero con el constructor de siempre:
// se conserva el contenido, no el dibujo exacto.
import type { LocalStorageLike } from './draft-storage.ts';
import { DECK_LOOK } from './presentation-pptx.ts';
import { readApprovals, restorePresentationDraft, type PresentationChart, type PresentationDraft, type Slide, type SlideApproval } from './presentation-draft.ts';
import { insertAfter, preceding, sameSlide } from './slide-proposal.ts';

/** `gone`: se aprobó, pero ya no está en el borrador. */
export type ApprovalState = 'none' | 'approved' | 'changed' | 'gone';

/** La que lleva el gráfico, y con él los datos. */
const CHART_SLIDE = 'slide-results';
const sameChart = (a: PresentationChart, b: PresentationChart) => chartText(a) === chartText(b);
/** Los datos del gráfico en líneas, para compararlos y enseñarlos. */
export function chartText({ title, metric, unit, source, report, points }: PresentationChart): string {
  return [title, `${metric} (${unit})`, ...points.map((point) => `${point.label}: ${point.value} ${unit} (${point.numerator} de ${point.denominator})`),
    `Impresiones: ${report.impressions}. Clics: ${report.clicks}. Conversiones: ${report.conversions}. Gasto: ${report.spend} ${report.currency}. Ingresos: ${report.revenue} ${report.currency}`, `Fuente: ${source}`].join('\n');
}

export const approvalOf = (draft: PresentationDraft, slideId: string): SlideApproval | undefined => draft.approved?.find((item) => item.slide.id === slideId);

export function approvalState(draft: PresentationDraft, slideId: string): ApprovalState {
  const approval = approvalOf(draft, slideId);
  if (!approval) return 'none';
  const slide = draft.slides.find((item) => item.id === slideId);
  if (!slide) return 'gone';
  return sameSlide(slide, approval.slide) && (!approval.chart || sameChart(approval.chart, draft.chart)) ? 'approved' : 'changed';
}
export const goneApprovals = (draft: PresentationDraft): SlideApproval[] => (draft.approved ?? []).filter((item) => approvalState(draft, item.slide.id) === 'gone');
/** El diseño de las presentaciones ya no es el de cuando se aprobó. No quita la aprobación: se avisa. */
export const lookChanged = (approval: SlideApproval | undefined): boolean => !!approval && approval.look !== DECK_LOOK;

function put(draft: PresentationDraft, approved: SlideApproval[]): PresentationDraft {
  const { approved: _, ...rest } = draft;
  return approved.length ? { ...rest, approved } : rest;
}

/** Fija la diapositiva tal como está ahora; sustituye a lo que hubiera aprobado de ella. */
export function approveSlide(draft: PresentationDraft, slideId: string): PresentationDraft {
  const slide = draft.slides.find((item) => item.id === slideId);
  if (!slide) return draft;
  const approval = structuredClone({ slide, ...(slideId === CHART_SLIDE ? { chart: draft.chart } : {}), follows: preceding(draft.slides, slideId), look: DECK_LOOK });
  return put(draft, [...(draft.approved ?? []).filter((item) => item.slide.id !== slideId), approval]);
}

export function withdrawApproval(draft: PresentationDraft, slideId: string): PresentationDraft {
  return approvalOf(draft, slideId) ? put(draft, draft.approved!.filter((item) => item.slide.id !== slideId)) : draft;
}

/** Vuelve a lo aprobado. Si la diapositiva se había quitado, entra otra vez en su sitio. */
export function backToApproved(draft: PresentationDraft, slideId: string): PresentationDraft {
  const approval = approvalOf(draft, slideId);
  if (!approval) return draft;
  const { slide, chart } = structuredClone(approval);
  const here = draft.slides.some((item) => item.id === slideId);
  return { ...draft, ...(chart ? { chart } : {}), slides: here ? draft.slides.map((item) => (item.id === slideId ? slide : item)) : insertAfter(draft.slides, approval.follows, slide) };
}

export interface ApprovedChange { key: string; field: 'title' | 'element' | 'notes' | 'chart' | 'order'; elementId?: string; before: string; after: string }
/** Qué es distinto entre lo aprobado (`before`) y lo de ahora (`after`). */
export function approvedChanges(draft: PresentationDraft, slideId: string): ApprovedChange[] {
  const approval = approvalOf(draft, slideId);
  const slide = draft.slides.find((item) => item.id === slideId);
  if (!approval || !slide) return [];
  const found: ApprovedChange[] = [];
  const add = (field: ApprovedChange['field'], before: string, after: string, elementId?: string) => {
    if (before !== after) found.push({ key: `${field} ${elementId ?? ''}`, field, elementId, before, after });
  };
  const was = approval.slide;
  add('title', was.title, slide.title);
  const ids = [...new Set([...was.elements, ...slide.elements].map((element) => element.id))];
  const text = (from: Slide, id: string) => from.elements.find((element) => element.id === id)?.text ?? '';
  for (const id of ids) add('element', text(was, id), text(slide, id), id);
  add('notes', was.notes, slide.notes);
  if (approval.chart) add('chart', chartText(approval.chart), chartText(draft.chart));
  // Mismos textos, pero con los puntos en otro orden, o con uno vacío de más o de menos.
  if (!found.length && approvalState(draft, slideId) === 'changed') add('order', was.elements.map((element) => element.text).join('\n'), slide.elements.map((element) => element.text).join('\n') || ' ');
  return found;
}

export type ApprovedDeck = { ok: true; draft: PresentationDraft; /** De estas va lo aprobado, no lo de ahora. */ older: Slide[] } | { ok: false; missing: Slide[]; gone: Slide[] };
/**
 * La presentación solo con lo aprobado, en el orden de ahora. Se niega si alguna no se ha aprobado nunca o si una
 * aprobada se ha quitado del borrador y la persona aún no ha dicho si también se va de lo aprobado.
 */
export function approvedDeck(draft: PresentationDraft): ApprovedDeck {
  const missing = draft.slides.filter((slide) => !approvalOf(draft, slide.id));
  const gone = goneApprovals(draft).map((item) => item.slide);
  if (missing.length || gone.length || !draft.slides.length) return { ok: false, missing, gone };
  return {
    ok: true,
    draft: { slides: draft.slides.map((slide) => approvalOf(draft, slide.id)!.slide), comments: [], chart: approvalOf(draft, CHART_SLIDE)?.chart ?? draft.chart },
    older: draft.slides.filter((slide) => approvalState(draft, slide.id) === 'changed'),
  };
}

// Una versión anterior de la aplicación abre este borrador, pero al guardarlo se deja lo aprobado por el camino. Por eso
// hay una copia en su propia clave, que solo cuenta si el borrador guardado ha perdido lo suyo.
const copyKey = (key: string) => `${key}:aprobadas`;
const approvedIn = (raw: string | null): SlideApproval[] => {
  try { return readApprovals((JSON.parse(raw ?? 'null') as PresentationDraft | null)?.approved); } catch { return []; }
};

/**
 * El almacenamiento de este borrador: cada vez que se guarda, deja al día la copia de lo aprobado. El borrador va
 * primero: si no cabe, la copia le deja su sitio, siempre que no sea lo único que queda de lo aprobado.
 */
export function approvalStorage(getStorage: () => LocalStorageLike | undefined, key: string): () => LocalStorageLike | undefined {
  const name = copyKey(key);
  /** Quitar y reponer la copia avisa a las otras ventanas: dos sin sitio no pueden hacerlo sin parar. */
  let tried = false;
  return () => {
    const target = getStorage();
    if (!target) return undefined;
    const save = (value: string) => {
      try { target.setItem(key, value); } catch (error) {
        const copy = target.getItem(name);
        const spare = approvedIn(target.getItem(key)).length > 0;
        if (copy === null || (tried && !spare)) throw error;
        target.removeItem(name);
        try { target.setItem(key, value); } catch (again) {
          if (!spare) { tried = true; target.setItem(name, copy); }
          throw again;
        }
      }
      tried = false;
      const approved = approvedIn(value);
      const copy = approved.length ? JSON.stringify(approved) : null;
      if (copy === target.getItem(name)) return;
      // Una copia atrasada devolvería lo que ya no está aprobado: si la nueva no cabe, ninguna.
      target.removeItem(name);
      if (copy !== null) try { target.setItem(name, copy); } catch { /* Lo aprobado está en el borrador. */ }
    };
    return {
      get length() { return target.length; },
      key: (at) => target.key(at), getItem: (item) => target.getItem(item), removeItem: (item) => target.removeItem(item),
      setItem: (item, value) => (item === key ? save(value) : target.setItem(item, value)),
    };
  };
}

/**
 * Abre lo guardado. Si lo escribió una versión anterior, recupera lo aprobado de su copia. Lo que viene de memoria
 * porque no se pudo guardar ya es lo último que decidió la persona: ahí la copia devolvería lo que ella retiró.
 */
export function openPresentation(getStorage: () => LocalStorageLike | undefined, raw: string | null, key: string): PresentationDraft {
  const draft = restorePresentationDraft(raw);
  if (raw === null || draft.approved) return draft;
  try {
    const target = getStorage();
    if (target?.getItem(key) !== raw) return draft;
    return put(draft, readApprovals(JSON.parse(target.getItem(copyKey(key)) ?? 'null')));
  } catch { return draft; }
}
