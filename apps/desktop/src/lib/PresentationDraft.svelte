<script lang="ts">
  import { api } from './api';
  import { newClientId } from './chat';
  import { tick, untrack } from 'svelte';
  import { addSlideComment, canSendPresentationReview, createPresentationDraft, createPresentationSender, editSlideText, isCommentStale, isPresentationDraft, isSlideList, presentationReviewPayload, presentationStorageKey, reorderSlides, removeSlideComment, reanchorSlideComment, stalePresentationComments, type PresentationDraft } from './presentation-draft';
  import { serializePptx } from './presentation-pptx';
  import { decisionGuard } from './decision-guard';
  import { expectedReplies, replyForReview } from './document-draft';
  import { sentReview } from './sent-review';
  import { plainNotes } from './proposal-notes';
  import { currentSlideText, decideSlideChanges, readPresentationProposal, slideChanges, slideChangeState, type SlideChange } from './slide-proposal';
  import { approvalOf, approvalState, approvalStorage, approvedChanges, approvedDeck, approveSlide, backToApproved, goneApprovals, lookChanged, openPresentation, withdrawApproval, type ApprovedChange } from './slide-approval';
  import ApprovalSummary from './ApprovalSummary.svelte';
  import SlideApproval from './SlideApproval.svelte';
  import ChangeBox from './ChangeBox.svelte';
  import ProposalBar from './ProposalBar.svelte';
  import SeenText from './SeenText.svelte';
  import WordDiff from './WordDiff.svelte';
  import { flipList, settle } from './work-motion';
  import './work-views.css';
  import { draftKeeper } from './draft-keeper';
  import DraftNotices from './DraftNotices.svelte';
  let { channelId, onclose }: { channelId: string; onclose: () => void } = $props();
  // El borrador y sus comentarios se guardan en el almacenamiento local de esta conversación.
  const storageKey = presentationStorageKey(untrack(() => channelId));
  const opened = (raw: string | null, key: string) => openPresentation(() => globalThis.localStorage, raw, key);
  const keeper = draftKeeper<PresentationDraft>({
    getStorage: approvalStorage(() => globalThis.localStorage, storageKey), shape: { valid: isPresentationDraft },
    get: () => draft, set: (next) => (draft = next), show: (next) => (view = next),
    open: opened, parse: (raw) => (raw ? opened(raw, storageKey) : null),
  });
  let draft: PresentationDraft = $state.raw(keeper.load(storageKey));
  let view = $state(keeper.view());
  untrack(() => keeper.begin());
  $effect(() => {
    void draft;
    untrack(() => keeper.persist());
  });
  $effect(() => keeper.listen());
  let selected = $state('title');
  let note = $state('');
  let status = $state('');
  let sentMessage = $state('');
  let sending = $state(false);
  let payload = $derived(presentationReviewPayload(draft));
  let staleComments = $derived(stalePresentationComments(draft));
  let reanchorTargets = $state<Record<string, string>>({});
  const commentInputs: Record<string, HTMLInputElement | undefined> = {};
  let root: HTMLElement | undefined = $state();
  let sendButton: HTMLButtonElement | undefined = $state();
  let statusMessage: HTMLParagraphElement | undefined = $state();
  async function focusAfterRender(target: () => HTMLElement | undefined) {
    await tick();
    target()?.focus();
  }
  function nextResolutionStep() {
    const stale = root?.querySelector<HTMLElement>('.stale-resolution select');
    // Un botón desactivado no admite el foco: entonces va al mensaje de estado.
    return stale ?? (sendButton?.disabled ? statusMessage : sendButton);
  }
  /** Elemento que se está editando: se señala en la diapositiva. */
  let editing = $state('');
  const ELEMENT_NAME: Record<string, string> = {
    title: 'Texto principal', subtitle: 'Subtítulo', reach: 'Alcance', response: 'Respuesta', finding: 'Hallazgo',
    caveat: 'Matiz', proposal: 'Propuesta', measure: 'Medida', decision: 'Decisión',
  };
  const elementName = (id: string) => ELEMENT_NAME[id] ?? id;
  /** El elemento elegido, si es de esta diapositiva; si no, el primero de ella. */
  const target = (slide: PresentationDraft['slides'][number]) => slide.elements.some((element) => element.id === selected) ? selected : slide.elements[0]?.id ?? '';
  const quoted = (slideId: string, elementId: string) => draft.comments.some((item) => item.slideId === slideId && item.elementId === elementId && !isCommentStale(draft, item));
  const sender = createPresentationSender((channel, message, clientId) => api.sendMessage(channel, message, [], 'queue', { clientId }), () => newClientId());
  async function comment(slideId: string) { const slide = draft.slides.find((item) => item.id === slideId); if (!slide) return; const next = addSlideComment(draft, slideId, target(slide), note); if (next !== draft) { draft = next; note = ''; status = 'Comentario guardado en el borrador local.'; await focusAfterRender(() => commentInputs[slideId]); } }
  async function reanchor(commentId: string) {
    const anchor = reanchorTargets[commentId];
    const separator = anchor?.indexOf(':') ?? -1;
    if (separator < 1) return;
    const next = reanchorSlideComment(draft, commentId, anchor.slice(0, separator), anchor.slice(separator + 1));
    if (next !== draft) { draft = next; reanchorTargets = { ...reanchorTargets, [commentId]: '' }; status = 'Comentario re-anclado al texto vigente.'; await focusAfterRender(nextResolutionStep); }
  }
  async function removeComment(commentId: string, slideId?: string) {
    draft = removeSlideComment(draft, commentId);
    status = 'Comentario eliminado del borrador local.';
    await focusAfterRender(() => (slideId ? commentInputs[slideId] : undefined) ?? nextResolutionStep());
  }
  async function send() {
    if (!canSendPresentationReview(draft)) { status = 'Hay comentarios con referencias obsoletas. Corrige o elimina esos comentarios antes de enviar.'; return; }
    sending = true; const message = payload; const { slides } = draft; const result = await sender.send(channelId, message); sending = false;
    status = result.ok ? 'Revisión enviada al chat elegido.' : `No se pudo enviar; el borrador sigue aquí. ${result.error}`;
    if (result.ok) {
      sentMessage = message;
      replyIds = expectedReplies(result.accepted as Parameters<typeof expectedReplies>[0]);
      pasted = '';
      sentDeck.remember(slides, replyIds);
      if (!pending.length) clearProposal();
    }
    await focusAfterRender(() => statusMessage);
  }

  // Propuesta del bot: cada cambio se ve sobre su diapositiva y se decide ahí. Vive mientras el borrador está abierto.
  let changes = $state.raw<SlideChange[]>([]);
  /** Cada propuesta cargada es otra: sus cambios vuelven a numerarse desde 1. */
  let batch = $state(0);
  /** Las diapositivas que se enviaron: es lo que leyó el bot, y contra ellas se compara lo que devuelve. Sobreviven a cerrar. */
  const sentDeck = sentReview<PresentationDraft['slides']>(() => globalThis.localStorage, isSlideList);
  let replyIds = $state.raw<string[]>(sentDeck.open(storageKey));
  /** ¿Se sabe qué leyó el bot? Si no, no se aceptan todos de golpe. */
  let sure = $state(true);
  let current = $state<number | undefined>();
  let message = $state('');
  let warning = $state('');
  let proposalNotice = $state('');
  let pasted = $state('');
  let fetching = $state(false);
  /** Aquí no hay historial: la última decisión se puede deshacer mientras no se toque nada más. */
  let last = $state.raw<{ before: PresentationDraft; after: PresentationDraft; changes: SlideChange[]; current?: number; /** Se decidió sobre lo aprobado de esta diapositiva, no sobre la propuesta. */ approval?: string } | null>(null);
  const pending = $derived(changes.filter((change) => slideChangeState(change, draft.slides) !== 'done'));
  const clashing = (change: SlideChange) => slideChangeState(change, draft.slides) === 'conflict';
  const barItems = $derived(pending.map((change) => ({ id: change.id, name: changeName(change), conflict: clashing(change), approved: approvalOf(draft, change.slideId) ? approvedName(change.slideId) : undefined })));
  const clashes = $derived(barItems.filter((item) => item.conflict).length);
  const warnings = $derived([warning, clashes && (clashes === 1 ? 'Un cambio choca con algo que has tocado tú después de pedirlo: ese no se aplica.' : `${clashes} cambios chocan con algo que has tocado tú después de pedirlos: esos no se aplican.`)].filter(Boolean).join(' '));

  type Slide = PresentationDraft['slides'][number];
  /** Las diapositivas de ahora, con las que propone el bot en el sitio donde irían. */
  const deck = $derived.by(() => {
    const found: { slide: Slide; index: number; fresh?: SlideChange & { kind: 'add-slide' } }[] = [];
    const news = (after: string | null) => {
      for (const change of pending) {
        if (change.kind !== 'add-slide' || clashing(change)) continue;
        const anchor = change.after !== null && draft.slides.some((slide) => slide.id === change.after) ? change.after : null;
        if (anchor === after) found.push({ slide: change.slide, index: -1, fresh: change });
      }
    };
    news(null);
    draft.slides.forEach((slide, index) => { found.push({ slide, index }); news(slide.id); });
    return found;
  });
  // Al reordenar, cada diapositiva viaja a su sitio nuevo.
  const flip = flipList(() => root, { item: 'article', key: (el) => el.dataset.slide });
  const order = $derived(deck.map(({ slide }) => slide.id).join());
  $effect.pre(() => { void order; untrack(flip.before); });
  $effect(() => { void order; untrack(flip.after); });
  /** Dónde se enseña cada cambio dentro de su diapositiva. */
  const spots = $derived.by(() => {
    const found = new Map<string, SlideChange[]>();
    for (const change of pending) {
      const slide = draft.slides.find((item) => item.id === change.slideId);
      if (change.kind === 'add-slide' && !clashing(change)) continue;
      const has = (id: string | null | undefined) => slide?.elements.some((element) => element.id === id);
      const spot = !slide ? 'lost' : change.kind === 'text' && change.field !== 'element' ? change.field
        : change.kind === 'add-point' && !has(change.elementId) ? (change.after === null ? 'first' : has(change.after) ? `after ${change.after}` : 'rest')
          : 'elementId' in change && has(change.elementId) ? `at ${change.elementId}` : 'rest';
      const key = slide ? `${slide.id} ${spot}` : 'lost';
      found.set(key, [...found.get(key) ?? [], change]);
    }
    return found;
  });
  const at = (slide: Slide, spot: string) => spots.get(`${slide.id} ${spot}`) ?? [];
  const waiting = (slideId: string) => pending.filter((change) => change.slideId === slideId).length;
  const position = (id: number) => `${pending.findIndex((change) => change.id === id) + 1} de ${pending.length}`;
  const struck = (slide: Slide, spot: string) => at(slide, spot).find((change) => !clashing(change));

  function changeName(change: SlideChange): string {
    const index = draft.slides.findIndex((slide) => slide.id === change.slideId);
    const where = index < 0 ? 'Diapositiva que ya no está' : `Diapositiva ${index + 1}`;
    if (change.kind === 'add-slide') return clashing(change) ? `${where}, nueva para el bot` : 'Diapositiva nueva';
    if (change.kind === 'drop-slide') return `${where} entera`;
    if (change.kind === 'add-point') return `${where}, punto nuevo`;
    if (change.kind === 'drop-point') return `${where}, punto que se quita`;
    return `${where}, ${change.field === 'title' ? 'título' : change.field === 'notes' ? 'notas' : elementName(change.elementId!).toLowerCase()}`;
  }
  const slideText = (slide: Slide) => [slide.title, ...slide.elements.map((element) => element.text), slide.notes && `Notas: ${slide.notes}`].filter(Boolean).join('\n');
  const byId = $derived(new Map(changes.map((change) => [change.id, change])));
  function detail(id: number) {
    const change = byId.get(id)!;
    if (change.kind === 'text') return { before: change.before, after: change.after, notes: plainNotes(change.before, change.after) };
    const text = 'slide' in change ? slideText(change.slide) : change.text;
    return change.kind === 'drop-point' || change.kind === 'drop-slide' ? { before: text, after: '', gone: true, notes: [] } : { before: '', after: text, notes: plainNotes('', text) };
  }

  // Lo aprobado (#925). Vive dentro del borrador y va por el identificador de cada diapositiva.
  /** Lo último que se ha dicho sobre lo aprobado; deja de valer en cuanto cambia el borrador. */
  let said = $state.raw<{ draft: PresentationDraft; text: string } | null>(null);
  let refused = $state(false);
  const title = (id: string) => (draft.slides.find((slide) => slide.id === id) ?? approvalOf(draft, id)?.slide)?.title || 'sin título';
  const place = (id: string) => draft.slides.findIndex((slide) => slide.id === id) + 1;
  function approvedName(id: string) { return place(id) ? `${place(id)}, «${title(id)}»` : `«${title(id)}»`; }
  const slideName = (id: string) => (place(id) ? `diapositiva ${place(id)}: ${title(id)}` : `diapositiva ${title(id)}`);
  const summary = $derived(draft.slides.map((slide, index) => ({ id: slide.id, name: `${index + 1}. ${slide.title || 'Sin título'}`, state: approvalState(draft, slide.id) })));
  const gone = $derived(goneApprovals(draft).map(({ slide }) => ({ id: slide.id, title: slide.title, text: slideText(slide) })));
  const undoable = $derived(last && draft === last.after ? last : null);
  $effect(() => { if (refused && approvedDeck(draft).ok) refused = false; });
  const APPROVAL_WORD = { none: 'Sin aprobar', approved: 'Aprobada', changed: 'Cambió', gone: '' };
  const APPROVAL_TOLD = { none: 'Sin aprobar', approved: 'Aprobada', changed: 'Cambió después de aprobarla', gone: '' };
  const changedField = (change: ApprovedChange) => ({ title: 'Título', notes: 'Notas', chart: 'Datos del gráfico', order: 'Puntos', element: elementName(change.elementId ?? '') })[change.field];
  /** Lo que hay que saber antes de aceptar un cambio del bot en una diapositiva con versión aprobada. */
  const approvedNote = (change: SlideChange) => !approvalOf(draft, change.slideId) ? []
    : [approvalState(draft, change.slideId) === 'approved' ? 'Cambia una diapositiva aprobada. Lo aprobado se conserva aparte.' : 'Esta diapositiva tiene una versión aprobada, que se conserva aparte.'];
  async function decideApproval(id: string, next: PresentationDraft, text: string) {
    if (next === draft) return;
    const before = draft;
    draft = next;
    last = { before, after: next, changes, current, approval: id };
    message = '';
    said = { draft: next, text };
    decisionGuard.replaced();
    await focusApproval(id);
    settle(root?.querySelector(`article [data-approval="${CSS.escape(id)}"]`));
  }
  /** Al bloque, no a su botón: el que se ha pulsado ya no está o ahora hace otra cosa. */
  async function focusApproval(id: string) {
    await tick();
    const box = root?.querySelector<HTMLElement>(`[data-approval="${CSS.escape(id)}"]`);
    for (const animation of box?.closest('article')?.getAnimations() ?? []) animation.finish();
    (box ?? root?.querySelector<HTMLElement>('.summary [role="status"]'))?.focus({ preventScroll: true });
    box?.scrollIntoView({ block: 'nearest' });
  }
  const approve = (id: string) => decideApproval(id, approveSlide(draft, id), `Aprobada la ${slideName(id)}.`);
  const withdraw = (id: string) => decideApproval(id, withdrawApproval(draft, id), place(id) ? `Quitada la aprobación de la ${slideName(id)}.` : `«${title(id)}» ya no está entre lo aprobado.`);
  const back = (id: string) => decideApproval(id, backToApproved(draft, id), `${place(id) ? 'De vuelta a la versión aprobada' : 'Recuperada la versión aprobada'}: «${approvalOf(draft, id)?.slide.title || 'sin título'}».`);
  async function undoApproval() {
    if (!undoable?.approval) return;
    const id = undoable.approval;
    draft = undoable.before;
    last = null;
    said = { draft, text: 'Deshecho.' };
    decisionGuard.replaced();
    await focusApproval(id);
  }
  function exportApproved() {
    const deck = approvedDeck(draft);
    refused = !deck.ok;
    said = null;
    if (!deck.ok) return;
    download(deck.draft, 'resultados-campana-ejemplo-aprobada.pptx');
    const { older } = deck;
    const other = draft.approved?.some(lookChanged) ? 'El diseño ha cambiado desde que aprobaste alguna: dicen lo mismo, pero se verán distintas.' : '';
    said = { draft, text: [`Exportada con ${draft.slides.length === 1 ? 'la diapositiva aprobada' : `las ${draft.slides.length} diapositivas aprobadas`}.`,
      older.length && `${older.length === 1 ? 'En esta' : 'En estas'} va la versión aprobada, no lo que ha cambiado después: ${older.map((slide) => approvedName(slide.id)).join('; ')}.`, other].filter(Boolean).join(' ') };
  }

  // Todo resuelto, también a mano: lo enviado ya no hace falta, ni la respuesta pegada, que con el envío siguiente
  // parecería la suya. Si vuelve a quedar algo por decidir, se guarda otra vez.
  $effect(() => {
    if (!changes.length) return;
    if (pending.length) sentDeck.reopen();
    else { sentDeck.finish(); pasted = ''; }
  });
  function clearProposal() {
    changes = [];
    current = undefined;
    last = null;
    message = warning = '';
  }
  function loadProposal(text: string, fromPaste: boolean): boolean {
    const proposed = readPresentationProposal(text);
    clearProposal();
    if (!proposed) { proposalNotice = 'No se encontró una presentación en ese texto. El bot tiene que devolver un bloque «json» con sus diapositivas.'; return false; }
    const read = sentDeck.base(fromPaste, proposed);
    const base = read.content ?? draft.slides;
    batch += 1;
    const found = slideChanges(base, proposed);
    changes = found.changes;
    const reordered = found.reordered ? 'El bot también propone otro orden: eso no se aplica desde aquí.' : '';
    if (!pending.length) { sentDeck.finish(); proposalNotice = `La propuesta no cambia ningún texto. ${reordered}`.trim(); return true; }
    proposalNotice = '';
    sure = read.sure;
    message = pending.length === 1 ? 'El bot propone un cambio.' : `El bot propone ${pending.length} cambios.`;
    const gone = pending.filter((change) => change.kind === 'drop-slide').length;
    warning = [!sure && 'No se sabe qué versión de la presentación leyó el bot: si cambiaste algo después de pedírselo, puede salir aquí como cambio suyo. Mira cada uno antes de aceptarlo; por eso no se pueden aceptar todos de golpe.', reordered, gone > 1 && gone >= base.length / 2 && 'La respuesta trae muchas menos diapositivas: quizá el bot solo ha devuelto las que cambian. Míralo antes de quitar nada.'].filter(Boolean).join(' ');
    // En el orden en que se ven, no en el que llegaron.
    current = pending[0].id;
    return true;
  }
  /** Va al cambio, no a su botón: una tecla que ya venía de camino no puede aceptarlo. */
  async function showCurrent() {
    await tick();
    const box = root?.querySelector<HTMLElement>(`[data-change="${current}"]`);
    // Si su diapositiva aún viaja a su sitio, llega ya: se va a donde queda, no a donde pasa.
    for (const animation of box?.closest('article')?.getAnimations() ?? []) animation.finish();
    box?.focus({ preventScroll: true });
    box?.scrollIntoView({ block: 'nearest' });
  }
  async function step(by: 1 | -1) {
    if (!pending.length) return;
    const index = pending.findIndex((change) => change.id === current);
    current = pending[index < 0 ? (by > 0 ? 0 : pending.length - 1) : (index + by + pending.length) % pending.length].id;
    message = '';
    await showCurrent();
  }
  async function fetchReply() {
    if (fetching || !replyIds.length) return;
    fetching = true;
    const pressed = document.activeElement;
    try {
      const { messages } = await api.channelHistory(channelId, 100);
      const reply = replyForReview(messages, replyIds);
      // Si la persona ha seguido con otra cosa, no se le quita el foco: F8 la lleva.
      const still = document.activeElement === pressed || document.activeElement === document.body;
      if (!reply) proposalNotice = 'El bot aún no ha respondido a esta revisión.';
      else if (loadProposal(reply.text, false) && pending.length && still) await showCurrent();
    } catch (error) { proposalNotice = `No se pudo leer la respuesta del bot: ${String(error)}`; }
    finally { fetching = false; }
  }
  async function reviewPasted() {
    if (loadProposal(pasted, true) && pending.length) await showCurrent();
  }
  async function decide(ids: number[], accept: boolean) {
    const index = pending.findIndex((change) => change.id === ids[0]);
    if (index < 0) return;
    const change = pending[index];
    const name = changeName(change);
    const before = { before: draft, changes, current };
    const result = decideSlideChanges(draft, changes, ids, accept);
    draft = result.draft;
    changes = result.changes;
    last = { ...before, after: draft };
    const left = pending.length;
    current = pending[Math.min(index, left - 1)]?.id;
    const [yes, no] = (['accepted', 'rejected'] as const).map((state) => changes.filter((item) => item.status === state).length);
    const touched = accept && ids.length === 1 && change.status === 'pending' && approvalOf(draft, change.slideId) ? ' La versión aprobada se conserva.' : '';
    message = !left ? `Todo decidido: ${yes} ${yes === 1 ? 'aceptado' : 'aceptados'} y ${no} ${no === 1 ? 'rechazado' : 'rechazados'}.${touched}`
      : `${ids.length > 1 ? '' : `${name}: ${accept ? 'aceptado' : 'rechazado'}. `}Queda${left === 1 ? ' 1' : `n ${left}`}${ids.length > 1 ? ' por decidir' : ''}.${touched}`;
    decisionGuard.replaced();
    if (left) await showCurrent();
    else await focusAfterRender(() => article(change.slideId) ?? root?.querySelector<HTMLElement>('#presentation-heading') ?? undefined);
    // Lo aceptado responde donde ha caído.
    if (accept && ids.length === 1) settle(article(change.slideId)?.querySelector('elementId' in change && change.elementId ? `[data-element="${CSS.escape(change.elementId)}"]` : 'h2'));
  }
  async function undo() {
    if (!last || last.approval || draft !== last.after) return;
    ({ before: draft, changes, current } = last);
    last = null;
    message = 'Deshecho. Vuelve a decidirlo.';
    await showCurrent();
  }
  const article = (id: string) => root?.querySelector<HTMLElement>(`article[data-slide="${CSS.escape(id)}"]`) ?? undefined;
  /** Desde la tira: al primer cambio de esa diapositiva o, si no tiene, a ella. */
  async function visit(slideId: string) {
    const first = pending.find((change) => change.slideId === slideId);
    if (first) { current = first.id; message = ''; await showCurrent(); return; }
    article(slideId)?.focus({ preventScroll: true });
    article(slideId)?.scrollIntoView({ block: 'start' });
  }
  const here = $derived(pending.find((change) => change.id === current)?.slideId);
  function keys(event: KeyboardEvent) {
    if (event.key !== 'F8' || !pending.length || event.defaultPrevented || !(event.target === document.body || root?.contains(event.target as Node))) return;
    event.preventDefault();
    void step(event.shiftKey ? -1 : 1);
  }
  function downloadPptx() {
    download(draft, 'resultados-campana-ejemplo.pptx');
    // Con algo aprobado, que no se tome por la versión aprobada.
    const loose = summary.filter((slide) => slide.state !== 'approved').length;
    if (draft.approved) said = { draft, text: `Descargado el borrador completo, tal como está ahora${loose ? `: ${loose === 1 ? 'una diapositiva no está aprobada así' : `${loose} diapositivas no están aprobadas así`}` : ''}. Para lo aprobado, usa «Exportar lo aprobado».` };
  }
  function download(source: PresentationDraft, name: string) {
    const bytes = serializePptx(source); const buffer = new ArrayBuffer(bytes.byteLength); new Uint8Array(buffer).set(bytes);
    const blob = new Blob([buffer], { type: 'application/vnd.openxmlformats-officedocument.presentationml.presentation' });
    const url = URL.createObjectURL(blob); const link = document.createElement('a');
    link.href = url; link.download = name; link.click(); URL.revokeObjectURL(url);
  }
</script>
{#snippet box(change: SlideChange, conflictText = 'Has cambiado este texto después. El bot proponía:')}
  {@const clash = clashing(change)}
  {@const now = currentSlideText(change, draft.slides)}
  <ChangeBox id={change.id} name={changeName(change)} stamp={`${batch}:${change.id}:${clash}:${approvalState(draft, change.slideId)} ${JSON.stringify(detail(change.id))}`} position={position(change.id)} conflict={clash} current={current === change.id}
    label={change.kind === 'drop-point' ? (clash ? 'El bot proponía quitar este punto, pero lo has cambiado después.' : 'Se quita este punto')
      : change.kind === 'drop-slide' ? (clash ? 'El bot proponía quitar esta diapositiva, pero la has cambiado después.' : 'Se quita esta diapositiva, con sus notas')
        : change.kind === 'add-slide' ? (clash ? `El bot proponía otra diapositiva aquí: ${slideText(change.slide)}` : 'Diapositiva nueva') : ''}
    out={change.kind === 'drop-point' || change.kind === 'drop-slide'}
    before={change.kind === 'text' ? change.before : change.kind === 'add-point' ? now ?? '' : ''} after={change.kind === 'text' ? change.after : change.kind === 'add-point' ? change.text : ''} fresh={change.kind === 'add-point'}
    notes={[...(clash ? [] : approvedNote(change)), ...(change.kind === 'drop-point' || change.kind === 'drop-slide' ? [] : detail(change.id).notes)]}
    ondecide={(accept) => void decide([change.id], accept)} onfocus={() => { if (current !== change.id) { current = change.id; message = ''; } }} onleave={() => article(change.slideId)?.focus()}>
    {#if clash && !('slide' in change) && change.kind !== 'drop-point'}{spots.get('lost')?.includes(change) ? 'La diapositiva de este cambio ya no está. El bot proponía:' : now === undefined ? 'Ese punto ya no está. El bot proponía:' : conflictText}{/if}
  </ChangeBox>
{/snippet}

<svelte:window onkeydown={keys} />

<section class="presentation wv" aria-labelledby="presentation-heading" bind:this={root}>
  <header><h3 id="presentation-heading" tabindex="-1">Borrador sintético de presentación</h3><button class="btn quiet" onclick={() => { if (keeper.leave('close')) onclose(); }}>Cerrar</button></header>
  <DraftNotices {view} history={false} onmine={() => keeper.settle(true)} ontheirs={() => keeper.settle(false)} onsave={() => keeper.persist(true)} onleave={onclose} />
  <p class="hint">Borrador local con cifras ficticias. Todo se guarda en este navegador; solo «Enviar revisión al chat» manda la revisión, una vez y con sus comentarios.</p>
  <div class="actions"><button class="btn" onclick={() => (draft = reorderSlides(draft))}>Reordenar diapositivas</button><button class="btn primary" onclick={downloadPptx}>Descargar PPTX editable</button></div>
  <nav class="strip" aria-label="Diapositivas"><ol>
    {#each deck as { slide, index, fresh } (slide.id)}
      {@const count = waiting(slide.id)}
      {@const mark = fresh ? undefined : approvalState(draft, slide.id)}
      <li><button type="button" class:touched={count > 0} class:fresh={!!fresh} aria-current={here === slide.id ? 'true' : undefined} onclick={() => void visit(slide.id)} aria-describedby={mark ? `strip-approval-${slide.id}` : undefined}
        aria-label={`${fresh ? 'Diapositiva nueva' : `Diapositiva ${index + 1}`}: ${slide.title || 'sin título'}${count ? `, ${count === 1 ? '1 cambio' : `${count} cambios`} por decidir` : ''}`}>
        <span class="thumb">{slide.title}</span><span class="under"><span>{fresh ? 'Nueva' : index + 1}</span>{#if mark}<span class="state {mark}"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" />{#if mark === 'approved'}<path d="M7.8 12.4l2.9 2.9 5.6-6" />{:else if mark === 'changed'}<path d="M12 7v6M12 16.6v.2" />{/if}</svg>{#if !count}{APPROVAL_WORD[mark]}{/if}</span><span class="sr-only" id={`strip-approval-${slide.id}`}>{APPROVAL_TOLD[mark]}</span>{/if}{#if count}<b>{count === 1 ? '1 cambio' : `${count} cambios`}</b>{/if}</span></button></li>
    {/each}
  </ol></nav>
  <ApprovalSummary slides={summary} {gone} {refused} message={said?.draft === draft ? said.text : ''} onexport={exportApproved} onvisit={(id) => void focusApproval(id)} onback={(id) => void back(id)} onwithdraw={(id) => void withdraw(id)}
    onundo={undoable?.approval && !place(undoable.approval) ? () => void undoApproval() : undefined} />
  {#if pending.length || message}
    <div class="stuck">{#key batch}
      <ProposalBar items={barItems} {current} {message} warning={warnings} {detail} onstep={(by) => void step(by)} onall={(ids, accept) => void decide(ids, accept)} onundo={undoable && !undoable.approval ? () => void undo() : undefined}
        allowAll={sure} keeps="Podrás deshacerlo mientras no cambies nada más: las presentaciones no guardan historial." />
    {/key}</div>
  {/if}
  {#each deck as { slide, index, fresh } (slide.id)}
    {#if fresh}
      <article data-slide={slide.id} tabindex="-1" class="proposed" aria-label="Diapositiva propuesta"><div class="stage">
        <div class="preview reviewing added"><h2><SeenText text={slide.title} /></h2>{#each slide.elements as element (element.id)}<p><SeenText text={element.text} /></p>{/each}<span class="number" aria-hidden="true">+</span></div>
        {#if slide.notes}<div class="notes-change"><h4>Notas</h4><p class="old"><SeenText text={slide.notes} /></p></div>{/if}
        <div class="whole">{@render box(fresh)}</div>
      </div></article>
    {:else}
    {@const whole = at(slide, 'rest').find((change) => change.kind === 'drop-slide')}
    {@const title = at(slide, 'title')[0]}
    {@const notes = at(slide, 'notes')[0]}
    <article data-slide={slide.id} tabindex="-1" class:leaving={whole && !clashing(whole)}><div class="stage"><div class="preview" class:reviewing={waiting(slide.id) > 0} aria-label={`Vista previa 16:9: ${slide.title}`}><h2>{#if title?.kind === 'text' && !clashing(title)}<WordDiff before={title.before} after={title.after} side="before" />{:else}{slide.title}{/if}</h2>
        {#each at(slide, 'title') as change (change.id)}<div class="spot big">{@render box(change)}</div>{/each}
        {#each at(slide, 'first') as change (change.id)}<div class="spot">{@render box(change)}</div>{/each}
        {#each slide.elements as element (element.id)}{@const old = struck(slide, `at ${element.id}`)}<p data-element={element.id} class:quoted={quoted(slide.id, element.id)} class:editing={editing === `${slide.id}:${element.id}`} class:gone={old?.kind === 'drop-point'}>{#if old?.kind === 'text'}<WordDiff before={old.before} after={old.after} side="before" />{:else}{element.text}{/if}</p>
          {#each [...at(slide, `at ${element.id}`), ...at(slide, `after ${element.id}`)] as change (change.id)}<div class="spot">{@render box(change)}</div>{/each}{/each}
        {#each at(slide, 'rest').filter((change) => change !== whole) as change (change.id)}<div class="spot">{@render box(change)}</div>{/each}
        <span class="number" aria-hidden="true">{index + 1}</span></div>
      {#if whole}<div class="whole">{@render box(whole)}</div>{/if}
      {#if notes?.kind === 'text'}<div class="notes-change"><h4>Notas</h4><p class="old">{#if clashing(notes)}{slide.notes}{:else}<WordDiff before={notes.before} after={notes.after} side="before" />{/if}</p>{@render box(notes)}</div>{/if}
      {#if slide.id === 'slide-results'}<figure class="chart-preview"><figcaption><strong>{draft.chart.title}</strong><span>Unidad: {draft.chart.unit}</span></figcaption><ul>{#each draft.chart.points as point (point.label)}<li><span>{point.label}</span><meter min="0" max="12" value={point.value}>{point.value}</meter><strong>{point.value} {draft.chart.unit}</strong></li>{/each}</ul><small>Fuente: {draft.chart.source}. Numeradores y denominadores, clics, impresiones, conversiones, gasto e ingresos quedan en la hoja editable.</small></figure>{/if}
      <SlideApproval slideId={slide.id} name={slideName(slide.id)} state={approvalState(draft, slide.id)} stamp={`aprobar ${approvalState(draft, slide.id)} ${JSON.stringify([slide, slide.id === 'slide-results' && draft.chart])}`} changes={approvedChanges(draft, slide.id)} pending={waiting(slide.id)} look={lookChanged(approvalOf(draft, slide.id))} fieldName={changedField}
        onapprove={() => void approve(slide.id)} onback={() => void back(slide.id)} onwithdraw={() => void withdraw(slide.id)} onundo={undoable?.approval === slide.id ? () => void undoApproval() : undefined} onleave={() => article(slide.id)?.focus()} /></div><div class="fields">
      <label>Título<input value={slide.title} oninput={(event) => (draft = { ...draft, slides: draft.slides.map(item => item.id === slide.id ? { ...item, title: event.currentTarget.value } : item) })} /></label>
      {#each slide.elements as element (element.id)}
        <label>{elementName(element.id)}<input value={element.text} onfocus={() => (editing = `${slide.id}:${element.id}`)} onblur={() => (editing = '')} oninput={(event) => (draft = editSlideText(draft, slide.id, element.id, event.currentTarget.value))} /></label>
      {/each}
      <label>Notas de presentación<textarea rows="3" value={slide.notes} oninput={(event) => (draft = { ...draft, slides: draft.slides.map(item => item.id === slide.id ? { ...item, notes: event.currentTarget.value } : item) })}></textarea></label>
      <label>Elemento para comentar<select value={target(slide)} onchange={(event) => (selected = event.currentTarget.value)}>{#each slide.elements as element (element.id)}<option value={element.id}>{elementName(element.id)}</option>{/each}</select></label>
      <label>Comentario<input bind:this={commentInputs[slide.id]} bind:value={note} /></label><button class="btn" aria-describedby={`slide-comment-help-${slide.id}`} onclick={() => comment(slide.id)}>Añadir comentario</button><span class="sr-only" id={`slide-comment-help-${slide.id}`}>Añade un comentario a la diapositiva {slide.title}</span>
      {#each draft.comments.filter(item => item.slideId === slide.id) as item (item.id)}<p class="note" class:stale={isCommentStale(draft, item)}><strong>{isCommentStale(draft, item) ? 'Referencia obsoleta' : 'Comentario'}:</strong> “{item.quote}” — {item.note} ({elementName(item.elementId)}) <button class="btn quiet" type="button" aria-describedby={`remove-comment-help-${item.id}`} onclick={() => removeComment(item.id, slide.id)}>Eliminar comentario</button><span class="sr-only" id={`remove-comment-help-${item.id}`}>Elimina el comentario de la diapositiva {slide.title}: {item.quote}</span></p>{/each}
    </div></article>
    {/if}
  {/each}
  {#each spots.get('lost') ?? [] as change (change.id)}<div class="whole">{@render box(change)}</div>{/each}
  {#if staleComments.length}
    <section aria-labelledby="stale-comments-heading">
      <h4 id="stale-comments-heading">Resolver comentarios obsoletos</h4>
      <p>Elige explícitamente un elemento vigente para re-anclar cada comentario o elimínalo. El envío seguirá bloqueado hasta resolverlos todos.</p>
      {#each staleComments as item (item.id)}
        <div class="stale-resolution">
          <p><strong>“{item.quote}”</strong> — {item.note}</p>
          <label>Nuevo anclaje
            <select value={reanchorTargets[item.id] ?? ''} onchange={(event) => (reanchorTargets[item.id] = event.currentTarget.value)}>
              <option value="">Elige diapositiva y elemento</option>
              {#each draft.slides as targetSlide (targetSlide.id)}
                {#each targetSlide.elements as targetElement (targetElement.id)}
                  <option value={`${targetSlide.id}:${targetElement.id}`}>{targetSlide.title} · {targetElement.id}: {targetElement.text}</option>
                {/each}
              {/each}
            </select>
          </label>
          <button class="btn" type="button" aria-describedby={`reanchor-help-${item.id}`} onclick={() => reanchor(item.id)} disabled={!reanchorTargets[item.id]}>Re-anclar comentario</button><span class="sr-only" id={`reanchor-help-${item.id}`}>Re-ancla el comentario: {item.quote}</span>
          <button class="btn quiet" type="button" aria-describedby={`stale-remove-help-${item.id}`} onclick={() => removeComment(item.id)}>Eliminar comentario</button><span class="sr-only" id={`stale-remove-help-${item.id}`}>Elimina el comentario obsoleto: {item.quote}</span>
        </div>
      {/each}
    </section>
  {/if}
  <section class="proposal" aria-label="Propuesta del bot">
    <h4>Propuesta del bot</h4>
    <p class="hint">Cada cambio se ve sobre su diapositiva, con lo de antes tachado, y lo decides ahí. F8 lleva al siguiente y Mayús+F8 al anterior.</p>
    <button class="btn" type="button" onclick={fetchReply} disabled={fetching || !replyIds.length}>{fetching ? 'Buscando…' : 'Traer respuesta del bot a esta revisión'}</button>
    <label for="slides-proposal">O pega aquí la presentación que devolvió el bot</label>
    <textarea id="slides-proposal" bind:value={pasted} rows="4"></textarea>
    <button class="btn" type="button" onclick={reviewPasted}>Revisar propuesta</button>
    {#if proposalNotice}<p role="status">{proposalNotice}</p>{/if}
  </section>
  <button bind:this={sendButton} class="btn primary" onclick={send} disabled={sending || sentMessage === payload || !canSendPresentationReview(draft)}>{sending ? 'Enviando…' : 'Enviar revisión al chat'}</button>
  {#if staleComments.length}<p role="alert">No se puede enviar: {staleComments.length} comentario(s) tienen una referencia obsoleta. El anclaje conserva su diapositiva y elemento originales.</p>{/if}
  {#if status}<p bind:this={statusMessage} role="status" tabindex="-1">{status}</p>{/if}
</section>
<style>
  .presentation { --box-margin: 150px 16px 24px; container-type: inline-size; display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; min-width: 0; max-width: 100%; overflow-wrap: anywhere; font-weight: 500; }
  .presentation header, .actions { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 8px; }
  h3 { margin: 0; font-size: 20px; font-weight: 700; color: var(--text-strong); }
  h4 { margin: 0; font-size: 16px; color: var(--text-strong); }
  p { margin: 0; }
  .hint { max-width: 74ch; color: var(--muted); font-size: 13px; font-weight: 500; line-height: 1.5; }
  .actions { justify-content: flex-start; padding: 7px 8px; border-radius: 14px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  article:focus { outline: none; }
  article:focus-visible { outline: 2px solid var(--cyan); outline-offset: 4px; border-radius: 6px; }
  article { display: grid; scroll-margin-top: 90px; grid-template-columns: minmax(0, 1fr); align-items: start; gap: 20px; min-width: 0; padding-block: 14px 22px; border-bottom: 1px solid var(--line); }
  .stage { min-width: 0; }
  /* La diapositiva escala entera: las letras van con su ancho, no con el de la ventana. */
  .preview { container-type: inline-size; position: relative; aspect-ratio: 16 / 9; display: flex; flex-direction: column; justify-content: center; padding: 0 8%; overflow: hidden; border-radius: 6px; background: var(--surface); box-shadow: var(--edge), var(--lift-3); }
  .preview h2 { margin: 0 0 3cqi; font-size: clamp(17px, 6.4cqi, 44px); font-weight: 700; line-height: 1.15; letter-spacing: -.01em; color: var(--text-strong); }
  .preview p { width: fit-content; max-width: 100%; margin: .7cqi 0; padding: 2px 6px; margin-inline-start: -6px; border-radius: 4px; font-size: clamp(12px, 3.1cqi, 22px); line-height: 1.4; color: var(--soft); transition: background-color var(--t-2), box-shadow var(--t-2); }
  .preview .quoted { box-shadow: inset 0 -2px 0 var(--yellow); }
  .preview .editing { background: var(--selection); color: var(--text-strong); }
  /* Con cambios, la diapositiva crece lo que haga falta: nada de lo que se decide queda cortado. */
  .preview.reviewing { overflow: visible; padding-block: 5%; }
  .spot { width: 100%; margin: 4px 0 8px; --ins-size: clamp(14px, 3.1cqi, 22px); }
  .spot.big { margin: -1cqi 0 2.4cqi; --ins-size: clamp(17px, 6.4cqi, 44px); }
  .gone { color: var(--muted); text-decoration: line-through; text-decoration-color: var(--red); }
  .added { background: color-mix(in srgb, var(--green) 10%, var(--surface)); }
  .leaving .preview { background: color-mix(in srgb, var(--red) 8%, var(--surface)); }
  .leaving .preview > :is(h2, p) { color: var(--soft); text-decoration: line-through; text-decoration-color: var(--red); }
  .whole { margin-top: 10px; }
  .notes-change { display: grid; gap: 6px; margin-top: 12px; padding: 12px 16px; border-radius: 6px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); font-size: 14px; }
  .notes-change h4 { font-size: 13px; color: var(--soft); }
  .old { color: var(--text); line-height: 1.5; white-space: pre-wrap; }
  .stuck { position: sticky; top: 0; z-index: 4; min-width: 0; }
  .strip { min-width: 0; }
  .strip ol { display: flex; gap: 10px; margin: 0; padding: 4px 4px 8px; overflow-x: auto; list-style: none; }
  /* `relative`: el texto para el lector se queda dentro de la tira, que se desplaza. */
  .strip li { position: relative; flex: none; }
  .strip button { display: grid; gap: 5px; width: 116px; padding: 0; border: 0; background: none; color: var(--muted); font: 600 12px var(--sans); text-align: start; cursor: pointer; }
  .thumb { display: grid; align-content: center; box-sizing: border-box; aspect-ratio: 16 / 9; padding: 6px 9px; overflow: hidden; border-radius: 6px; background: var(--surface); box-shadow: 0 0 0 1px var(--line), var(--lift-1); color: var(--text-strong); font-size: 11.5px; line-height: 1.25; transition: box-shadow var(--t-1), transform var(--t-2) var(--ease-spring); }
  .strip button:hover .thumb { box-shadow: 0 0 0 1px var(--control-line), var(--lift-2); transform: translateY(-1px); }
  .strip .touched .thumb { box-shadow: 0 0 0 2px var(--purple); }
  .strip .fresh .thumb { background: color-mix(in srgb, var(--green) 13%, var(--surface)); }
  .strip [aria-current] .thumb { box-shadow: 0 0 0 3px var(--purple), var(--lift-2); }
  .under { display: flex; align-items: center; gap: 7px; min-height: 18px; }
  .under b { margin-inline-start: auto; }
  .state { display: inline-flex; align-items: center; gap: 4px; font-weight: 500; }
  .state svg { flex: none; width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round; }
  .state.none svg { stroke-dasharray: 3 3.3; }
  .state:is(.approved, .changed) { color: var(--text-strong); font-weight: 650; }
  .state.approved svg { stroke: var(--green); }
  .state.changed svg { stroke: var(--yellow); }
  .strip b { padding: 1px 7px; border-radius: 9px; background: color-mix(in srgb, var(--purple) 22%, var(--surface)); color: var(--text-strong); font-weight: 700; }
  .proposal { display: grid; grid-template-columns: minmax(0, 1fr); justify-items: start; gap: 9px; }
  .presentation .proposal label { margin: 0; }
  .proposal textarea { font-family: var(--mono); font-size: 13px; }
  .proposal [role='status'] { padding: 10px 14px; border-radius: var(--r-2); background: var(--neutral-wash); color: var(--text-strong); font-size: 14px; }
  .number { position: absolute; right: 4%; bottom: 5%; font-size: 12px; color: var(--muted); }
  .chart-preview { margin: 12px 0 0; padding: 14px 18px; border-radius: 6px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); font-size: 14px; }
  .chart-preview figcaption { display: flex; justify-content: space-between; flex-wrap: wrap; gap: 4px 14px; }
  .chart-preview figcaption strong { color: var(--text-strong); }
  .chart-preview figcaption span, .chart-preview small { color: var(--muted); }
  .chart-preview ul { list-style: none; margin: 12px 0; padding: 0; display: grid; gap: 8px; }
  .chart-preview li { display: grid; grid-template-columns: minmax(4rem, 7rem) minmax(0, 1fr) auto; align-items: center; gap: 12px; }
  meter { width: 100%; height: 12px; border: 0; background: var(--neutral-tint); border-radius: 0 4px 4px 0; }
  meter::-webkit-meter-bar { height: 12px; border: 0; background: var(--neutral-tint); border-radius: 0 4px 4px 0; }
  meter::-webkit-meter-optimum-value { background: var(--blue); }
  .fields { min-width: 0; }
  .presentation label { display: grid; gap: 4px; margin: 0 0 10px; min-width: 0; font-size: 13px; color: var(--soft); }
  .presentation :is(input, select, textarea) { width: 100%; min-width: 0; }
  .note { margin-top: 10px; padding: 10px 14px; border-radius: 12px; background: var(--surface); box-shadow: var(--edge), var(--lift-1); font-size: 14px; }
  .note strong { color: var(--yellow); }
  .stale { box-shadow: 0 0 0 1px var(--yellow); }
  .stale-resolution { min-width: 0; margin-top: 12px; padding: 14px 16px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .presentation > [role='alert'] { padding: 10px 14px; border-radius: var(--r-2); background: var(--warning-wash); color: var(--text-strong); font-size: 14px; }
  .presentation > [role='status'] { font-size: 14px; color: var(--soft); }
  .presentation > .primary { justify-self: start; }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
  @container (min-width: 760px) { article { grid-template-columns: minmax(0, 1.55fr) minmax(250px, 1fr); gap: 32px; } }
</style>
