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
  return { ...draft, comments: [...draft.comments, { id: `comment-${draft.comments.length + 1}`, slideId, elementId, quote: element.text, note: note.trim() }] };
}

export function isCommentStale(draft: PresentationDraft, comment: SlideComment): boolean {
  const element = draft.slides.find(slide => slide.id === comment.slideId)?.elements.find(item => item.id === comment.elementId);
  return !element || element.text !== comment.quote;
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
