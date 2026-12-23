import assert from 'node:assert/strict';
import test from 'node:test';
import { addSlideComment, createPresentationDraft, editSlideText, presentationReviewPayload, restorePresentationDraft, stalePresentationComments, type PresentationDraft, type Slide } from '../src/lib/presentation-draft.ts';
import { decideSlideChanges, readPresentationProposal, slideChanges, slideChangeState, type SlideChange } from '../src/lib/slide-proposal.ts';

const draft = createPresentationDraft();
const copy = (): Slide[] => structuredClone(draft.slides);
const all = (changes: SlideChange[]) => changes.map((change) => change.id);
const brief = (changes: SlideChange[]) => changes.map((change) => `${change.kind} ${change.slideId}`);

test('lee la presentación de un bloque json, suelta o con texto alrededor, y nada más', () => {
  const slides = copy();
  const json = JSON.stringify({ slides });
  for (const text of [json, `Aquí va:\n\`\`\`json\n${json}\n\`\`\`\nListo.`, `Aquí va: ${json} Listo.`]) assert.equal(readPresentationProposal(text)?.length, 5);
  assert.deepEqual(slideChanges(draft.slides, readPresentationProposal(presentationReviewPayload(draft))!).changes, [], 'lo enviado, de vuelta, no cambia nada');
  for (const text of ['Hecho.', '{"slides":[]}', '{"slides":[{"title":"sin id"}]}', '{"slides":[{"id":"a"},{"id":"a"}]}', '{"slides":[{"id":"a","elements":[{"id":"x"}]}]}', '{roto']) assert.equal(readPresentationProposal(text), null, text);
});

test('cada cambio, en su sitio; aceptarlos todos, en cualquier orden, da la presentación del bot', () => {
  const next = copy();
  next[0].title = 'Objetivo del trimestre';
  next[1].elements[0].text = 'CTR: 4,2 %';
  next[1].elements.push({ id: 'cost', text: 'Coste por clic: 2 EUR' }, { id: 'extra', text: 'Dos por conversión' });
  next[2].elements.shift();
  next[3].notes = 'Notas nuevas';
  next.splice(4, 1, { id: 'plan', title: 'Plan', elements: [{ id: 'one', text: 'Semana 1' }], notes: '' }, { id: 'cierre', title: 'Cierre', elements: [], notes: '' });
  const { changes, reordered } = slideChanges(draft.slides, next);
  assert.equal(reordered, false);
  assert.deepEqual(brief(changes), ['text slide-intro', 'text slide-results', 'add-point slide-results', 'add-point slide-results', 'drop-point slide-explanation', 'text slide-proposals',
    'add-slide plan', 'add-slide cierre', 'drop-slide slide-decision']);
  assert.deepEqual(decideSlideChanges(draft, changes, all(changes), true).draft.slides, next);
  for (const order of [all(changes), all(changes).reverse()]) {
    let [step, left] = [draft, changes];
    for (const id of order) ({ draft: step, changes: left } = decideSlideChanges(step, left, [id], true));
    assert.deepEqual(step.slides, next);
  }
  assert.equal(decideSlideChanges(draft, changes, all(changes), false).draft, draft);
});

test('un texto, un punto o una diapositiva que cambió después es un conflicto y no se pisa', () => {
  const next = copy();
  next[0].title = 'Del bot';
  next[1].elements.shift();
  next[2].elements[0].text = 'Del bot';
  next.pop();
  const { changes } = slideChanges(draft.slides, next);
  let mine: PresentationDraft = editSlideText(draft, 'slide-results', 'reach', 'Mío');
  mine = editSlideText(mine, 'slide-decision', 'decision', 'Mío');
  mine = { ...mine, slides: mine.slides.map((slide) => (slide.id === 'slide-intro' ? { ...slide, title: 'Mío' } : slide)) };
  assert.deepEqual(changes.map((change) => slideChangeState(change, mine.slides)), ['conflict', 'conflict', 'open', 'conflict']);
  const after = decideSlideChanges(mine, changes, all(changes), true);
  assert.deepEqual([after.draft.slides[0].title, after.draft.slides[1].elements[0].text, after.draft.slides[2].elements[0].text, after.draft.slides[4].elements[0].text], ['Mío', 'Mío', 'Del bot', 'Mío']);
  assert.deepEqual(after.changes.map((change) => change.status), ['pending', 'pending', 'accepted', 'pending']);
  const gone = { ...draft, slides: draft.slides.slice(1) };
  assert.equal(slideChangeState(changes[0], gone.slides), 'conflict', 'su diapositiva ya no está');
});

test('otro orden se avisa y no se aplica; un comentario sobre un texto cambiado queda por resolver', () => {
  const next = copy().reverse();
  assert.deepEqual(slideChanges(draft.slides, next), { changes: [], reordered: true });
  const commented = addSlideComment(draft, 'slide-results', 'reach', 'Mirar');
  const edited = copy();
  edited[1].elements[0].text = 'Otro';
  const { changes } = slideChanges(draft.slides, edited);
  assert.equal(stalePresentationComments(decideSlideChanges(commented, changes, all(changes), true).draft).length, 1);
});

test('un borrador guardado por la versión de main se abre igual y conserva su forma al aceptar', () => {
  const saved = JSON.stringify(addSlideComment(createPresentationDraft(), 'slide-intro', 'title', 'Mirar'));
  const opened = restorePresentationDraft(saved);
  assert.equal(JSON.stringify(opened), saved);
  const next = copy();
  next[1].title = 'Otro';
  const { changes } = slideChanges(opened.slides, next);
  const after = decideSlideChanges(opened, changes, all(changes), true).draft;
  assert.deepEqual(Object.keys(after), Object.keys(JSON.parse(saved)));
  assert.equal(JSON.stringify(restorePresentationDraft(JSON.stringify(after))), JSON.stringify(after));
});
