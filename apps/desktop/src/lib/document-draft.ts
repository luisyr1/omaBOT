// Borrador local de una página del canal con comentarios anclados (cortes 1 a 4 de #1248).
// El borrador vive en memoria. Lo único que sale es un mensaje al chat del canal con la
// revisión (corte 2); la propuesta del bot se revisa como cambios marcados y lo aceptado
// solo cambia el borrador (corte 3); un historial local de versiones permite volver atrás
// (corte 4). Nunca publica la página ni la guarda en la Biblioteca.

import type { DraftShape } from './draft-storage.ts';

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

/** [from, oldEnd) del texto antiguo pasa a ser [from, newEnd) del nuevo. */
export interface Change {
  from: number;
  oldEnd: number;
  newEnd: number;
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

/** Petición «Pedir un cambio al bot»: qué fragmento se pidió cambiar y cómo reconocer su respuesta. */
export interface ChangeAsk {
  /** Referencia que lleva el mensaje; con ella se encuentra en el chat aunque se retoque el resto. */
  code: string;
  /** Desplazamiento de `quote` en el Markdown actual mientras no se toque. */
  start: number;
  quote: string;
  request: string;
  /** El fragmento cambió después de pedirlo: la respuesta ya no se puede aplicar. */
  stale: boolean;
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
  /** Peticiones sobre un fragmento que esperan respuesta; falta en borradores anteriores. */
  asks?: ChangeAsk[];
  /** Cambios exactos desde `sentMarkdown`, en orden; falta si no se conocen todos. */
  sentChanges?: Change[];
}

/** Orígenes citados explícitamente en las definiciones Markdown de la página. */
export function citationOrigins(markdown: string): string[] {
  const origins = new Set<string>();
  const visibleMarkdown = markdown.replace(/<!--[\s\S]*?(?:-->|$)/g, (comment) => comment.replace(/[^\n]/g, ''));
  for (const line of visibleMarkdown.split(/\r?\n/)) {
    const match = line.match(/^\s*\[\^(\d+)\]:\s*(https?:\/\/[^\s]+)\s*$/i);
    if (!match) continue;
    try {
      const url = new URL(match[2]);
      if (!url.username && !url.password) origins.add(url.origin);
    } catch { /* Definición mal formada: el exportador la omitirá. */ }
  }
  return [...origins];
}

/** Un borrador propio aún no tiene versión publicada (0): al exportarlo es su primera revisión. */
export const exportRevision = (version: number) => Math.max(1, version);

/** Peticiones de exportación: el DOCX conserva comentarios; el PDF solo recibe el informe. */
export function reportExportInputs(input: {
  botId: string;
  title: string;
  revision: number;
  markdown: string;
  comments: DraftComment[];
}) {
  const report = {
    botId: input.botId,
    title: input.title,
    revision: exportRevision(input.revision),
    markdown: input.markdown,
    allowedOrigins: citationOrigins(input.markdown),
  };
  return {
    docx: {
      ...report,
      comments: input.comments.map(({ quote, occurrence, note, stale }) => ({ quote, occurrence, note, stale })),
    },
    pdf: report,
  };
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

/** Clave aislada por conversación y documento para recuperar el trabajo local. */
export function draftStorageKey(channelId: string, pageId: string): string {
  return `omabot.document-draft.v1:${channelId}:${pageId}`;
}

/** Recupera un borrador de la misma página/revisión; datos corruptos se ignoran. */
export function restoreDraft(raw: string | null, page: DraftSource): DocumentDraft {
  if (!raw) return createDraft(page);
  try {
    const value = JSON.parse(raw) as DocumentDraft;
    if (value.pageId !== page.id || value.baseVersion !== page.version || typeof value.markdown !== 'string'
      || !Array.isArray(value.comments) || !Array.isArray(value.history)
      || !Number.isSafeInteger(value.nextId) || !Number.isSafeInteger(value.nextVersionId)) return createDraft(page);
    return value;
  } catch {
    return createDraft(page);
  }
}

/**
 * Cómo se guarda un borrador: el texto actual y la página de partida (la base que recibe el bot), aparte
 * del historial, que se suelta por mitades desde lo más antiguo si no cabe.
 */
export const documentDraftShape: DraftShape<DocumentDraft> = {
  core: (draft) => ({ ...draft, history: draft.history.slice(0, 1) }),
  join: (full, core) => ({ ...core, history: full.history, nextVersionId: Math.max(full.nextVersionId, core.nextVersionId) }),
  heavy: (draft) => `${draft.nextVersionId}:${draft.history.length}`,
  trim: ({ history, ...draft }) => {
    if (history.length <= 2) return null;
    const [first, ...rest] = history;
    return { ...draft, history: [first, ...rest.slice(Math.ceil(rest.length / 2))] };
  },
  valid: (value) => {
    const draft = value as Partial<DocumentDraft>;
    return typeof draft.markdown === 'string' && typeof draft.baseVersion === 'number' && Array.isArray(draft.comments)
      && Array.isArray(draft.history) && Number.isSafeInteger(draft.nextId) && Number.isSafeInteger(draft.nextVersionId);
  },
  base: (draft) => String(draft.baseVersion),
  version: (draft) => draft.baseVersion,
  same: (a, b) => sameState(a, b),
  blank: (draft) => !hasOwnWork(draft),
};

/** Borrador guardado sobre cualquier versión de esta página, o `null` si no es legible. */
export function anyVersionDraft(raw: string | null, page: DraftSource): DocumentDraft | null {
  let version: unknown;
  try { version = (JSON.parse(raw ?? 'null') as DocumentDraft | null)?.baseVersion; } catch { return null; }
  if (typeof version !== 'number') return null;
  const marker = { ...page, version, markdown: '\u0000' };
  const draft = restoreDraft(raw, marker);
  return draft.markdown === marker.markdown ? null : draft;
}

/** Guarda en el historial de `keep` el estado de `other` y las versiones que solo tiene él: elegir uno no pierde el otro. */
export function keepBoth(keep: DocumentDraft, other: DocumentDraft, label: string, at: number = Date.now()): DocumentDraft {
  let id = keep.nextVersionId;
  const extra = other.history.filter((version) => !keep.history.some((mine) => sameState(mine, version))).map((version) => ({ ...version, id: id++ }));
  const last: DraftVersion[] = sameState(keep, other) ? [] : [{ id: id++, label, at, markdown: other.markdown, comments: other.comments, proposal: other.proposal }];
  if (!extra.length && !last.length) return keep;
  const [first, ...rest] = keep.history;
  return { ...keep, history: [first, ...[...extra, ...rest, ...last].slice(-(MAX_DRAFT_VERSIONS - 1))], nextVersionId: id };
}

/** ¿Tiene algo que la persona echaría de menos? Abrir la revisión sin tocar nada no cuenta. */
export function hasOwnWork(draft: DocumentDraft): boolean {
  return draft.comments.length > 0 || !!draft.proposal || !!draft.asks?.length || draft.history.length > 1 || draft.markdown !== draft.history[0]?.markdown;
}

// --- Historial local y vuelta atrás (corte 4) ---

type DraftState = Pick<DraftVersion, 'markdown' | 'comments' | 'proposal'>;
function sameState(draft: DraftState, version: DraftState): boolean {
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
 * pendientes). Guarda el estado actual y la restauración como versiones nuevas.
 */
export function restoreVersion(draft: DocumentDraft, id: number, at: number = Date.now()): DocumentDraft {
  const version = draft.history.find((item) => item.id === id);
  if (!version || sameState(draft, version)) return draft;
  const saved = saveVersion(draft, `Antes de volver a «${version.label}»`, at);
  // Las peticiones no son parte de la versión: siguen a su fragmento o quedan desfasadas.
  const asks = rebaseAsks(draft.asks, version.markdown, changedRange(draft.markdown, version.markdown));
  // Entre dos versiones puede haber cambios en varios sitios: ya no se conocen uno a uno.
  const sentChanges = version.markdown === draft.sentMarkdown ? [] : version.markdown === draft.markdown ? draft.sentChanges : undefined;
  return saveVersion({ ...saved, markdown: version.markdown, comments: version.comments, proposal: version.proposal, asks, sentChanges }, `Restaurada «${version.label}»`, at);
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

/** Reancla un comentario a una selección vigente del Markdown actual. */
export function reanchorComment(draft: DocumentDraft, id: number, start: number, end: number): DocumentDraft {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(draft.markdown.length, Math.max(start, end));
  const quote = draft.markdown.slice(from, to);
  if (!quote.trim()) return draft;
  let found = false;
  const comments = draft.comments.map((comment) => {
    if (comment.id !== id) return comment;
    found = true;
    return { ...comment, quote, start: from, occurrence: occurrenceAt(draft.markdown, quote, from), stale: false };
  });
  return found ? { ...draft, comments } : draft;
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
export function editDraft(draft: DocumentDraft, markdown: string, exact?: { from: number; to: number; insert: string }): DocumentDraft {
  if (markdown === draft.markdown) return draft;
  // El editor sabe dónde se ha escrito. Deducirlo falla con textos repetidos: en «uno uno», escribir otro
  // «uno » al principio es indistinguible de escribirlo al final, y el comentario se iría al que no es.
  const known = exact && draft.markdown.slice(0, exact.from) + exact.insert + draft.markdown.slice(exact.to) === markdown;
  if (known) return applyChange(draft, markdown, { from: exact.from, oldEnd: exact.to, newEnd: exact.from + exact.insert.length });
  const change = changedRange(draft.markdown, markdown);
  return applyChange(draft, markdown, change, widest(draft.markdown, markdown, change));
}

/** El mismo cambio con todos los sitios donde pudo ocurrir: entre líneas iguales no se sabe cuál fue. */
function widest(before: string, after: string, { from, oldEnd, newEnd }: Change): Change {
  const limit = Math.min(before.length, after.length);
  let suffix = before.length - oldEnd;
  while (suffix < limit && before[before.length - 1 - suffix] === after[after.length - 1 - suffix]) suffix += 1;
  return { from: Math.min(from, before.length - suffix, after.length - suffix), oldEnd, newEnd };
}

/** Pasado este número de sitios distintos, deja de anotarse: la propuesta se colocará por su texto. */
const MAX_SENT_CHANGES = 1000;

/** Anota un cambio hecho después del envío, unido al anterior si se tocan (teclear, borrar). */
function noteChange(draft: DocumentDraft, markdown: string, change: Change): Change[] | undefined {
  if (markdown === draft.sentMarkdown) return [];
  const { sentChanges: changes } = draft;
  if (!changes) return undefined;
  const last = changes.at(-1);
  if (!last || change.from > last.newEnd || change.oldEnd < last.from) return changes.length < MAX_SENT_CHANGES ? [...changes, change] : undefined;
  const joined = {
    from: Math.min(last.from, change.from),
    oldEnd: last.oldEnd + Math.max(0, change.oldEnd - last.newEnd),
    newEnd: Math.max(last.newEnd, change.oldEnd) + change.newEnd - change.oldEnd,
  };
  return [...changes.slice(0, -1), ...(joined.from === joined.oldEnd && joined.from === joined.newEnd ? [] : [joined])];
}

/** Aplica un cambio conocido: mueve o desfasa comentarios y cambios pendientes de la propuesta. */
function applyChange(draft: DocumentDraft, markdown: string, change: Change, noted = change): DocumentDraft {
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
  const next: DocumentDraft = { ...draft, markdown, comments, proposal, asks: rebaseAsks(draft.asks, markdown, change) };
  return draft.sentMarkdown === null ? next : { ...next, sentChanges: noteChange(draft, markdown, noted) };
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

/** Sigue el fragmento de cada petición; si se edita o se roza, su respuesta ya no encaja. */
function rebaseAsks(asks: ChangeAsk[] | undefined, markdown: string, { from, oldEnd, newEnd }: Change): ChangeAsk[] | undefined {
  return asks?.map((ask) => {
    if (ask.stale) return ask;
    const start = oldEnd < ask.start ? ask.start + newEnd - oldEnd : from > ask.start + ask.quote.length ? ask.start : -1;
    return start >= 0 && markdown.slice(start, start + ask.quote.length) === ask.quote ? { ...ask, start } : { ...ask, stale: true };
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

/** Cambios de `before` a `after` sin contar los saltos de Windows: lo nuevo llega con los de `before`. */
function diffKeepingBreaks(before: string, after: string): { start: number; removed: string; inserted: string }[] {
  if (!before.includes('\r\n')) return diffLines(before, before.includes('\r') ? after : after.replace(/\r\n/g, '\n'));
  /** Una posición del texto con saltos simples, en el original. */
  const breaks: number[] = [];
  for (let at = before.indexOf('\r\n'); at >= 0; at = before.indexOf('\r\n', at + 2)) breaks.push(at - breaks.length);
  let passed = 0;
  const back = (at: number) => { while (passed < breaks.length && breaks[passed] < at) passed += 1; return at + passed; };
  return diffLines(before.replace(/\r\n/g, '\n'), after.replace(/\r\n/g, '\n')).map(({ start, removed, inserted }) => {
    const from = back(start);
    return { start: from, removed: before.slice(from, back(start + removed.length)), inserted: inserted.replace(/\n/g, '\r\n') };
  });
}

/** Sigue un cambio de la propuesta por lo que la persona ha editado desde el envío. */
function followHunk(hunk: ProposalHunk, draft: DocumentDraft, base: string): ProposalHunk {
  const conflict = { ...hunk, status: 'conflict' as const };
  let { start } = hunk;
  if (draft.sentChanges) {
    for (const { from, oldEnd, newEnd } of draft.sentChanges) {
      if (oldEnd < start) start += newEnd - oldEnd;
      else if (from <= start + hunk.removed.length) return conflict;
    }
  } else {
    // No se sabe qué se editó: solo vale si su línea, con las de los lados, es única antes y ahora.
    const before = start ? base.lastIndexOf('\n', start - 2) + 1 : 0;
    const end = start + hunk.removed.length;
    const next = base.indexOf('\n', end);
    const around = base.slice(before, next < 0 ? base.length : next + 1);
    const at = draft.markdown.indexOf(around);
    if (!around.trim() || at < 0 || base.indexOf(around) !== base.lastIndexOf(around) || at !== draft.markdown.lastIndexOf(around)) return conflict;
    start = at + start - before;
  }
  return draft.markdown.slice(start, start + hunk.removed.length) === hunk.removed ? { ...hunk, start } : conflict;
}

/**
 * Prepara la propuesta del bot como cambios marcados. Se compara con el texto que vio el
 * bot (el último enviado al chat o, si no se ha enviado, el borrador actual). Si la persona
 * ha editado después, los cambios que tocan esas ediciones quedan en conflicto.
 */
export function loadProposal(draft: DocumentDraft, proposed: string): DocumentDraft {
  const base = draft.sentMarkdown ?? draft.markdown;
  let id = 0;
  let hunks: ProposalHunk[] = diffKeepingBreaks(base, proposed).map((hunk) => ({
    id: ++id, ...hunk, proposed: hunk.inserted, status: 'pending',
  }));
  const stale = base !== draft.markdown;
  if (stale) hunks = hunks.map((hunk) => followHunk(hunk, draft, base));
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
  // El campo donde se retoca entrega saltos simples: se guardan como los del documento.
  const inserted = draft.markdown.includes('\r\n') ? text.replace(/\r?\n/g, '\r\n') : text;
  return setHunk(draft, id, (hunk) => (hunk.status === 'pending' ? { ...hunk, inserted } : hunk));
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

/** Apunta una petición sobre [start, end) para poder traer luego su respuesta. */
export function addAsk(draft: DocumentDraft, ask: { code: string; start: number; end: number; request: string }): DocumentDraft {
  const quote = draft.markdown.slice(ask.start, ask.end);
  if (!quote.trim()) return draft;
  return { ...draft, asks: [...(draft.asks ?? []), { code: ask.code, start: ask.start, quote, request: ask.request.trim(), stale: false }] };
}

export function removeAsk(draft: DocumentDraft, code: string): DocumentDraft {
  return { ...draft, asks: draft.asks?.filter((ask) => ask.code !== code) };
}

export type AskOutcome = 'loaded' | 'same' | 'stale' | 'overlap';

/**
 * Convierte la respuesta a una petición en cambios por decidir sobre su fragmento, junto a los que
 * ya hubiera. No aplica nada: si el fragmento cambió después de pedirlo, entra en conflicto; si allí
 * hay otro cambio pendiente, espera a que se decida.
 */
export function loadAskReply(draft: DocumentDraft, code: string, reply: string): { draft: DocumentDraft; outcome: AskOutcome; first?: number } {
  const ask = draft.asks?.find((item) => item.code === code);
  if (!ask) return { draft, outcome: 'same' };
  // El bloque trae su propio salto final y los espacios de los lados no se pidieron: valen los de aquí.
  const [lead, tail] = [ask.quote.match(/^\s*/)![0], ask.quote.match(/\s*$/)![0]];
  const proposed = lead + reply.replace(/\r\n/g, '\n').replace(/\n/g, ask.quote.includes('\r\n') ? '\r\n' : '\n').trim() + tail;
  const known = draft.proposal?.hunks ?? [];
  const end = ask.start + ask.quote.length;
  const stale = ask.stale || draft.markdown.slice(ask.start, end) !== ask.quote;
  if (!stale && known.some((hunk) => hunk.status === 'pending' && hunk.start <= end && hunk.start + hunk.removed.length >= ask.start)) {
    return { draft, outcome: 'overlap' };
  }
  const rest = removeAsk(draft, code);
  if (proposed === ask.quote) return { draft: rest, outcome: 'same' };
  let id = known.reduce((max, hunk) => Math.max(max, hunk.id), 0);
  const first = id + 1;
  // Desfasada, se enseña entera para poder leerla; al día, cambio a cambio.
  const parts = stale ? [{ start: 0, removed: ask.quote, inserted: proposed }] : diffKeepingBreaks(ask.quote, proposed);
  const hunks = parts.map((part): ProposalHunk => ({
    id: ++id, ...part, start: ask.start + part.start, proposed: part.inserted, status: stale ? 'conflict' : 'pending',
  }));
  return {
    draft: { ...rest, proposal: { stale: draft.proposal?.stale ?? false, hunks: [...known, ...hunks] } },
    outcome: stale ? 'stale' : 'loaded', first,
  };
}

/** Anota el Markdown que acaba de enviarse al chat: la base de la próxima propuesta. */
export function markSent(draft: DocumentDraft, markdown: string): DocumentDraft {
  return { ...draft, sentMarkdown: markdown, sentChanges: markdown === draft.markdown ? [] : undefined };
}

/**
 * Texto propuesto dentro de una respuesta del bot: el primer bloque ```markdown (o ```md)
 * si lo hay; si no, la respuesta entera.
 */
export function extractProposal(text: string): string {
  const open = /^(`{3,}|~{3,})[ \t]*(?:markdown|md)[ \t]*\n/im.exec(text);
  if (!open) {
    const json = /^```json[ \t]*\n([\s\S]*?)\n```/im.exec(text)?.[1] ?? text.trim();
    if (json) {
      try {
        const payload = JSON.parse(json) as { format?: string; version?: number; edited_text?: unknown };
        if (payload.format === 'omabot.document-review' && (payload.version === 1 || payload.version === 2)
          && typeof payload.edited_text === 'string') return payload.edited_text;
      } catch {
        // Una respuesta que no sea JSON de revisión se trata como Markdown libre.
      }
    }
    return text;
  }
  const fence = open[1];
  const body = text.slice(open.index + open[0].length);
  const close = new RegExp(`^${fence[0] === '`' ? '`' : '~'}{${fence.length},}[ \\t]*$`, 'm').exec(body);
  return close ? body.slice(0, close.index) : body;
}

/**
 * Fragmento dentro de la respuesta a una petición: su primer bloque de código, sea ```markdown o sin
 * lenguaje. `loose`: no traía bloque y es la respuesta entera. `more`: detrás queda texto u otro bloque,
 * que puede ser charla o el resto del fragmento si llevaba código dentro.
 */
export function extractFragment(text: string): { text: string; loose: boolean; more: boolean } {
  const open = /^(`{3,}|~{3,})[ \t]*(?:markdown|md)[ \t]*\r?\n/im.exec(text) ?? /^(`{3,}|~{3,})[ \t]*[\w-]*[ \t]*\r?\n/m.exec(text);
  if (!open) return { text, loose: true, more: false };
  const body = text.slice(open.index + open[0].length);
  const close = new RegExp(`^${open[1][0]}{${open[1].length},}[ \\t]*\\r?$`, 'm').exec(body);
  const rest = close ? body.slice(close.index + close[0].length) : '';
  return { text: close ? body.slice(0, close.index) : body, loose: false, more: !close || !!rest.trim() || /^(`{3,}|~{3,})/m.test(text.slice(0, open.index)) };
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
  author: { kind: string; bot_id?: string };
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

/** Mensaje del chat con lo que lo une a otro: el daemon anota a qué mensaje contesta cada respuesta. */
export interface LinkedReply extends ChatReply { in_reply_to?: string }

/**
 * Lo que el bot contestó al mensaje `id` de la persona. Si estaba ocupado, omabotd junta los mensajes
 * que esperaban en un solo turno y enlaza la respuesta únicamente al último (`run_queued`): entonces
 * quedan seguidos en el historial y la respuesta va detrás. `shared` avisa de que es de varios. Con
 * cualquier otra cosa en medio, la respuesta es de otro mensaje y no se toma.
 */
export function replyToMessage<T extends LinkedReply>(messages: T[], id: string, bot?: string): AskAnswer<T> | null {
  const [found] = repliesTo(messages, id, bot);
  return found ?? null;
}

/** Todas las respuestas de bots a un mensaje; en un grupo pueden ser varias. Con `bot`, solo las suyas. */
function repliesTo<T extends LinkedReply>(messages: T[], id: string, bot?: string): AskAnswer<T>[] {
  const answers = (to: string, shared: boolean) => messages.filter((message) => message.author.kind === 'bot' && message.in_reply_to === to
    && message.text.trim() && (!bot || message.author.bot_id === bot)).map((reply) => ({ reply, shared, addressed: !!bot }));
  const direct = answers(id, false);
  if (direct.length) return direct;
  // Tuvo turno propio, aunque acabara sin texto o con un aviso de fallo: no se juntó con otros.
  if (messages.some((message) => message.in_reply_to === id && message.author.kind !== 'human')) return [];
  for (let at = messages.findIndex((message) => message.id === id) + 1; at > 0 && messages[at]?.author.kind === 'human'; at++) {
    const found = answers(messages[at].id, true);
    if (found.length) return found;
  }
  return [];
}

/** ¿Es el mensaje de la petición, y no otro que la cita? Lo citado va en líneas que empiezan por `>`. */
const carriesAsk = (text: string, code: string) => text.split('\n').some((line) => !/^\s*>/.test(line) && line.includes(`Referencia ${code}`));

/** `addressed`: se sabe a qué bot se pidió. */
export interface AskAnswer<T> { reply: T; shared: boolean; addressed: boolean }

/**
 * Las respuestas a la petición `code`: las de bots a los mensajes de la persona que la llevan (puede
 * haberla enviado dos veces, o contestar varios en un grupo), de la más nueva a la más antigua. Con
 * `botOf`, solo las del bot al que se pidió en ese mensaje. Nunca se toma otro mensaje por ser posterior o por citarla.
 */
export function replyForAsk<T extends LinkedReply>(messages: T[], code: string, botOf: (text: string) => string | undefined = () => undefined): { state: 'unsent' | 'waiting' } | { state: 'ready'; answers: AskAnswer<T>[] } {
  const sent = messages.filter((message) => message.author.kind === 'human' && carriesAsk(message.text, code));
  if (!sent.length) return { state: 'unsent' };
  const answers = sent.reverse().flatMap(({ id, text }) => repliesTo(messages, id, botOf(text)));
  return answers.length ? { state: 'ready', answers } : { state: 'waiting' };
}

/** Límite de texto de un mensaje en bytes UTF-8; el mismo que `MAX_MESSAGE_TEXT` de omabot-proto. */
export const MAX_MESSAGE_TEXT = 256 * 1024;

/** Lo que identifica la página revisada en el mensaje. */
export interface ReviewContext {
  channelId: string;
  pageTitle: string;
}

/** Contenido versionado de una revisión que se envía en un único mensaje de chat. */
export interface ReviewPayload {
  format: 'omabot.document-review';
  /** v2 usa JSON plano; el extractor conserva compatibilidad con las respuestas v1 cercadas. */
  version: 2;
  response_instruction: string;
  channel_id: string;
  document_id: string;
  page: { id: string; title: string; base_version: number };
  base_text: string;
  edited_text: string;
  unified_diff: string;
  comments: DraftComment[];
}

function lineCount(text: string): number {
  if (!text) return 0;
  return (text.match(/\n/g)?.length ?? 0) + (text.endsWith('\n') ? 0 : 1);
}

function lineAt(text: string, offset: number): number {
  return (text.slice(0, offset).match(/\n/g)?.length ?? 0) + 1;
}

function patchLines(prefix: string, text: string): string {
  const lines = text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  return lines.map((line, index) => {
    const patchLine = `${prefix}${line}`;
    return index === lines.length - 1 && !line.endsWith('\n')
      ? `${patchLine}\n\\ No newline at end of file\n`
      : patchLine;
  }).join('');
}

/** Unified diff compacto con cabeceras de línea y sin contexto adicional. */
function unifiedDiff(before: string, after: string): string {
  const hunks = diffLines(before, after);
  if (!hunks.length) return '';
  const patches = hunks.map((hunk) => {
    const oldLines = lineCount(hunk.removed);
    const newLines = lineCount(hunk.inserted);
    const oldStart = oldLines ? lineAt(before, hunk.start) : lineAt(before, hunk.start) - 1;
    const afterStart = hunk.start + hunks
      .filter((previous) => previous.start < hunk.start)
      .reduce((delta, previous) => delta + previous.inserted.length - previous.removed.length, 0);
    const newStart = newLines ? lineAt(after, Math.max(0, afterStart)) : lineAt(after, Math.max(0, afterStart)) - 1;
    const patch = `@@ -${oldStart},${oldLines} +${newStart},${newLines} @@\n`
      + patchLines('-', hunk.removed)
      + patchLines('+', hunk.inserted);
    return patch;
  });
  return `--- base_text\n+++ edited_text\n${patches.join('')}`;
}

/** Construye el contrato versionado que recibe el bot como un único mensaje de chat. */
export function reviewPayload(draft: DocumentDraft, context: ReviewContext): ReviewPayload {
  const base = draft.history[0]?.markdown ?? draft.markdown;
  return {
    format: 'omabot.document-review',
    version: 2,
    response_instruction: 'Propón una versión completa en un único bloque Markdown; no modifiques la página publicada.',
    channel_id: context.channelId,
    document_id: draft.pageId,
    page: { id: draft.pageId, title: context.pageTitle, base_version: draft.baseVersion },
    base_text: base,
    edited_text: draft.markdown,
    unified_diff: unifiedDiff(base, draft.markdown),
    comments: draft.comments,
  };
}

/** Envía solo el envelope JSON versionado; empieza por `{` y no se interpreta como una orden. */
export function reviewMessage(draft: DocumentDraft, context: ReviewContext): string {
  return `${JSON.stringify(reviewPayload(draft, context), null, 2)}\n`;
}

/**
 * Petición sobre un fragmento, para dejarla escrita en el chat. A diferencia de la revisión, la lee
 * y la envía la persona, así que va en palabras: el documento, el fragmento citado y lo que se pide.
 */
export function changeRequest(context: { pageTitle: string; baseVersion: number; code: string }, fragment: string, request: string): string {
  const quoted = fragment.trim().split(/\r?\n/).map((line) => `> ${line}`.trimEnd()).join('\n');
  return `Sobre el documento «${context.pageTitle}» (versión ${context.baseVersion}), cambia este fragmento de mi borrador:\n\n${quoted}\n\n`
    + `Qué quiero: ${request.trim()}\n\nRespóndeme con el fragmento entero ya reescrito en un único bloque \`\`\`markdown (con más comillas si dentro hay código); no modifiques la página publicada.\n\n`
    + `(Referencia ${context.code}: déjala para poder traer la respuesta al documento.)`;
}

/** Error comprensible si el mensaje no cabe; `null` si se puede enviar. */
export function reviewTooLarge(text: string, payloadBytes?: number): string | null {
  const bytes = Math.max(new TextEncoder().encode(text).length, payloadBytes ?? 0);
  if (bytes <= MAX_MESSAGE_TEXT) return null;
  const kib = (n: number) => Math.ceil(n / 1024);
  return `La revisión ocupa ${kib(bytes)} KiB y el chat admite como máximo ${kib(MAX_MESSAGE_TEXT)} KiB. `
    + 'Acorta el texto o los comentarios y vuelve a intentarlo; no se ha enviado nada.';
}

/** Bytes UTF-8 del envelope JSON exacto que se enviará, con sus claves, formato y escapes. */
export function reviewPayloadBytes(draft: DocumentDraft, context: ReviewContext): number {
  return new TextEncoder().encode(reviewMessage(draft, context)).length;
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
export function createReviewSender<T>(send: ReviewSend<T>, channel: string, newId: () => string) {
  let inFlight: Promise<ReviewSendResult<T>> | null = null;
  let lastTry: { channel: string; text: string; id: string } | null = null;

  async function run(text: string): Promise<ReviewSendResult<T>> {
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
    send(text: string, payloadBytes?: number): Promise<ReviewSendResult<T>> {
      if (!inFlight) {
        const tooLarge = reviewTooLarge(text, payloadBytes);
        inFlight = (tooLarge
          ? Promise.resolve({ ok: false as const, error: tooLarge })
          : run(text)).finally(() => (inFlight = null));
      }
      return inFlight;
    },
  };
}
