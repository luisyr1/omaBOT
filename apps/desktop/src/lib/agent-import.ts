// Traer un agente de OpenClaw o de Hermes (#1604): lo que no es pantalla. La carpeta la lee la
// aplicación (`src-tauri/src/agents.rs`) y el daemon revisa y crea. Aquí no se guarda nada: el borrador
// vive en memoria mientras se ve la pantalla.
import { byteLength } from './types.ts';
import { invoke, isWeb } from './transport.ts';

export const AGENT_IMPORT_CAPABILITY = 'agent_import_v2';

export type AgentKind = 'openclaw' | 'hermes';
export const KIND_NAMES: Record<AgentKind, string> = { openclaw: 'OpenClaw', hermes: 'Hermes' };

export interface Place { kind: AgentKind; id: number; found: boolean }
export interface Checked {
  text: string; hidden: number; warning: string; blocked: boolean;
  /** Dónde había una clave que se ha quitado. */
  secret_at: string[];
  /** Dónde y por qué podría llevar otra. Vacío si no lo parece. */
  doubt: string;
}
export interface FoundNote extends Checked { diary: boolean }
export interface SkillSource { name: string; text: string; files: { path: string; text: string }[]; confirmed?: boolean }
export interface FoundSkill {
  name: string; description: string; body: string; same: boolean; warning: string; refused: string;
  /** Por qué podría llevar una clave. */
  doubt: string;
  source: SkillSource;
  skipped: number;
}
export interface Earlier {
  import_id: string;
  /** Falta si el bot ya no está y solo quedan restos. */
  bot_id?: string;
  name: string; created_at_ms: number;
  leftovers: string[];
}
export interface FoundAgent {
  protected: { number: number; allowed: boolean }[];
  origin: string; name: string;
  soul: Checked; instructions: Checked;
  notes: FoundNote[]; about: Checked[]; skills: FoundSkill[];
  /** Dónde había claves en las notas y en lo que sabe de la persona. */
  secret_at: string[];
  /** Lo que llama la atención de las notas al leerlas seguidas. */
  notes_warning: string;
  /** Habilidades que eran comunes a todos los agentes de la carpeta. */
  shared_skills: number;
  could: { what: string; place: string }[];
  left: { what: string; why: string }[];
  earlier: Earlier[];
}
export interface AgentFolder { kind: AgentKind; agents: FoundAgent[]; remarks: string[] }
export interface CreatedAgent {
  import_id: string; bot_id: string; name: string; notes: number; about: number; skills: string[]; warnings: string[];
}
/** Partes que podrían llevar una clave y que nadie ha confirmado. */
export interface DoubtfulAgent { state: 'doubtful'; pieces: { piece: string; why: string }[] }
export type CreateOutcome = ({ state: 'created' } & CreatedAgent) | DoubtfulAgent;
export interface UndoneAgent { removed: string[]; kept: { name: string; reason: string }[] }
export interface AgentRequest {
  selected: number[];
  agent: { origin: string; again: boolean; name: string; soul: string; instructions: string; notes: string[]; about: string[]; confirmed: string[] };
  skills: SkillSource[];
}

/** Separable para probar la pantalla sin Tauri ni daemon. */
export const agentImport = {
  host: (): 'linux' | 'other' => (!isWeb() && !/Mac/.test(globalThis.navigator?.userAgent ?? '') ? 'linux' : 'other'),
  detect: () => invoke<Place[]>('agents_detect'),
  read: (path: string) => invoke<AgentFolder>('agents_read', { path }),
  cancel: () => invoke<null>('agents_cancel'),
  create: ({ agent, skills, selected }: AgentRequest) => invoke<CreateOutcome>('agents_create', { agent, skills, selected }),
  undo: (importId: string) => invoke<UndoneAgent>('agents_undo', { importId }),
};

// ── El borrador ──

export interface Piece {
  text: string; take: boolean; found: Checked;
  /** Por qué podría llevar una clave. Nace sin marcar: marcarla es confirmarla. */
  doubt: string;
}
export interface NotePiece extends Piece { diary: boolean }
export interface SkillPiece { found: FoundSkill; take: boolean }
export interface Draft {
  protected: { number: number; allowed: boolean; take: boolean }[];
  origin: string;
  name: string;
  soul: Piece; instructions: Piece;
  notes: NotePiece[]; about: Piece[]; skills: SkillPiece[];
  again: boolean;
}

export const LIMITS = { name: 40, soul: 16 * 1024, instructions: 32 * 1024, memory: 16 * 1024, note: 1000, about: 1000 } as const;
/** Con más, no se marcan solas: suelen ser las que venían de serie. */
const FEW_SKILLS = 10;
/** Lo que añade el daemon a cada nota al guardarla (fecha y origen) y la cabecera del fichero. */
const NOTE_EXTRA = 24;
const MEMORY_HEADER = 320;

const chars = (text: string) => [...text.trim()].length;
const noteBytes = (text: string) => byteLength(text) + NOTE_EXTRA + 2 * text.split('\n').length;

/** Lo que ocuparían las notas marcadas. Tira a lo alto: el daemon vuelve a medirlo. */
export function memoryBytes(notes: { text: string; take: boolean }[]): number {
  return notes.reduce((sum, note) => sum + (note.take ? noteBytes(note.text) : 0), MEMORY_HEADER);
}

/** Un texto parado por la revisión solo vuelve a valer si se cambia. */
export const stillBlocked = (piece: Piece) => piece.found.blocked && piece.text.trim() === piece.found.text.trim();

export function freeName(name: string, taken: readonly string[]): string {
  const used = new Set(taken.map((other) => other.trim().toLowerCase()));
  if (!used.has(name.trim().toLowerCase())) return name;
  for (let n = 2; ; n += 1) {
    const next = `${[...name].slice(0, LIMITS.name - 4).join('').trim()} ${n}`;
    if (!used.has(next.toLowerCase())) return next;
  }
}

/** Lo que lleva aviso no se marca solo: primero hay que leerlo. */
const piece = (found: Checked): Piece => ({ text: found.text, take: !found.blocked && !found.warning && !found.doubt && found.text.trim() !== '', found, doubt: found.doubt });

export function makeDraft(agent: FoundAgent, taken: readonly string[]): Draft {
  let room = LIMITS.memory - MEMORY_HEADER;
  // Lo de fondo entra marcado mientras quepa. El diario, no: son muchas y caben pocas.
  const notes = agent.notes.map((found): NotePiece => {
    const size = noteBytes(found.text);
    const take = !found.blocked && !found.warning && !found.doubt && !agent.notes_warning && !found.diary && size <= room;
    if (take) room -= size;
    return { text: found.text, take, found, doubt: found.doubt, diary: found.diary };
  });
  const few = agent.skills.length <= FEW_SKILLS;
  return {
    protected: agent.protected.map((file) => ({ ...file, take: false })),
    origin: agent.origin,
    name: freeName(agent.name, taken),
    soul: piece(agent.soul),
    instructions: piece(agent.instructions),
    notes,
    about: agent.about.map(piece),
    skills: agent.skills.map((found) => ({ found, take: few && !found.refused && !found.same && !found.warning && !found.doubt })),
    again: false,
  };
}

/** Lo que hay que arreglar antes de crear, con el campo al que ir. */
export function problems(draft: Draft, taken: readonly string[], earlier: number): { field: string; text: string }[] {
  const out: { field: string; text: string }[] = [];
  const name = draft.name.trim();
  if (!name) out.push({ field: 'name', text: 'Ponle un nombre.' });
  else if (chars(name) > LIMITS.name) out.push({ field: 'name', text: `El nombre puede tener ${LIMITS.name} letras como mucho.` });
  else if (taken.some((other) => other.trim().toLowerCase() === name.toLowerCase())) out.push({ field: 'name', text: `Ya hay un bot que se llama «${name}». Elige otro nombre.` });
  if (earlier && !draft.again) out.push({ field: 'again', text: 'Ya lo trajiste. Di si quieres otra copia.' });
  const long = (text: string, limit: number, field: string, what: string) => {
    if (byteLength(text.trim()) > limit) out.push({ field, text: `${what}: es más largo de lo que admite un bot. Recórtalo o déjalo fuera.` });
  };
  if (draft.soul.take) long(draft.soul.text, LIMITS.soul, 'soul', 'Personalidad');
  if (draft.instructions.take) long(draft.instructions.text, LIMITS.instructions, 'instructions', 'Instrucciones');
  if (memoryBytes(draft.notes) > LIMITS.memory) out.push({ field: 'notes', text: 'Memoria: las notas marcadas no caben. Quita algunas.' });
  if (draft.notes.some((note) => note.take && chars(note.text) > LIMITS.note)) out.push({ field: 'notes', text: `Memoria: hay una nota de más de ${LIMITS.note} letras.` });
  if (draft.about.some((part) => part.take && chars(part.text) > LIMITS.about)) out.push({ field: 'about', text: `Sobre ti: hay un texto de más de ${LIMITS.about} letras.` });
  return out;
}

const kept = (part: Piece) => (part.take && !stillBlocked(part) ? part.text.trim() : '');

/** Las partes que se envían, con el nombre con que las conoce el servicio. */
function pieces(draft: Draft): { key: string; piece: Piece }[] {
  const taken = draft.notes.filter((note) => kept(note));
  // El bot mira primero lo último apuntado: lo de fondo va al final y el diario, por fechas.
  const notes = [...taken.filter((note) => note.diary).reverse(), ...taken.filter((note) => !note.diary)];
  return [
    { key: 'soul', piece: draft.soul },
    { key: 'instructions', piece: draft.instructions },
    ...notes.map((note, i) => ({ key: `note:${i}`, piece: note })),
    ...draft.about.filter((part) => kept(part)).map((part, i) => ({ key: `about:${i}`, piece: part })),
  ];
}

export function toRequest(draft: Draft): AgentRequest {
  const all = pieces(draft);
  const texts = (kind: string) => all.filter(({ key }) => key.startsWith(kind)).map(({ piece }) => piece.text.trim());
  return {
    selected: draft.protected.filter((f) => f.allowed && f.take).map((f) => f.number),
    agent: {
      origin: draft.origin,
      again: draft.again,
      name: draft.name.trim(),
      soul: kept(draft.soul),
      instructions: kept(draft.instructions),
      notes: texts('note:'),
      about: texts('about:'),
      confirmed: all.filter(({ piece }) => piece.doubt && kept(piece)).map(({ key }) => key),
    },
    skills: draft.skills.filter((skill) => skill.take && !skill.found.refused && !skill.found.same)
      .map((skill) => ({ ...skill.found.source, confirmed: !!skill.found.doubt })),
  };
}

/** El servicio ve algo dudoso en lo corregido: esas partes se desmarcan y esperan un sí. */
export function askAgain(draft: Draft, asked: DoubtfulAgent['pieces']): void {
  const all = pieces(draft);
  for (const { piece: key, why } of asked) {
    const file = draft.protected.find((f) => key === 'file:' + f.number);
    if (file) file.take = false;
    const found = all.find((entry) => entry.key === key)?.piece;
    if (!found) continue;
    found.doubt = why;
    found.take = false;
  }
}

const many = (n: number, one: string, more: string) => (n === 1 ? `1 ${one}` : `${n} ${more}`);

/** «personalidad, instrucciones, 3 notas y 1 habilidad». */
export function summary(request: AgentRequest): string {
  const parts = [
    request.selected.length && many(request.selected.length, 'fichero oculto', 'ficheros ocultos'),
    request.agent.soul && 'personalidad',
    request.agent.instructions && 'instrucciones',
    request.agent.notes.length && many(request.agent.notes.length, 'nota', 'notas'),
    request.agent.about.length && many(request.agent.about.length, 'propuesta sobre ti', 'propuestas sobre ti'),
    request.skills.length && many(request.skills.length, 'habilidad', 'habilidades'),
  ].filter(Boolean) as string[];
  if (parts.length < 2) return parts[0] ?? 'solo el nombre';
  return `${parts.slice(0, -1).join(', ')} y ${parts.at(-1)}`;
}

/** Lo que trae un agente, para elegir entre varios. */
export function outline(agent: FoundAgent): string {
  const parts = [
    agent.protected.length && many(agent.protected.length, 'fichero oculto', 'ficheros ocultos'),
    agent.soul.text.trim() && 'personalidad',
    agent.instructions.text.trim() && 'instrucciones',
    agent.notes.length && many(agent.notes.length, 'nota', 'notas'),
    agent.skills.length && many(agent.skills.length, 'habilidad', 'habilidades'),
  ].filter(Boolean);
  return parts.join(' · ') || 'Solo datos sobre ti';
}

/** Lo que la revisión ha quitado o marcado, en llano. */
export function remarks(found: Checked, now?: string): string[] {
  const out: string[] = [];
  if (found.secret_at.length) out.push(`Se ha quitado lo que era una clave: ${found.secret_at.join('; ')}.`);
  if (found.hidden) out.push(`Llevaba ${many(found.hidden, 'carácter que no se ve. Se ha quitado', 'caracteres que no se ven. Se han quitado')}.`);
  if (found.warning && (now === undefined || now.trim() === found.text.trim())) {
    out.push(found.blocked ? `No se puede traer así: parece querer dar órdenes a omaBOT (${found.warning}). Si lo corriges, se vuelve a revisar.`
      : `Léelo antes de traerlo: ${found.warning}.`);
  }
  return out;
}

/** Instrucciones escritas para la otra aplicación, que aquí pueden no tener sentido. */
export function speaksOfOldApp(text: string): boolean {
  return /openclaw|clawd|HEARTBEAT|BOOTSTRAP\.md|MEMORY\.md|memory\/|SOUL\.md|\bhermes\b/i.test(text);
}
