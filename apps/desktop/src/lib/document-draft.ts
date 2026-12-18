// Borrador local de una página del canal con comentarios anclados (cortes 1 a 4 de #1248).
// El borrador vive en memoria. Lo único que sale es un mensaje al chat del canal con la
// revisión (corte 2); la propuesta del bot se revisa como cambios marcados y lo aceptado
// solo cambia el borrador (corte 3); un historial local de versiones permite volver atrás
// (corte 4). Nunca publica la página ni la guarda en la Biblioteca.

/** Comentario anclado a un texto exacto y a su número de aparición (desde 0). */
export interface DraftComment {
  id: number;
  quote: string;
  occurrence: number;
  /** Desplazamiento de la cita en el Markdown actual (el último conocido si está desfasado). */
  start: number;
  note: string;
  /** La aparición anclada desapareció en una edición: no se reasigna a otra coincidencia. */
  stale: boolean;
}

export type HunkStatus = 'pending' | 'accepted' | 'rejected' | 'conflict';

/** Un cambio de la propuesta del bot: sustituir `removed` (en `start` del borrador) por `inserted`. */
export interface ProposalHunk {
  id: number;
  /** Desplazamiento de `removed` en el Markdown actual mientras está pendiente. */
  start: number;
  removed: string;
  /** Texto que se incorporará al aceptar; la persona puede editarlo antes. */
  inserted: string;
  /** Lo que propuso el bot, para saber si se ha editado. */
  proposed: string;
  status: HunkStatus;
}

export interface BotProposal {
  hunks: ProposalHunk[];
  /** El borrador cambió entre el envío al chat y la llegada de la propuesta. */
  stale: boolean;
}

export interface DocumentDraft {
  pageId: string;
  baseVersion: number;
  markdown: string;
  comments: DraftComment[];
  nextId: number;
  /** Markdown del último envío correcto al chat: el texto sobre el que responde el bot. */
  sentMarkdown: string | null;
  proposal: BotProposal | null;
  /** Versiones guardadas del borrador, de la más antigua a la más reciente (corte 4). */
  history: DraftVersion[];
  nextVersionId: number;
}

/**
 * Instantánea local del estado revisable: texto, comentarios (con su ancla, aparición,
 * desplazamiento y desfase tal cual) y propuesta del bot. No incluye lo enviado al chat,
 * que es un hecho y no se deshace.
 */
export interface DraftVersion {
  id: number;
  label: string;
  /** Milisegundos desde la época, cuando se guardó. */
  at: number;
  markdown: string;
  comments: DraftComment[];
  proposal: BotProposal | null;
}

/** Versiones que se conservan; al pasar de aquí se descartan las más antiguas salvo la primera. */
export const MAX_DRAFT_VERSIONS = 50;

export interface DraftSource {
  id: string;
  version: number;
  markdown: string;
}

export function createDraft(page: DraftSource, at: number = Date.now()): DocumentDraft {
  const draft: DocumentDraft = {
    pageId: page.id, baseVersion: page.version, markdown: page.markdown, comments: [], nextId: 1,
    sentMarkdown: null, proposal: null, history: [], nextVersionId: 1,
  };
  return saveVersion(draft, `Versión ${page.version} de la página`, at);
}

// --- Historial local y vuelta atrás (corte 4) ---

function sameState(draft: DocumentDraft, version: DraftVersion): boolean {
  return draft.markdown === version.markdown
    && JSON.stringify(draft.comments) === JSON.stringify(version.comments)
    && JSON.stringify(draft.proposal) === JSON.stringify(version.proposal);
}

/** El estado actual del borrador es exactamente el de esta versión. */
export function isCurrentVersion(draft: DocumentDraft, id: number): boolean {
  const version = draft.history.find((item) => item.id === id);
  return !!version && sameState(draft, version);
}

/**
 * Guarda el estado actual como versión. Si es idéntico a la última guardada, no añade
 * otra. Solo queda en memoria, como el borrador: no publica ni guarda nada fuera.
 */
export function saveVersion(draft: DocumentDraft, label: string, at: number = Date.now()): DocumentDraft {
  const last = draft.history[draft.history.length - 1];
  if (last && sameState(draft, last)) return draft;
  const version: DraftVersion = {
    id: draft.nextVersionId, label, at, markdown: draft.markdown, comments: draft.comments, proposal: draft.proposal,
  };
  let history = [...draft.history, version];
  // Se descartan las más antiguas, salvo la primera (la página tal como se abrió).
  if (history.length > MAX_DRAFT_VERSIONS) history = [history[0], ...history.slice(-(MAX_DRAFT_VERSIONS - 1))];
  return { ...draft, history, nextVersionId: draft.nextVersionId + 1 };
}

/**
 * Vuelve a una versión guardada: recupera su texto, sus comentarios con los anclajes y
 * desfases que tenían y su propuesta (los cambios aceptados después vuelven a estar
 * pendientes). Antes guarda el estado actual, así que la vuelta atrás también se deshace.
 */
export function restoreVersion(draft: DocumentDraft, id: number, at: number = Date.now()): DocumentDraft {
  const version = draft.history.find((item) => item.id === id);
  if (!version || sameState(draft, version)) return draft;
  const saved = saveVersion(draft, `Antes de volver a «${version.label}»`, at);
  return { ...saved, markdown: version.markdown, comments: version.comments, proposal: version.proposal };
}

/** Posición de la aparición `occurrence` de `quote` en `text`, o -1 si no existe. */
export function findOccurrence(text: string, quote: string, occurrence: number): number {
  if (!quote || occurrence < 0) return -1;
  let index = -1;
  for (let seen = 0; seen <= occurrence; seen += 1) {
    index = text.indexOf(quote, index + 1);
    if (index < 0) return -1;
  }
  return index;
}

/** Número de aparición de `quote` que empieza exactamente en `start`. */
export function occurrenceAt(text: string, quote: string, start: number): number {
  let count = 0;
  for (let index = text.indexOf(quote); index >= 0 && index < start; index = text.indexOf(quote, index + 1)) {
    count += 1;
  }
  return count;
}

/**
 * Añade un comentario sobre la selección [start, end) del Markdown actual.
 * Devuelve el mismo borrador si la selección o la nota están vacías.
 */
export function addComment(draft: DocumentDraft, start: number, end: number, note: string): DocumentDraft {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(draft.markdown.length, Math.max(start, end));
  const quote = draft.markdown.slice(from, to);
  const text = note.trim();
  if (!quote.trim() || !text) return draft;
  const comment: DraftComment = {
    id: draft.nextId,
    quote,
    occurrence: occurrenceAt(draft.markdown, quote, from),
    start: from,
    note: text,
    stale: false,
  };
  return { ...draft, comments: [...draft.comments, comment], nextId: draft.nextId + 1 };
}

export function removeComment(draft: DocumentDraft, id: number): DocumentDraft {
  return { ...draft, comments: draft.comments.filter((comment) => comment.id !== id) };
}

/** [from, oldEnd) del texto antiguo pasa a ser [from, newEnd) del nuevo. */
interface Change {
  from: number;
  oldEnd: number;
  newEnd: number;
}

/** Tramo cambiado entre dos textos: [from, oldEnd) del antiguo pasa a [from, newEnd) del nuevo. */
function changedRange(before: string, after: string): Change {
  const limit = Math.min(before.length, after.length);
  let prefix = 0;
  while (prefix < limit && before[prefix] === after[prefix]) prefix += 1;
  let suffix = 0;
  while (suffix < limit - prefix && before[before.length - 1 - suffix] === after[after.length - 1 - suffix]) {
    suffix += 1;
  }
  return { from: prefix, oldEnd: before.length - suffix, newEnd: after.length - suffix };
}

/**
 * Sustituye el Markdown del borrador conservando el texto nuevo tal cual.
 * Cada comentario sigue a su aparición si la edición no la toca; si la toca o
 * la borra, queda desfasado y no se mueve a otra coincidencia del mismo texto.
 */
export function editDraft(draft: DocumentDraft, markdown: string): DocumentDraft {
  if (markdown === draft.markdown) return draft;
  return applyChange(draft, markdown, changedRange(draft.markdown, markdown));
}

/** Aplica un cambio conocido: mueve o desfasa comentarios y cambios pendientes de la propuesta. */
function applyChange(draft: DocumentDraft, markdown: string, change: Change): DocumentDraft {
  const { from, oldEnd, newEnd } = change;
  const delta = newEnd - oldEnd;
  const comments = draft.comments.map((comment) => {
    if (comment.stale) return comment;
    const end = comment.start + comment.quote.length;
    let start: number;
    if (oldEnd <= comment.start) start = comment.start + delta;
    else if (from >= end) start = comment.start;
    else return { ...comment, stale: true };
    if (markdown.slice(start, start + comment.quote.length) !== comment.quote) return { ...comment, stale: true };
    return { ...comment, start, occurrence: occurrenceAt(markdown, comment.quote, start) };
  });
  const proposal = draft.proposal && { ...draft.proposal, hunks: rebaseHunks(draft.proposal.hunks, markdown, change) };
  return { ...draft, markdown, comments, proposal };
}

/**
 * Sigue los cambios pendientes de la propuesta tras una edición. Más estricto que los
 * comentarios: una edición que toca el tramo o solo lo roza (incluso una inserción en su
 * borde) lo deja en conflicto, porque aceptarlo pisaría lo que acaba de escribir la persona.
 */
function rebaseHunks(hunks: ProposalHunk[], markdown: string, change: Change): ProposalHunk[] {
  const { from, oldEnd, newEnd } = change;
  return hunks.map((hunk) => {
    if (hunk.status !== 'pending') return hunk;
    const end = hunk.start + hunk.removed.length;
    let start: number;
    if (oldEnd < hunk.start) start = hunk.start + newEnd - oldEnd;
    else if (from > end) start = hunk.start;
    else return { ...hunk, status: 'conflict' as const };
    if (markdown.slice(start, start + hunk.removed.length) !== hunk.removed) return { ...hunk, status: 'conflict' as const };
    return { ...hunk, start };
  });
}

// --- Propuesta del bot como cambios marcados (corte 3) ---

/** Líneas con su salto final; la última puede no tenerlo. */
function splitLines(text: string): string[] {
  return text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
}

/** Por encima de este producto de líneas, no se busca el diff mínimo: un solo cambio. */
const MAX_DIFF_CELLS = 4_000_000;

/** Cambios por líneas de `before` a `after`, con desplazamientos en `before`. */
export function diffLines(before: string, after: string): { start: number; removed: string; inserted: string }[] {
  if (before === after) return [];
  const a = splitLines(before);
  const b = splitLines(after);
  if (a.length * b.length > MAX_DIFF_CELLS) {
    const { from, oldEnd, newEnd } = changedRange(before, after);
    return [{ start: from, removed: before.slice(from, oldEnd), inserted: after.slice(from, newEnd) }];
  }
  // Tabla de la subsecuencia común más larga, de atrás adelante.
  const width = b.length + 1;
  const lcs = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      lcs[i * width + j] = a[i] === b[j]
        ? lcs[(i + 1) * width + j + 1] + 1
        : Math.max(lcs[(i + 1) * width + j], lcs[i * width + j + 1]);
    }
  }
  const hunks: { start: number; removed: string; inserted: string }[] = [];
  let i = 0;
  let j = 0;
  let offset = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      offset += a[i].length;
      i += 1;
      j += 1;
      continue;
    }
    const start = offset;
    let removed = '';
    let inserted = '';
    while ((i < a.length || j < b.length) && !(i < a.length && j < b.length && a[i] === b[j])) {
      if (j >= b.length || (i < a.length && lcs[(i + 1) * width + j] >= lcs[i * width + j + 1])) {
        removed += a[i];
        offset += a[i].length;
        i += 1;
      } else {
        inserted += b[j];
        j += 1;
      }
    }
    hunks.push({ start, removed, inserted });
  }
  return hunks;
}

/**
 * Prepara la propuesta del bot como cambios marcados. Se compara con el texto que vio el
 * bot (el último enviado al chat o, si no se ha enviado, el borrador actual). Si la persona
 * ha editado después, los cambios que tocan esas ediciones quedan en conflicto.
 */
export function loadProposal(draft: DocumentDraft, proposed: string): DocumentDraft {
  const base = draft.sentMarkdown ?? draft.markdown;
  let id = 0;
  let hunks: ProposalHunk[] = diffLines(base, proposed).map((hunk) => ({
    id: ++id, ...hunk, proposed: hunk.inserted, status: 'pending',
  }));
  const stale = base !== draft.markdown;
  if (stale) hunks = rebaseHunks(hunks, draft.markdown, changedRange(base, draft.markdown));
  return { ...draft, proposal: { hunks, stale } };
}

export function clearProposal(draft: DocumentDraft): DocumentDraft {
  return draft.proposal ? { ...draft, proposal: null } : draft;
}

function setHunk(draft: DocumentDraft, id: number, update: (hunk: ProposalHunk) => ProposalHunk): DocumentDraft {
  if (!draft.proposal) return draft;
  const hunks = draft.proposal.hunks.map((hunk) => (hunk.id === id ? update(hunk) : hunk));
  return { ...draft, proposal: { ...draft.proposal, hunks } };
}

/** Cambia el texto que se incorporará al aceptar un cambio pendiente. */
export function editHunk(draft: DocumentDraft, id: number, text: string): DocumentDraft {
  return setHunk(draft, id, (hunk) => (hunk.status === 'pending' ? { ...hunk, inserted: text } : hunk));
}

/** Descarta un cambio pendiente o en conflicto; el borrador no cambia. */
export function rejectHunk(draft: DocumentDraft, id: number): DocumentDraft {
  return setHunk(draft, id, (hunk) => (hunk.status === 'pending' || hunk.status === 'conflict'
    ? { ...hunk, status: 'rejected' }
    : hunk));
}

/**
 * Incorpora un cambio pendiente al borrador local (no publica nada). Si el texto que
 * sustituye ya no está donde se esperaba, lo deja en conflicto sin tocar el borrador.
 */
export function acceptHunk(draft: DocumentDraft, id: number): DocumentDraft {
  const hunk = draft.proposal?.hunks.find((item) => item.id === id);
  if (!hunk || hunk.status !== 'pending') return draft;
  const end = hunk.start + hunk.removed.length;
  if (draft.markdown.slice(hunk.start, end) !== hunk.removed) {
    return setHunk(draft, id, (item) => ({ ...item, status: 'conflict' }));
  }
  const markdown = draft.markdown.slice(0, hunk.start) + hunk.inserted + draft.markdown.slice(end);
  const accepted = setHunk(draft, id, (item) => ({ ...item, status: 'accepted' }));
  return applyChange(accepted, markdown, { from: hunk.start, oldEnd: end, newEnd: hunk.start + hunk.inserted.length });
}

export function acceptAllHunks(draft: DocumentDraft): DocumentDraft {
  const ids = draft.proposal?.hunks.filter((hunk) => hunk.status === 'pending').map((hunk) => hunk.id) ?? [];
  return ids.reduce(acceptHunk, draft);
}

export function rejectAllHunks(draft: DocumentDraft): DocumentDraft {
  const ids = draft.proposal?.hunks.filter((hunk) => hunk.status === 'pending').map((hunk) => hunk.id) ?? [];
  return ids.reduce(rejectHunk, draft);
}

/** Anota el Markdown que acaba de enviarse al chat: la base de la próxima propuesta. */
export function markSent(draft: DocumentDraft, markdown: string): DocumentDraft {
  return { ...draft, sentMarkdown: markdown };
}

/**
 * Texto propuesto dentro de una respuesta del bot: el primer bloque ```markdown (o ```md)
 * si lo hay; si no, la respuesta entera.
 */
export function extractProposal(text: string): string {
  const open = /^(`{3,}|~{3,})[ \t]*(?:markdown|md)[ \t]*\n/im.exec(text);
  if (!open) return text;
  const fence = open[1];
  const body = text.slice(open.index + open[0].length);
  const close = new RegExp(`^${fence[0] === '`' ? '`' : '~'}{${fence.length},}[ \\t]*$`, 'm').exec(body);
  return close ? body.slice(0, close.index) : body;
}

/** Lo que devuelve `sendMessage` y sirve para reconocer las respuestas a ese envío. */
export interface SendAccepted {
  reply_id: string;
  responders?: { reply_id: string }[];
  delivery: string;
}

/**
 * Ids de los mensajes que responderán a este envío, en orden: `reply_id` y, en un grupo,
 * los de `responders`. Un envío parado (`stopped`) no tendrá respuesta.
 */
export function expectedReplies(accepted: SendAccepted): string[] {
  if (accepted.delivery === 'stopped') return [];
  return [...new Set([accepted.reply_id, ...(accepted.responders ?? []).map((r) => r.reply_id)])];
}

/** Mensaje mínimo del chat que hace falta para buscar la respuesta del bot. */
export interface ChatReply {
  id: string;
  author: { kind: string };
  text: string;
}

/**
 * La respuesta de bot a este envío: el primer id esperado (en su orden) que ya está en el
 * historial con texto. Nunca toma otro mensaje de bot, aunque sea posterior.
 */
export function replyForReview<T extends ChatReply>(messages: T[], replyIds: string[]): T | null {
  for (const id of replyIds) {
    const reply = messages.find((message) => message.id === id && message.author.kind === 'bot' && message.text.trim());
    if (reply) return reply;
  }
  return null;
}

/** Límite de texto de un mensaje en bytes UTF-8; el mismo que `MAX_MESSAGE_TEXT` de omabot-proto. */
export const MAX_MESSAGE_TEXT = 256 * 1024;

/** Lo que identifica la página revisada en el mensaje. */
export interface ReviewContext {
  channelId: string;
  pageTitle: string;
}

/** Valla de código más larga que cualquier racha de acentos graves del texto. */
function fenceFor(text: string): string {
  const longest = Math.max(0, ...(text.match(/`+/g) ?? []).map((run) => run.length));
  return '`'.repeat(Math.max(3, longest + 1));
}

function quoted(text: string): string {
  return text.split('\n').map((line) => `> ${line}`).join('\n');
}

/**
 * Texto del mensaje con la revisión: empieza siempre por «Revisión de documento» (nunca
 * por `/`, para que no se lea como una orden) e incluye canal, página, el Markdown
 * revisado completo y los comentarios con su cita.
 */
export function reviewMessage(draft: DocumentDraft, context: ReviewContext): string {
  const fence = fenceFor(draft.markdown);
  const lines = [
    `Revisión de documento: «${context.pageTitle}»`,
    '',
    `- Canal: ${context.channelId}`,
    `- Página: ${draft.pageId} (revisión sobre la versión ${draft.baseVersion})`,
    '- Es un borrador local: la página no se ha publicado ni modificado.',
    '- Responde con la versión completa propuesta en un único bloque ```markdown.',
    '',
    '## Texto revisado',
    '',
    `${fence}markdown`,
    draft.markdown,
    fence,
    '',
    `## Comentarios (${draft.comments.length})`,
    '',
  ];
  if (!draft.comments.length) lines.push('Sin comentarios.');
  draft.comments.forEach((comment, index) => {
    const where = comment.stale ? 'desfasado: el texto comentado ya no está' : `aparición ${comment.occurrence + 1}`;
    lines.push(`${index + 1}. Sobre (${where}):`, '', quoted(comment.quote), '', `   ${comment.note}`, '');
  });
  return lines.join('\n').trimEnd() + '\n';
}

/** Error comprensible si el mensaje no cabe; `null` si se puede enviar. */
export function reviewTooLarge(text: string): string | null {
  const bytes = new TextEncoder().encode(text).length;
  if (bytes <= MAX_MESSAGE_TEXT) return null;
  const kib = (n: number) => Math.ceil(n / 1024);
  return `La revisión ocupa ${kib(bytes)} KiB y el chat admite como máximo ${kib(MAX_MESSAGE_TEXT)} KiB. `
    + 'Acorta el texto o los comentarios y vuelve a intentarlo; no se ha enviado nada.';
}

/** La firma de `api.sendMessage` que usa el envío de la revisión. */
export type ReviewSend<T> = (
  channel: string,
  text: string,
  attachments: string[],
  mode: 'queue',
  opts: { clientId: string },
) => Promise<T>;

export type ReviewSendResult<T> = { ok: true; accepted: T } | { ok: false; error: string };

/**
 * Envía revisiones de una en una. Mientras un envío está en curso, otra llamada devuelve
 * el mismo envío (un doble clic no llama dos veces). Cada envío lleva un `clientId` nuevo;
 * solo si falla y se reintenta el mismo texto al mismo canal se conserva, para que omabotd
 * no lo duplique si la primera vez sí llegó.
 */
export function createReviewSender<T>(send: ReviewSend<T>, newId: () => string) {
  let inFlight: Promise<ReviewSendResult<T>> | null = null;
  let lastTry: { channel: string; text: string; id: string } | null = null;

  async function run(channel: string, text: string): Promise<ReviewSendResult<T>> {
    const tooLarge = reviewTooLarge(text);
    if (tooLarge) return { ok: false, error: tooLarge };
    const id = lastTry && lastTry.channel === channel && lastTry.text === text ? lastTry.id : newId();
    lastTry = { channel, text, id };
    try {
      const accepted = await send(channel, text, [], 'queue', { clientId: id });
      lastTry = null;
      return { ok: true, accepted };
    } catch (e) {
      return { ok: false, error: `No se ha podido enviar la revisión: ${String(e)}. Puedes reintentarlo sin duplicarla.` };
    }
  }

  return {
    get sending() {
      return inFlight !== null;
    },
    send(channel: string, text: string): Promise<ReviewSendResult<T>> {
      if (!inFlight) inFlight = run(channel, text).finally(() => (inFlight = null));
      return inFlight;
    },
  };
}
