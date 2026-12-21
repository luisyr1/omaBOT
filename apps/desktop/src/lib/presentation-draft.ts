export interface SlideElement { id: string; text: string }
export interface Slide { id: string; title: string; elements: SlideElement[]; notes: string }
export interface SlideComment { id: string; slideId: string; elementId: string; quote: string; note: string }
export interface ChartPoint { label: string; value: number; numerator: number; denominator: number }
export interface PresentationChart { title: string; metric: string; unit: string; source: string; report: { impressions: number; clicks: number; conversions: number; spend: number; revenue: number; currency: string }; points: ChartPoint[] }
export interface PresentationDraft { slides: Slide[]; comments: SlideComment[]; chart: PresentationChart }

export function createPresentationDraft(): PresentationDraft {
  return { slides: [
    { id: 'slide-intro', title: 'Objetivo', elements: [{ id: 'title', text: 'Presentación de resultados' }, { id: 'subtitle', text: 'Informe ficticio · campaña de ejemplo' }], notes: 'Objetivo: resumir los resultados de una campaña ficticia.' },
    { id: 'slide-results', title: 'Resultados', elements: [{ id: 'reach', text: 'CTR: 4 % · Conversión por clic: 10 %' }, { id: 'response', text: 'Gasto: 80 EUR · Ingresos: 240 EUR' }], notes: 'Informe sintético #917: 1.000 impresiones, 40 clics, 4 conversiones, 80 EUR de gasto y 240 EUR de ingresos. CTR = clics ÷ impresiones × 100 = 4 %. Conversión por clic = conversiones ÷ clics × 100 = 10 %. Fuente: CSV sintético #917, fila 2; campaña de muestra; periodo abril de 2026. Hipótesis: todas las conversiones se atribuyen a esta campaña. No son resultados reales.' },
    { id: 'slide-explanation', title: 'Explicación', elements: [{ id: 'finding', text: 'La respuesta aumentó durante el periodo' }, { id: 'caveat', text: 'Hipótesis: influyó la frecuencia de publicación' }], notes: 'La relación descrita es una hipótesis; no se ha establecido causalidad ni se aporta conjunto de datos real.' },
    { id: 'slide-proposals', title: 'Propuestas', elements: [{ id: 'proposal', text: 'Mantener el formato y medir una nueva prueba' }, { id: 'measure', text: 'Registrar alcance y respuestas por semana' }], notes: 'Propuesta ficticia pendiente de revisión.' },
    { id: 'slide-decision', title: 'Decisión solicitada', elements: [{ id: 'decision', text: '¿Aprobamos la prueba de cuatro semanas?' }], notes: 'Solicitar aprobación de la prueba de cuatro semanas.' },
  ], comments: [], chart: {
    title: 'Tasas de campaña · muestra sintética #917', metric: 'Tasa', unit: '%',
    source: 'CSV sintético #917, fila 2; campaña de muestra; periodo abril de 2026',
    report: { impressions: 1000, clicks: 40, conversions: 4, spend: 80, revenue: 240, currency: 'EUR' },
    points: [
      { label: 'CTR (clics / impresiones)', value: 4, numerator: 40, denominator: 1000 },
      { label: 'Conversión por clic (conversiones / clics)', value: 10, numerator: 4, denominator: 40 },
    ],
  } };
}

export function editSlideText(draft: PresentationDraft, slideId: string, elementId: string, text: string): PresentationDraft {
  return { ...draft, slides: draft.slides.map(slide => slide.id !== slideId ? slide : { ...slide, elements: slide.elements.map(element => element.id === elementId ? { ...element, text } : element) }) };
}

export function reorderSlides(draft: PresentationDraft): PresentationDraft { return { ...draft, slides: [...draft.slides].reverse() }; }

export function addSlideComment(draft: PresentationDraft, slideId: string, elementId: string, note: string): PresentationDraft {
  const element = draft.slides.find(slide => slide.id === slideId)?.elements.find(item => item.id === elementId);
  if (!element || !note.trim()) return draft;
  const sequence = draft.comments.reduce((largest, comment) => {
    const match = /^comment-(\d+)$/.exec(comment.id);
    const number = match ? Number(match[1]) : 0;
    return Number.isSafeInteger(number) ? Math.max(largest, number) : largest;
  }, 0) + 1;
  return { ...draft, comments: [...draft.comments, { id: `comment-${sequence}`, slideId, elementId, quote: element.text, note: note.trim() }] };
}

export function reanchorSlideComment(draft: PresentationDraft, commentId: string, slideId: string, elementId: string): PresentationDraft {
  const element = draft.slides.find(slide => slide.id === slideId)?.elements.find(item => item.id === elementId);
  if (!element || !draft.comments.some(comment => comment.id === commentId)) return draft;
  return { ...draft, comments: draft.comments.map(comment => comment.id === commentId ? { ...comment, slideId, elementId, quote: element.text } : comment) };
}

export function removeSlideComment(draft: PresentationDraft, commentId: string): PresentationDraft {
  if (!draft.comments.some(comment => comment.id === commentId)) return draft;
  return { ...draft, comments: draft.comments.filter(comment => comment.id !== commentId) };
}

// El borrador (textos y comentarios) se guarda en el almacenamiento local de cada conversación; nunca sale de aquí sin la acción explícita.
export function presentationStorageKey(channelId: string): string { return `omabot.presentation-draft.${channelId}`; }

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isText = (value: unknown): value is string => typeof value === 'string';
const isNumber = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
// Los IDs y etiquetas son claves de los bloques {#each}: deben ser texto no vacío.
const isKey = (value: unknown): value is string => isText(value) && value.trim() !== '';
const allUnique = (values: string[]): boolean => new Set(values).size === values.length;
const isElement = (value: unknown): value is SlideElement => isObject(value) && isKey(value.id) && isText(value.text);
const isSlide = (value: unknown): value is Slide => isObject(value) && isKey(value.id) && isText(value.title) && isText(value.notes) && Array.isArray(value.elements) && value.elements.every(isElement)
  && allUnique(value.elements.map(element => element.id));
const isComment = (value: unknown): value is SlideComment => isObject(value) && isKey(value.id) && isKey(value.slideId) && isKey(value.elementId) && isText(value.quote) && isText(value.note);
const isPoint = (value: unknown): value is ChartPoint => isObject(value) && isKey(value.label) && isNumber(value.value) && isNumber(value.numerator) && isNumber(value.denominator);
const isChart = (value: unknown): value is PresentationChart => isObject(value) && isText(value.title) && isText(value.metric) && isText(value.unit) && isText(value.source)
  && isObject(value.report) && ['impressions', 'clicks', 'conversions', 'spend', 'revenue'].every(key => isNumber((value.report as Record<string, unknown>)[key])) && isText((value.report as Record<string, unknown>).currency)
  && Array.isArray(value.points) && value.points.every(isPoint) && allUnique(value.points.map(point => point.label));

// Un borrador guardado solo se acepta si su forma completa es válida y sus claves son únicas; si no, vuelve al borrador inicial.
// Los comentarios repetidos (mismo ID) se descartan y se conserva el primero.
export function restorePresentationDraft(raw: string | null): PresentationDraft {
  if (!raw) return createPresentationDraft();
  try {
    const value: unknown = JSON.parse(raw);
    if (!isObject(value) || !Array.isArray(value.slides) || !value.slides.every(isSlide) || !allUnique(value.slides.map(slide => slide.id))
      || !Array.isArray(value.comments) || !isChart(value.chart)) return createPresentationDraft();
    const seen = new Set<string>();
    const comments = value.comments.filter((comment): comment is SlideComment => {
      if (!isComment(comment) || seen.has(comment.id)) return false;
      seen.add(comment.id);
      return true;
    });
    return { slides: value.slides, comments, chart: value.chart };
  } catch {
    return createPresentationDraft();
  }
}

export function isCommentStale(draft: PresentationDraft, comment: SlideComment): boolean {
  const element = draft.slides.find(slide => slide.id === comment.slideId)?.elements.find(item => item.id === comment.elementId);
  return !element || element.text !== comment.quote;
}

export function stalePresentationComments(draft: PresentationDraft): SlideComment[] {
  return draft.comments.filter(comment => isCommentStale(draft, comment));
}

export function canSendPresentationReview(draft: PresentationDraft): boolean {
  return stalePresentationComments(draft).length === 0;
}

export function presentationReviewPayload(draft: PresentationDraft): string {
  return JSON.stringify({ type: 'presentation_review', slides: draft.slides.map(slide => ({ id: slide.id, title: slide.title, elements: slide.elements, notes: slide.notes })), comments: draft.comments.map(comment => ({ ...comment, stale: isCommentStale(draft, comment) })) }, null, 2);
}

export function createPresentationSender(send: (channelId: string, message: string, clientId: string) => Promise<unknown>, newId: () => string) {
  const ids = new Map<string, string>();
  return { async send(channelId: string, message: string) {
    if (!ids.has(message)) ids.set(message, newId());
    try { await send(channelId, message, ids.get(message)!); return { ok: true as const }; }
    catch (error) { return { ok: false as const, error: String(error) }; }
  } };
}
