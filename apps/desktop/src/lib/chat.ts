// Conversación (#379, #381, #382, #384), sin interfaz: citas, borradores por chat, envíos
// pendientes, reacciones y chats pospuestos. Pruebas en tests/chat.test.ts.

import type { ChannelSnooze, FormValues, Question, QuestionForm } from './types';

// ── Historial en vivo (#85) ──

interface ChatEntry {
  id: string;
  streaming: boolean;
}

/** Los fragmentos no se guardan ni se reenvían. La siguiente sesión trae el resultado
 * completo si el turno llegó a terminar, por historial o por `message_done`. */
export function settledChat<T extends ChatEntry>(lines: T[]): T[] {
  return lines.filter((line) => !line.streaming);
}

/** El historial manda para cada id, sin perder los mensajes llegados durante la consulta. */
export function mergeChatHistory<T extends ChatEntry>(history: T[], live: T[], before: Set<string>): T[] {
  const seen = new Set(history.map((line) => line.id));
  const merged = [...history];
  for (const line of live) {
    if (seen.has(line.id) || (!line.streaming && before.has(line.id))) continue;
    seen.add(line.id);
    merged.push(line);
  }
  return merged;
}

/** Avisos generados por acciones de Chat, separados por conversación. */
export type ConversationNotices = Record<string, string>;

export function withConversationNotice(
  notices: ConversationNotices,
  channelId: string | undefined,
  message: string | null,
): ConversationNotices {
  const key = channelId ?? '';
  const next = { ...notices };
  if (message) next[key] = message;
  else delete next[key];
  return next;
}

// ── Citas y respuestas (#382) ──

/** Pasaje citado como bloque Markdown (`> …`), con quién lo escribió en la última línea. */
export function quoteBlock(passage: string, author?: string): string {
  const lines = passage
    .replace(/\r\n?/g, '\n')
    .trim()
    .split('\n')
    .map((l) => (l.trim() ? `> ${l.trimEnd()}` : '>'));
  if (!lines.length || (lines.length === 1 && lines[0] === '>')) return '';
  if (author) lines.push(`> — ${author}`);
  return lines.join('\n');
}

/** El compositor con una cita más: va al final, separada por una línea en blanco, y deja
 * el cursor listo para escribir debajo. */
export function insertQuote(text: string, passage: string, author?: string): string {
  const block = quoteBlock(passage, author);
  if (!block) return text;
  const before = text.replace(/\s+$/, '');
  return `${before ? `${before}\n\n` : ''}${block}\n\n`;
}

/** Trozo de un mensaje: cita (`> …`, sin los `>`) o texto normal. */
export interface Segment {
  quote: boolean;
  text: string;
}

/** Parte un mensaje en citas y texto, para pintar las citas aparte. */
export function segments(text: string): Segment[] {
  const out: Segment[] = [];
  // Los datos que omabotd delimita dentro de un encargo (`<<<DATOS … DATOS>>>`) se leen como cita.
  const plain = text.replace(/\r\n?/g, '\n').replace(/^<<<DATOS\n([\s\S]*?)\nDATOS>>>$/gm, (_, body: string) => body.replace(/^/gm, '> '));
  for (const line of plain.split('\n')) {
    const m = /^\s*>\s?(.*)$/.exec(line);
    const quote = !!m;
    const body = m ? m[1] : line;
    const last = out[out.length - 1];
    if (last && last.quote === quote) last.text += `\n${body}`;
    else out.push({ quote, text: body });
  }
  return out
    .map((s) => ({ ...s, text: s.quote ? s.text.trim() : s.text.replace(/^\n+|\n+$/g, '') }))
    .filter((s) => s.text !== '');
}

/** Extracto de una línea para la tira «Respondiendo a…». */
export function excerpt(text: string, max = 90): string {
  const flat = text.replace(/\s+/g, ' ').trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

// ── Borradores por chat (#384) ──

/** Clave de `localStorage` con los borradores del compositor de cada chat. */
export const DRAFTS_KEY = 'omabot.borradores';
/** Clave de `localStorage` con los envíos que no llegaron a omabotd. */
export const OUTBOX_KEY = 'omabot.pendientes';
export const COMPOSER_KEY = 'omabot.compositor';
/** Borradores que se guardan como mucho (los más recientes) y cuánto duran. */
export const MAX_DRAFTS = 100;
export const DRAFT_TTL_MS = 30 * 24 * 3600 * 1000;

/** Lo que se estaba escribiendo en un chat. */
export interface ComposerDraft {
  text: string;
  /** Mensaje al que responde. */
  replyTo?: string;
  updated_at_ms: number;
}

/** Lo mínimo de `Storage` (así se prueba sin navegador). */
export interface KeyValue {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

function readJson<T>(kv: KeyValue | undefined, key: string, fallback: T): T {
  try {
    const raw = kv?.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function writeJson(kv: KeyValue | undefined, key: string, value: unknown, empty: boolean) {
  if (!kv) return false;
  try {
    if (empty) kv.removeItem(key);
    else kv.setItem(key, JSON.stringify(value));
    return true;
  } catch {
    // Sin almacenamiento (o lleno): el borrador vive hasta cerrar la app.
    return false;
  }
}

/** Borradores guardados, sin los caducados. */
export function loadDrafts(kv: KeyValue | undefined, now: number): Record<string, ComposerDraft> {
  const all = readComposer(kv).drafts ?? {};
  const out: Record<string, ComposerDraft> = {};
  for (const [id, d] of Object.entries(all)) {
    if (d && typeof d.text === 'string' && now - (d.updated_at_ms ?? 0) < DRAFT_TTL_MS) out[id] = d;
  }
  return out;
}

/** Los borradores con el de `channelId` cambiado (o quitado si está vacío), recortados a los
 * [`MAX_DRAFTS`] más recientes. */
export function withDraft(
  drafts: Record<string, ComposerDraft>,
  channelId: string,
  text: string,
  replyTo: string | undefined,
  now: number,
): Record<string, ComposerDraft> {
  const next = { ...drafts };
  if (!text.trim() && !replyTo) delete next[channelId];
  else next[channelId] = { text, replyTo, updated_at_ms: now };
  const ids = Object.keys(next);
  if (ids.length > MAX_DRAFTS) {
    ids
      .sort((a, b) => next[b].updated_at_ms - next[a].updated_at_ms)
      .slice(MAX_DRAFTS)
      .forEach((id) => delete next[id]);
  }
  return next;
}

export function saveDrafts(kv: KeyValue | undefined, drafts: Record<string, ComposerDraft>) {
  return writeJson(kv, DRAFTS_KEY, drafts, Object.keys(drafts).length === 0);
}

// ── Envíos pendientes (#384) ──

/** Un mensaje que aún no ha confirmado omabotd: se está mandando o falló. */
export interface PendingSend {
  /** Se reutiliza al repetir. omabotd solo deduplica mientras conserve el recibo. */
  client_id: string;
  channel_id: string;
  text: string;
  reply_to?: string;
  mode: 'queue' | 'steer' | 'interrupt';
  /** Esfuerzo de razonamiento solo para este mensaje (#370). */
  effort?: string;
  attachments: string[];
  created_at_ms: number;
  status: 'sending' | 'unsent' | 'uncertain';
  error?: string;
}

/** Id de envío nuevo (letras, cifras y guiones, como pide omabotd). */
export function newClientId(rand: () => number = Math.random, now = Date.now()): string {
  const r = Math.floor(rand() * 2 ** 48)
    .toString(36)
    .padStart(10, '0');
  return `c-${now.toString(36)}-${r}`;
}

/** Solo «unsent» prueba que no salió. «failed» de versiones anteriores también podía
 * significar pérdida del acuse. Sin client_id en el historial, el texto no identifica el envío. */
export function loadOutbox(kv: KeyValue | undefined): PendingSend[] {
  const saved = readComposer(kv).outbox;
  if (!Array.isArray(saved)) return [];
  return saved
    .filter((p) => p && typeof p.client_id === 'string' && typeof p.text === 'string')
    .map((p) => p.status === 'unsent' || p.status === 'uncertain' ? p : { ...p, status: 'uncertain' });
}

export function saveOutbox(kv: KeyValue | undefined, outbox: PendingSend[]) {
  return writeJson(kv, OUTBOX_KEY, outbox, outbox.length === 0);
}

function readComposer(kv: KeyValue | undefined) {
  return readJson<{ drafts: Record<string, ComposerDraft>; outbox: PendingSend[] } | null>(kv, COMPOSER_KEY, null) ?? {
    drafts: readJson<Record<string, ComposerDraft>>(kv, DRAFTS_KEY, {}),
    outbox: readJson<PendingSend[]>(kv, OUTBOX_KEY, []),
  };
}

/** Un solo registro para que un traslado nunca deje un borrador y un envío a la vez. */
export function saveComposer(kv: KeyValue | undefined, drafts: Record<string, ComposerDraft>, outbox: PendingSend[]) {
  if (!writeJson(kv, COMPOSER_KEY, { drafts, outbox }, false)) return false;
  // El nuevo registro prevalece incluso si la app cierra antes de limpiar las claves antiguas.
  for (const key of [DRAFTS_KEY, OUTBOX_KEY]) {
    try { if (kv?.getItem(key) !== null) kv?.removeItem(key); } catch { /* Migración ya confirmada. */ }
  }
  return true;
}

// ── Reacciones (#379) ──

export const REACTION_YES = '👍';
export const REACTION_NO = '👎';
/** Las que ofrece el selector rápido. */
export const QUICK_REACTIONS = ['👍', '👎', '❤️', '🎉', '😂', '👀', '✅'];

function fold(s: string): string {
  return s
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase()
    .replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, '');
}

/** La opción con la que 👍/👎 responde una pregunta, o `null` si no la responde. Igual que
 * `omabot_proto::reaction_answer`: solo preguntas pendientes de sí o no para la persona,
 * nunca aprobaciones, secretos, formularios (#380) ni las que admiten «permitir para esta sesión». */
export function reactionAnswer(q: Question, emoji: string): string | null {
  if (emoji !== REACTION_YES && emoji !== REACTION_NO) return null;
  if (q.state !== 'pending' || q.secret || q.form || q.approval || q.explain || q.grantable || q.audience) return null;
  const opts = q.options ?? [];
  if (opts.length !== 2) return null;
  const yes = opts.find((o) => ['si', 'yes'].includes(fold(o)));
  const no = opts.find((o) => fold(o) === 'no');
  if (!yes || !no) return null;
  return emoji === REACTION_YES ? yes : no;
}

// ── Posponer y archivar (#381) ──

/** Opción del menú «Posponer». `until`: `null` = hasta que un bot te necesite. */
export interface SnoozeOption {
  label: string;
  until: number | null;
  archive?: boolean;
}

/** Opciones de posponer a partir de `now`: una hora, tres, mañana a las 9, hasta que te
 * necesite y archivar. */
export function snoozeOptions(now: Date): SnoozeOption[] {
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  tomorrow.setHours(9, 0, 0, 0);
  const h = 3600 * 1000;
  return [
    { label: '1 hora', until: now.getTime() + h },
    { label: '3 horas', until: now.getTime() + 3 * h },
    { label: 'Mañana a las 9:00', until: tomorrow.getTime() },
    { label: 'Hasta que me necesite', until: null },
    { label: 'Archivar', until: null, archive: true },
  ];
}

function hhmm(d: Date): string {
  return `${d.getHours()}:${String(d.getMinutes()).padStart(2, '0')}`;
}

/** Cómo está un chat pospuesto, para personas. */
export function snoozeLabel(s: ChannelSnooze, now: Date): string {
  if (s.kind === 'archived') return 'Archivado · vuelve si un bot te necesita';
  if (s.until_ms == null) return 'Pospuesto hasta que un bot te necesite';
  const until = new Date(s.until_ms);
  const sameDay = until.toDateString() === now.toDateString();
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  const when = sameDay
    ? `hoy a las ${hhmm(until)}`
    : until.toDateString() === tomorrow.toDateString()
      ? `mañana a las ${hhmm(until)}`
      : `el ${until.getDate()}/${until.getMonth() + 1} a las ${hhmm(until)}`;
  return `Pospuesto hasta ${when} (o antes, si un bot te necesita)`;
}

/** Los chats que siguen fuera de la lista ahora (sin los que ya cumplieron su hora). */
export function activeSnoozes(snoozes: ChannelSnooze[], now: number): ChannelSnooze[] {
  return snoozes.filter((s) => s.kind === 'archived' || s.until_ms == null || s.until_ms > now);
}

/** Cuándo hay que volver a mirar la bandeja: la próxima hora de un chat pospuesto. */
export function nextWake(snoozes: ChannelSnooze[], now: number): number | null {
  const times = snoozes.map((s) => s.until_ms).filter((u): u is number => u != null && u > now);
  return times.length ? Math.min(...times) : null;
}

/** Principio del aviso del daemon que separa una conversación nueva (#378); igual que
 * `omabot_proto::NEW_CONVERSATION_MARK`. */
export const NEW_CONVERSATION_MARK = '── Nueva conversación ──';

/** ¿Es este aviso del daemon el separador de una conversación nueva? */
export function isConversationSeparator(m: { system?: boolean; text: string }): boolean {
  return !!m.system && m.text.startsWith(NEW_CONVERSATION_MARK);
}

/** Avisos persistentes de compactación (#221). Los mensajes humanos no pueden imitarlos. */
export function compactionNotice(m: { system?: boolean; text: string }) {
  if (!m.system) return null;
  const [mark, botId, label, ...rest] = m.text.split('\n');
  if (!botId || !label) return null;
  if (mark === '── Contexto compactado ──' && rest.length) {
    return { kind: 'compacted' as const, botId, label, summary: rest.join('\n') };
  }
  if (mark === '── Compactación deshecha ──') {
    return { kind: 'undone' as const, botId, label };
  }
  return null;
}

/** Valores iniciales de un formulario (#380): los valores por defecto de cada campo. */
export function formInitial(form: QuestionForm): FormValues {
  const out: FormValues = {};
  for (const f of form.fields) out[f.id] = [...(f.default ?? [])];
  return out;
}

/** Valores limpios para `answer_form`: sin espacios sobrantes ni vacíos. */
export function formClean(values: FormValues): FormValues {
  const out: FormValues = {};
  for (const [k, v] of Object.entries(values)) out[k] = v.map((x) => x.trim()).filter((x) => x !== '');
  return out;
}

/** Etiquetas de los campos obligatorios que siguen vacíos (lo que impide responder). */
export function formMissing(form: QuestionForm, values: FormValues): string[] {
  const clean = formClean(values);
  return form.fields.filter((f) => !f.optional && !(clean[f.id] ?? []).length).map((f) => f.label);
}

/** Marca o desmarca `option` en un campo de varias. */
export function toggleOption(current: string[], option: string): string[] {
  return current.includes(option) ? current.filter((x) => x !== option) : [...current, option];
}


/**
 * Aviso automático del daemon partido para la interfaz: la primera línea siempre a la vista y
 * el resto (informe del bot, siguiente paso, JSON…) plegado. Las marcas `<<<DATOS … DATOS>>>`
 * protegen el prompt del Coordinador y a la persona no le dicen nada: se quitan aquí.
 */
export function systemNotice(text: string): { head: string; body: string } {
  const clean = text
    .replace(/<<<DATOS[^\n]*\n?/g, '')
    .replace(/\n?DATOS>>>/g, '')
    .trim();
  const cut = clean.search(/\n\s*\n/);
  if (cut < 0) {
    const nl = clean.indexOf('\n');
    if (nl < 0) return { head: clean, body: '' };
    return { head: clean.slice(0, nl).trim(), body: clean.slice(nl + 1).trim() };
  }
  return { head: clean.slice(0, cut).trim(), body: clean.slice(cut).trim() };
}

/** Marca con la que omabotd separa su explicación de lo que dijo el motor. */
const ORIGINAL = 'Mensaje original: ';

/** Un fallo en dos partes: qué ha pasado y qué hacer, y lo que dijo el motor. Sin explicación, va todo a la vista. */
export function failureParts(text: string): { what: string; original: string } {
  const at = text.indexOf(`\n\n${ORIGINAL}`);
  return at < 0 ? { what: text, original: '' } : { what: text.slice(0, at), original: text.slice(at + 2 + ORIGINAL.length) };
}

/** El motivo de un aviso de turno sin respuesta, sin su encabezado. */
export function failureReason(notice: string): string {
  return notice.replace(/^El turno de [^\n]*? terminó sin respuesta: /, '');
}

/**
 * El adjunto de la conversación al que se refiere `path`, si el bot lo nombra (`contrato.pdf`) o da la
 * ruta de la copia que recibió (`…/<id>/contrato.pdf`). Con dos del mismo nombre, `several`.
 */
export function attachmentNamed(
  messages: readonly { attachments?: readonly { id: string; name: string }[] }[], path: string,
): { id: string } | 'several' | undefined {
  const all = new Map(messages.flatMap((m) => m.attachments ?? []).map((a) => [a.id, a]));
  const parts = path.replace(/^\.\//, '').split('/');
  const name = parts.pop();
  const folder = parts.pop();
  if (folder !== undefined) {
    const exact = all.get(folder);
    return exact?.name === name ? { id: exact!.id } : undefined;
  }
  const found = [...all.values()].filter((a) => a.name === name);
  return found.length > 1 ? 'several' : found[0] && { id: found[0].id };
}

/**
 * Abre el archivo que nombra un bot: el suyo y, si no lo tiene, el adjunto de la conversación con ese
 * nombre. Devuelve por qué no se ha podido, como clave y datos del texto, o `null`.
 */
export async function openNamedFile(
  path: string, messages: Parameters<typeof attachmentNamed>[0],
  open: { own: () => Promise<unknown>; attachment: (id: string) => Promise<unknown> },
): Promise<{ key: string; params: Record<string, string> } | null> {
  const name = path.split('/').pop() || path;
  const failed = (error: unknown) => ({ key: 'attachment.refused', params: { name, reason: String(error instanceof Error ? error.message : error).replace(/\.$/, '') } });
  try {
    await open.own();
    return null;
  } catch (error) {
    // Cualquier otro fallo (no hay visor, es un programa…) ya dice qué pasa.
    if (!/no se encuentra el fichero|ruta no permitida/.test(String(error))) return failed(error);
  }
  const match = attachmentNamed(messages, path);
  if (match === 'several') return { key: 'attachment.several', params: { name } };
  if (!match) return { key: 'attachment.missing', params: { name } };
  try {
    await open.attachment(match.id);
    return null;
  } catch (error) {
    return failed(error);
  }
}

const pad = (n: number) => String(n).padStart(2, '0');
const MONTHS = ['ene', 'feb', 'mar', 'abr', 'may', 'jun', 'jul', 'ago', 'sep', 'oct', 'nov', 'dic'];

/**
 * Hora de un mensaje para el pie: «14:32» si es de hoy, «ayer 14:32», «9 dic 14:32» este año
 * y «9 dic 2025 14:32» si es de otro. En la hora local del equipo.
 */
export function messageTime(ms: number, now = Date.now()): string {
  const d = new Date(ms);
  const today = new Date(now);
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(today) - day(d)) / 86_400_000);
  if (diff === 0) return hm;
  if (diff === 1) return `ayer ${hm}`;
  const date = `${d.getDate()} ${MONTHS[d.getMonth()]}`;
  return d.getFullYear() === today.getFullYear() ? `${date} ${hm}` : `${date} ${d.getFullYear()} ${hm}`;
}

/** Fecha completa para el título: «9 dic 2026, 14:32:05». */
export function messageTimeFull(ms: number): string {
  const d = new Date(ms);
  return `${d.getDate()} ${MONTHS[d.getMonth()]} ${d.getFullYear()}, ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}
