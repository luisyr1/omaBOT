// Diapositivas aprobadas (#925): lo aprobado no cambia ni se pierde, pase lo que pase con el borrador.
import assert from 'node:assert/strict';
import test from 'node:test';
import { draftKeeper, forgetUnsaved, unsavedText } from '../src/lib/draft-keeper.ts';
import { draftStorage } from '../src/lib/draft-storage.ts';
import { createPresentationDraft, editSlideText, isPresentationDraft, presentationReviewPayload, reorderSlides, restorePresentationDraft, type PresentationDraft, type Slide } from '../src/lib/presentation-draft.ts';
import { DECK_LOOK, serializePptx } from '../src/lib/presentation-pptx.ts';
import { approvalOf, approvalState, approvalStorage, approvedChanges, approvedDeck, approveSlide, backToApproved, goneApprovals, lookChanged, openPresentation, withdrawApproval } from '../src/lib/slide-approval.ts';
import { decideSlideChanges, slideChanges, type SlideChange } from '../src/lib/slide-proposal.ts';

const KEY = 'omabot.presentation-draft.c';
const COPY = `${KEY}:aprobadas`;
/** Almacenamiento con un tope de caracteres; cuenta lo que escribe. */
function limited(quota = Infinity) {
  const data = new Map<string, string>();
  const used = () => [...data].reduce((sum, [key, value]) => sum + key.length + value.length, 0);
  return {
    data, used, writes: 0, quota,
    get length() { return data.size; },
    key: (at: number) => [...data.keys()][at] ?? null,
    getItem: (key: string) => data.get(key) ?? null,
    removeItem(key: string) { if (data.delete(key)) this.writes += 1; },
    setItem(key: string, value: string) {
      if (used() - (data.has(key) ? key.length + data.get(key)!.length : 0) + key.length + value.length > this.quota) throw new DOMException('lleno', 'QuotaExceededError');
      data.set(key, value);
      this.writes += 1;
    },
  };
}
type Store = ReturnType<typeof limited>;
/** Un editor sobre ese almacenamiento, con la versión de ahora o con la de main (que no sabe de aprobaciones). */
function editor(store: Store, old = false) {
  let draft: PresentationDraft;
  const open = (raw: string | null) => {
    if (!old) return openPresentation(() => store, raw, KEY);
    const { slides, comments, chart } = restorePresentationDraft(raw);
    return { slides, comments, chart };
  };
  const keeper = draftKeeper<PresentationDraft>({
    getStorage: old ? () => store : approvalStorage(() => store, KEY), shape: { valid: isPresentationDraft },
    get: () => draft, set: (next) => { draft = next; }, show() {}, open, parse: (raw) => (raw ? open(raw) : null),
  });
  draft = keeper.load(KEY);
  keeper.begin();
  return { keeper, get draft() { return draft; }, set(next: PresentationDraft) { draft = next; keeper.persist(); } };
}
const retitle = (draft: PresentationDraft, id: string, title: string) => ({ ...draft, slides: draft.slides.map((slide) => (slide.id === id ? { ...slide, title } : slide)) });
const without = (draft: PresentationDraft, id: string) => ({ ...draft, slides: draft.slides.filter((slide) => slide.id !== id) });
const approveAll = (draft: PresentationDraft) => draft.slides.reduce((next, slide) => approveSlide(next, slide.id), draft);

test('aprobar fija texto, datos y notas; un cambio posterior no toca lo aprobado y se puede volver', () => {
  const start = approveSlide(createPresentationDraft(), 'slide-results');
  const kept = structuredClone(approvalOf(start, 'slide-results')!);
  assert.equal(approvalState(start, 'slide-results'), 'approved');
  assert.equal(approvalState(start, 'slide-intro'), 'none');
  let next = editSlideText(start, 'slide-results', 'reach', 'CTR: 9 %');
  next = { ...next, chart: { ...next.chart, points: [{ ...next.chart.points[0], value: 9 }, next.chart.points[1]] } };
  assert.equal(approvalState(next, 'slide-results'), 'changed');
  assert.deepEqual(approvedChanges(next, 'slide-results').map(({ field, elementId }) => [field, elementId]), [['element', 'reach'], ['chart', undefined]]);
  assert.deepEqual(approvalOf(next, 'slide-results'), kept);
  const back = backToApproved(next, 'slide-results');
  assert.deepEqual([back.slides, back.chart], [start.slides, start.chart]);
  assert.equal(approvalState(approveSlide(next, 'slide-results'), 'slide-results'), 'approved', 'o se aprueba la nueva');
  assert.equal(approvalState(editSlideText(next, 'slide-results', 'reach', 'x'), 'slide-results'), 'changed');
  assert.equal('approved' in withdrawApproval(start, 'slide-results'), false, 'sin aprobaciones, el borrador tiene la forma de siempre');
});

test('la aprobación va con su diapositiva: reordenar, copiar, añadir y quitar', () => {
  const start = approveSlide(createPresentationDraft(), 'slide-intro');
  const turned = reorderSlides(start);
  assert.deepEqual(turned.slides.map((slide) => approvalState(turned, slide.id)), ['none', 'none', 'none', 'none', 'approved']);
  const copied = { ...start, slides: [{ ...start.slides[0], id: 'copia' }, ...start.slides] };
  assert.deepEqual([approvalState(copied, 'copia'), approvalState(copied, 'slide-intro')], ['none', 'approved'], 'una copia igual no nace aprobada');
  const all = approveAll(createPresentationDraft());
  const less = without(all, 'slide-explanation');
  assert.deepEqual(goneApprovals(less).map((item) => item.slide.id), ['slide-explanation']);
  assert.deepEqual(backToApproved(less, 'slide-explanation').slides, all.slides, 'recuperada, vuelve a su sitio');
  // Otra con el mismo identificador es un cambio de la aprobada, no una aprobada.
  const reused: Slide = { id: 'slide-explanation', title: 'Otra', elements: [], notes: '' };
  assert.equal(approvalState({ ...less, slides: [...less.slides, reused] }, 'slide-explanation'), 'changed');
});

test('exportar lo aprobado usa solo lo aprobado y se niega si falta alguna o hay una quitada', () => {
  const none = approvedDeck(createPresentationDraft());
  assert.ok(!none.ok && none.missing.length === 5);
  const all = approveAll(createPresentationDraft());
  const one = approvedDeck(withdrawApproval(all, 'slide-proposals'));
  assert.deepEqual(!one.ok && one.missing.map((slide) => slide.title), ['Propuestas']);
  const gone = approvedDeck(without(all, 'slide-proposals'));
  assert.deepEqual(!gone.ok && [gone.missing.length, gone.gone.map((slide) => slide.title)], [0, ['Propuestas']]);
  assert.equal(approvedDeck(withdrawApproval(without(all, 'slide-proposals'), 'slide-proposals')).ok, true);
  assert.equal(approvedDeck({ ...createPresentationDraft(), slides: [] }).ok, false);

  let edited = reorderSlides(retitle(all, 'slide-results', 'SIN APROBAR'));
  edited = { ...edited, chart: { ...edited.chart, title: 'GRÁFICO SIN APROBAR' } };
  const deck = approvedDeck(edited);
  assert.ok(deck.ok);
  assert.deepEqual(deck.older.map((slide) => slide.id), ['slide-results']);
  assert.deepEqual(deck.draft.slides, [...all.slides].reverse());
  const text = (draft: PresentationDraft) => new TextDecoder().decode(serializePptx(draft));
  assert.doesNotMatch(text(deck.draft), /SIN APROBAR/);
  assert.equal(text(deck.draft), text(reorderSlides(all)), 'el mismo archivo que saldría con el constructor de siempre');
  assert.match(text(edited), /GRÁFICO SIN APROBAR/, 'el borrador completo sale tal como está');
});

test('otro diseño avisa pero no quita la aprobación', () => {
  const start = approveSlide(createPresentationDraft(), 'slide-intro');
  assert.equal(start.approved![0].look, DECK_LOOK);
  assert.equal(lookChanged(start.approved![0]), false);
  const older = { ...start, approved: [{ ...start.approved![0], look: 'anterior' }] };
  assert.equal(lookChanged(older.approved[0]), true);
  assert.equal(approvalState(older, 'slide-intro'), 'approved');
});

test('un borrador de main se abre intacto, y una aprobación estropeada no arrastra al resto', () => {
  const store = limited();
  const main = JSON.stringify({ ...retitle(createPresentationDraft(), 'slide-intro', 'De main'), saved: 3 });
  store.data.set(KEY, main);
  const view = editor(store);
  assert.equal(view.draft.slides[0].title, 'De main');
  assert.equal('approved' in view.draft, false);
  view.keeper.persist();
  assert.equal(store.data.get(KEY), main, 'abrirlo no lo reescribe');
  const good = approveSlide(createPresentationDraft(), 'slide-intro');
  const raw = JSON.stringify({ ...good, approved: [null, { slide: { id: 'x' } }, good.approved![0], { ...good.approved![0], look: 'repetida' }] });
  assert.deepEqual(restorePresentationDraft(raw), good);
});

test('la versión anterior abre y guarda el borrador nuevo, y lo aprobado sigue ahí al volver', () => {
  const store = limited();
  const now = editor(store);
  now.set(approveSlide(approveSlide(now.draft, 'slide-intro'), 'slide-results'));
  const approved = structuredClone(now.draft.approved);
  const before = editor(store, true);
  assert.deepEqual(before.draft.slides, now.draft.slides);
  before.set(reorderSlides(retitle(before.draft, 'slide-intro', 'Con la anterior')));
  assert.equal(JSON.parse(store.data.get(KEY)!).approved, undefined);
  const again = editor(store);
  assert.deepEqual(again.draft.approved, approved);
  assert.equal(again.draft.slides[4].title, 'Con la anterior');
  assert.equal(approvalState(again.draft, 'slide-intro'), 'changed');
  // Lo que se retira no vuelve.
  again.set(withdrawApproval(withdrawApproval(again.draft, 'slide-intro'), 'slide-results'));
  assert.equal(store.data.has(COPY), false);
  editor(store, true).set(createPresentationDraft());
  assert.equal(editor(store).draft.approved, undefined);
});

test('sin sitio, la copia de lo aprobado cede el suyo al borrador, y nunca si es lo único que queda', () => {
  const store = limited();
  const view = editor(store);
  view.set(approveSlide(view.draft, 'slide-intro'));
  assert.ok(store.data.has(COPY));
  store.quota = store.used() + 50;
  view.set(retitle(view.draft, 'slide-results', 'x'.repeat(200)));
  assert.equal(view.keeper.view().state, 'saved');
  assert.equal(store.data.has(COPY), false);
  assert.equal(editor(store).draft.approved?.length, 1);

  const full = limited();
  const mine = editor(full);
  mine.set(approveSlide(mine.draft, 'slide-intro'));
  editor(full, true).set(retitle(createPresentationDraft(), 'slide-intro', 'Con la anterior'));
  const copy = full.data.get(COPY);
  full.quota = full.used();
  const late = editor(full);
  late.set(retitle(late.draft, 'slide-results', 'y'.repeat(5000)));
  assert.equal(late.keeper.view().state, 'failed', 'se dice');
  assert.equal(full.data.get(COPY), copy, 'lo único guardado de lo aprobado no se toca');
  const { writes } = full;
  for (let i = 0; i < 5; i += 1) late.keeper.refresh(true);
  assert.equal(full.writes, writes, 'reintentar no escribe: dos ventanas no se avisan sin parar');
});

test('una aprobación retirada no vuelve de la copia si el cambio se quedó sin guardar', () => {
  const store = limited();
  const first = editor(store);
  first.set(approveSlide(first.draft, 'slide-intro'));
  // La versión anterior guarda sin lo aprobado: solo queda en la copia.
  editor(store, true).set(retitle(createPresentationDraft(), 'slide-intro', 'Con la anterior'));
  const view = editor(store);
  assert.equal(approvalState(view.draft, 'slide-intro'), 'changed');
  store.quota = store.used();
  view.set(withdrawApproval(retitle(view.draft, 'slide-results', 'y'.repeat(5000)), 'slide-intro'));
  assert.equal(view.keeper.view().state, 'failed');
  view.keeper.release();
  assert.ok(store.data.has(COPY), 'la copia atrasada sigue ahí');
  const again = editor(store);
  assert.equal(approvalState(again.draft, 'slide-intro'), 'none');
  store.quota = Infinity;
  again.keeper.persist();
  assert.equal(store.data.has(COPY), false);
  assert.equal(approvalState(editor(store).draft, 'slide-intro'), 'none');
});

test('lo aprobado que no se pudo guardar también se puede copiar, y el bot sabe qué está aprobado', () => {
  let draft = retitle(approveSlide(createPresentationDraft(), 'slide-intro'), 'slide-intro', 'Nuevo');
  const keeper = draftKeeper<PresentationDraft>({ getStorage: () => undefined, shape: {}, get: () => draft, set() {}, show() {}, open: () => draft, parse: () => null });
  keeper.load(KEY); keeper.begin();
  draft = { ...draft };
  keeper.release();
  assert.match(unsavedText(KEY), /^Nuevo\n[\s\S]*Versión aprobada:\nObjetivo\n/);
  forgetUnsaved(KEY);
  const told = (source: PresentationDraft) => JSON.parse(presentationReviewPayload(source)).approved_slides;
  assert.deepEqual(told(approveSlide(draft, 'slide-results')), ['slide-results'], 'solo las que siguen como se aprobaron');
  assert.equal(told(draft), undefined);
  assert.equal('approved_slides' in JSON.parse(presentationReviewPayload(createPresentationDraft())), false);
});

/** Azar con semilla: si falla, el mensaje dice cuál. */
function random(seed: number) {
  let state = seed;
  return (below: number) => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) % below;
  };
}

test('al azar: ninguna secuencia pierde ni cambia lo aprobado', () => {
  for (let seed = 1; seed <= 400; seed += 1) {
    const pick = random(seed);
    const store = limited();
    let view = editor(store);
    /** Lo que la persona ha aprobado, llevado aparte. */
    const truth = new Map<string, { slide: Slide; chart?: unknown }>();
    let changes: SlideChange[] = [];
    let undo: { before: PresentationDraft; after: PresentationDraft; changes: SlideChange[]; truth: [string, { slide: Slide; chart?: unknown }][] } | null = null;
    let fresh = 0;
    const log: string[] = [];
    for (let step = 0; step < 40; step += 1) {
      const { draft } = view;
      const slide = draft.slides[pick(draft.slides.length || 1)];
      const known = [...truth.keys()];
      const op = ['edit', 'edit', 'chart', 'reorder', 'propose', 'propose', 'decide', 'decide', 'decide', 'all', 'undo', 'undo', 'reopen', 'older', 'approve', 'approve', 'approve', 'withdraw', 'back', 'export'][pick(20)];
      log.push(`${op} ${slide?.id}`);
      const before = [...truth];
      const commit = (next: PresentationDraft, now = changes) => { if (next !== draft || now !== changes) { undo = { before: draft, after: next, changes, truth: before }; changes = now; view.set(next); } };
      if (op === 'edit' && slide) view.set(pick(2) ? retitle(draft, slide.id, `T${step}`) : slide.elements.length ? editSlideText(draft, slide.id, slide.elements[pick(slide.elements.length)].id, `E${step}`) : draft);
      else if (op === 'chart') view.set({ ...draft, chart: { ...draft.chart, points: draft.chart.points.map((point) => ({ ...point, value: pick(50) })) } });
      else if (op === 'reorder') view.set(reorderSlides(draft));
      else if (op === 'propose') {
        const slides = structuredClone(draft.slides).filter(() => pick(6) > 0);
        for (const item of slides) {
          if (!pick(3)) item.title = `B${step}`;
          if (!pick(3)) item.notes = `N${step}`;
          if (!pick(4)) item.elements.push({ id: `p${fresh++}`, text: 'Punto' });
          if (!pick(5)) item.elements.shift();
        }
        const used = known[pick(known.length || 1)];
        if (!pick(2)) slides.splice(pick(slides.length + 1), 0, { id: `n${fresh++}`, title: 'Nueva', elements: [], notes: '' });
        // A veces el bot reutiliza el identificador de una aprobada que se quitó.
        if (used && !slides.some((item) => item.id === used)) slides.push({ id: used, title: 'Impostora', elements: [], notes: '' });
        if (slides.length) ({ changes } = slideChanges(draft.slides, slides));
      } else if (op === 'decide' && changes.length) {
        const result = decideSlideChanges(draft, changes, [changes[pick(changes.length)].id], pick(4) > 0);
        commit(result.draft, result.changes);
      } else if (op === 'all') {
        const result = decideSlideChanges(draft, changes, changes.map((change) => change.id), true);
        commit(result.draft, result.changes);
      } else if (op === 'undo' && undo && undo.after === draft) {
        const last: NonNullable<typeof undo> = undo;
        truth.clear();
        for (const [id, item] of last.truth) truth.set(id, item);
        ({ changes } = last);
        undo = null;
        view.set(last.before);
      } else if (op === 'reopen') { view.keeper.leave('close'); view = editor(store); changes = []; undo = null; }
      else if (op === 'older') {
        const older = editor(store, true);
        if (older.draft.slides.length) older.set(retitle(older.draft, older.draft.slides[0].id, `V${step}`));
        view = editor(store); changes = []; undo = null;
      } else if (op === 'approve' && slide) {
        truth.set(slide.id, structuredClone({ slide, ...(slide.id === 'slide-results' ? { chart: draft.chart } : {}) }));
        commit(approveSlide(draft, slide.id));
      } else if (op === 'withdraw' && known.length) {
        const id = known[pick(known.length)];
        truth.delete(id);
        commit(withdrawApproval(draft, id));
      } else if (op === 'back' && known.length) {
        const id = known[pick(known.length)];
        commit(backToApproved(draft, id));
        assert.equal(approvalState(view.draft, id), 'approved', `semilla ${seed}: ${log.join(', ')}`);
      }
      const where = `semilla ${seed}, paso ${step}: ${log.join(', ')}`;
      const held = (source: PresentationDraft) => new Map((source.approved ?? []).map(({ slide: approved, chart }) => [approved.id, chart ? { slide: approved, chart } : { slide: approved }]));
      assert.deepEqual(held(view.draft), truth, where);
      assert.deepEqual(held(openPresentation(() => store, store.getItem(KEY), KEY)), truth, `guardado; ${where}`);
      for (const item of view.draft.slides) {
        const was = truth.get(item.id);
        const same = was && JSON.stringify(was.slide) === JSON.stringify(item) && (!was.chart || JSON.stringify(was.chart) === JSON.stringify(view.draft.chart));
        assert.equal(approvalState(view.draft, item.id), !was ? 'none' : same ? 'approved' : 'changed', where);
      }
      const deck = approvedDeck(view.draft);
      if (deck.ok) assert.deepEqual(deck.draft.slides, view.draft.slides.map((item) => truth.get(item.id)!.slide), where);
      else assert.ok(!view.draft.slides.length || view.draft.slides.some((item) => !truth.has(item.id)) || [...truth.keys()].some((id) => !view.draft.slides.some((item) => item.id === id)), where);
    }
  }
});
