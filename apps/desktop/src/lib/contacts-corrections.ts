// Correcciones a mano de una revisión de contactos (#916). El daemon analiza el CSV; aquí se aplican
// encima las decisiones de la persona, sin volver a enviar nada. Las reglas de exclusión, de orden y de
// celdas son las de `omabot_proto::contacts_report`. Si lo leído aquí y lo que dijo el daemon no cuadran,
// gana la exclusión.
import type { ContactClass, ContactsCsvReview, ExclusionCause } from './contacts-review.ts';

export type Field = 'name' | 'interest' | 'stage' | 'date' | 'next';
type Column = Field | 'email' | 'company' | 'unsubscribe' | 'permission';

export const FIELD_LABELS: Record<Field, string> = {
  name: 'Nombre', interest: 'Interés', stage: 'Etapa', date: 'Fecha', next: 'Próxima acción',
};
export const FIELDS = Object.keys(FIELD_LABELS) as Field[];
export const INTERESTS = ['Alto', 'Medio', 'Bajo'];

/** Cabeceras reconocidas. Etapa y próxima acción no las mira el daemon: solo se enseñan y se corrigen. */
const ALIASES: Record<Column, string[]> = {
  email: ['correo', 'email', 'e-mail'],
  name: ['nombre', 'name'],
  company: ['empresa', 'company'],
  unsubscribe: ['baja', 'unsubscribe', 'unsubscribed'],
  permission: ['permiso', 'permission', 'consent'],
  interest: ['interes', 'interest'],
  date: ['fecha', 'date'],
  stage: ['etapa', 'fase', 'stage', 'estado', 'status'],
  next: ['proxima accion', 'siguiente accion', 'proximo paso', 'next action', 'next step'],
};
const NEW_HEADERS: Partial<Record<Column, string>> = { ...FIELD_LABELS, unsubscribe: 'Baja', permission: 'Permiso' };

export interface Person {
  row: number;
  cells: string[];
  email: string;
  validEmail: boolean;
  name: string;
  company: string;
  /** `null`: el archivo no lo dice o no se entiende. */
  unsubscribe: boolean | null;
  permission: boolean | null;
  /** El daemon la excluyó por algo que aquí no se ve: sigue excluida hasta que se aclare. */
  distrust: ExclusionCause | null;
}

export interface ContactsTable {
  bom: boolean;
  delimiter: string;
  header: string[];
  columns: Partial<Record<Column, number>>;
  people: Person[];
  byRow: Map<number, Person>;
  /** Filas de cada correo válido, juntas las que son iguales; la primera de cada lista las representa. */
  variants: Map<string, number[][]>;
}

export type Correction =
  | { kind: 'pair'; first: number; second: number; same: boolean }
  | { kind: 'field'; row: number; field: Field; value: string }
  | { kind: 'unsubscribe'; rows: number[] }
  /**
   * Aclaración expresa de un contacto. Lo que levanta una exclusión vale mientras esas filas sigan siendo la
   * misma persona; lo que excluye («es baja», «no dio permiso») vale en todas hasta que se deshaga.
   */
  | { kind: 'clear'; rows: number[]; unsubscribe?: boolean; permission?: boolean; reason: string }
  | { kind: 'order'; row: number; position: number };

/** Lo corregido, por clave y del más antiguo al más reciente. No se modifica: cada cambio da otro. */
export type Corrections = ReadonlyMap<string, Correction>;

export interface Doubt {
  first: number;
  second: number;
  /** `email`: mismo correo y datos distintos. `person`: correos distintos, mismo nombre y empresa. */
  kind: 'email' | 'person';
}

export interface PersonRow {
  row: number;
  /** Primera fila del contacto. */
  contact: number;
  /** Todas las filas del contacto. */
  rows: number[];
  class: ContactClass;
  label: string;
  eligible: boolean;
  cause: ExclusionCause | null;
  causeRows: number[];
  reason: string;
  position: number | null;
  corrected: boolean;
  name: string;
  email: string;
  company: string;
}

/** Lo que vale para una fila con lo aclarado y marcado a mano. */
export interface Facts { unsubscribe: boolean | null; permission: boolean | null; distrust: ExclusionCause | null }

export interface Evaluation {
  rows: PersonRow[];
  byRow: Map<number, PersonRow>;
  doubts: Doubt[];
  facts: Map<number, Facts>;
  /** Correcciones con lo que vale ahora de cada una; las que han quedado en nada no están. */
  active: Corrections;
  /** Aclaraciones con algo en pausa: levantaba una exclusión y sus filas ya no son la misma persona. */
  paused: Set<string>;
  unique: number;
  duplicates: number;
  uncertain: number;
  excluded: number;
  eligible: number;
}

const CAUSES: ExclusionCause[] = ['unsubscribed', 'permission_unknown', 'permission_denied', 'unsubscribe_unknown'];
export const CAUSE_LABELS: Record<ExclusionCause, string> = {
  invalid_email: 'Correo vacío o no válido',
  unsubscribe_conflict: 'Bajas discrepantes: aclarar antes de contactar',
  unsubscribed: 'Consta una baja',
  permission_unknown: 'Permiso desconocido',
  permission_denied: 'Sin permiso',
  unsubscribe_unknown: 'Baja desconocida',
};

// --- Lectura del CSV, como el daemon ---------------------------------------------------------------

const PLAIN: Record<string, string> = {};
for (const [plain, accented] of [['a', 'áàäâ'], ['e', 'éèëê'], ['i', 'íìïî'], ['o', 'óòöô'], ['u', 'úùüû'], ['n', 'ñ']]) {
  for (const char of accented) PLAIN[char] = plain;
}
export const normalize = (value: string): string =>
  value.trim().toLowerCase().replace(/[\u0300-\u036f]/g, '').replace(/[áàäâéèëêíìïîóòöôúùüûñ]/g, (char) => PLAIN[char]);

function delimiterOf(csv: string): string {
  const header = csv.split('\n', 1)[0];
  return header.split(';').length > header.split(',').length ? ';' : ',';
}

/** Registros del CSV, o `null` si hay comillas sin cerrar. */
function parseCsv(csv: string, delimiter: string): string[][] | null {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let quoted = false;
  for (let i = 0; i < csv.length; i++) {
    const char = csv[i];
    if (char === '"') {
      if (quoted && csv[i + 1] === '"') { field += '"'; i++; } else quoted = !quoted;
    } else if (quoted) field += char;
    else if (char === delimiter) { row.push(field); field = ''; }
    else if (char === '\n') { row.push(field); rows.push(row); row = []; field = ''; }
    else if (char !== '\r') field += char;
  }
  if (quoted) return null;
  if (field || row.length) { row.push(field); rows.push(row); }
  return rows;
}

const YES = ['si', 'yes', 'true', '1'];
const NO = ['no', 'false', '0'];
function parseAnswer(value: string, yes: string[], no: string[]): boolean | null {
  const text = normalize(value);
  return YES.includes(text) || yes.includes(text) ? true : NO.includes(text) || no.includes(text) ? false : null;
}
const parseUnsubscribe = (value: string) => parseAnswer(value, ['baja', 'unsubscribed'], ['activo', 'active', 'suscrito', 'subscribed']);
const parsePermission = (value: string) => parseAnswer(value, ['dado', 'concedido', 'granted', 'autorizado', 'authorized'], ['denegado', 'denied', 'baja', 'unsubscribed']);

export function parseInterest(value: string): 0 | 1 | 2 | null {
  const text = normalize(value);
  if (['alto', 'alta', 'high'].includes(text)) return 0;
  if (['medio', 'media', 'medium'].includes(text)) return 1;
  return ['bajo', 'baja', 'low'].includes(text) ? 2 : null;
}
/** Solo AAAA-MM-DD con una fecha que exista. */
export function parseDate(value: string): string | null {
  const text = value.trim();
  const [, year, month, day] = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text) ?? [];
  if (!day || +month < 1 || +month > 12 || +day < 1) return null;
  const leap = +year % 4 === 0 && (+year % 100 !== 0 || +year % 400 === 0);
  return +day <= [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][+month - 1] ? text : null;
}
function validEmail(value: string): boolean {
  const parts = value.split('@');
  return parts.length === 2 && !!parts[0] && !/\s/.test(value) && parts[1].includes('.') && parts[1].split('.').every(Boolean);
}

const sameData = (a: Person, b: Person) => a.name === b.name && a.company === b.company
  && a.unsubscribe === b.unsubscribe && a.permission === b.permission;

/** Lo que una fila indica por sí sola, de lo que más pesa a lo que menos. */
const shows = (person: { unsubscribe: boolean | null; permission: boolean | null }, cause: ExclusionCause): boolean =>
  cause === 'unsubscribed' ? person.unsubscribe === true
    : cause === 'permission_unknown' ? person.permission === null
      : cause === 'permission_denied' ? person.permission === false
        : cause === 'unsubscribe_unknown' && person.unsubscribe === null;

/** Datos del CSV que analizó el daemon; `null` si `review` no es de este CSV. */
export function readTable(csv: string, review: ContactsCsvReview): ContactsTable | null {
  const bom = csv.startsWith('\ufeff');
  const body = bom ? csv.slice(1) : csv;
  const delimiter = delimiterOf(body);
  const records = parseCsv(body, delimiter);
  if (!records?.length) return null;
  const header = records[0];
  const names = header.map((name) => normalize(name).replaceAll('_', ' '));
  const columns: ContactsTable['columns'] = {};
  for (const [column, aliases] of Object.entries(ALIASES) as [Column, string[]][]) {
    const alias = aliases.find((name) => names.includes(name));
    if (alias) columns[column] = names.indexOf(alias);
  }
  const people: Person[] = [];
  records.forEach((cells, index) => {
    if (!index || cells.every((cell) => !cell.trim())) return;
    const get = (column: Column) => (columns[column] === undefined ? '' : (cells[columns[column]] ?? '').trim());
    people.push({
      row: index + 1, cells, email: get('email').toLowerCase(), validEmail: validEmail(get('email')), name: get('name'), company: get('company'),
      unsubscribe: parseUnsubscribe(get('unsubscribe')), permission: parsePermission(get('permission')), distrust: null,
    });
  });
  if (people.length !== review.rows.length || people.some(({ row }, index) => review.rows[index].row !== row)) return null;
  const verdicts = new Map(review.rows.map((row) => [row.row, row]));
  const byRow = new Map(people.map((person) => [person.row, person]));
  const variants: ContactsTable['variants'] = new Map();
  const alike = new Map<string, number[]>();
  for (const person of people) {
    const verdict = verdicts.get(person.row)!;
    if (!person.validEmail) continue;
    // El daemon no da el correo por bueno: aquí tampoco.
    if (verdict.exclusion_cause === 'invalid_email') { person.validEmail = false; continue; }
    const data = JSON.stringify([person.email, person.name, person.company, person.unsubscribe, person.permission]);
    const twin = alike.get(data);
    if (twin) { twin.push(person.row); continue; }
    const rows = [person.row];
    alike.set(data, rows);
    const groups = variants.get(person.email);
    if (groups) groups.push(rows); else variants.set(person.email, [rows]);
  }
  for (const groups of variants.values()) {
    const group = groups.flat().map((row) => byRow.get(row)!);
    if (CAUSES.some((cause) => group.some((person) => shows(person, cause)))) continue;
    for (const person of group) {
      const cause = verdicts.get(person.row)!.exclusion_cause;
      // Una causa que aquí no se conozca también excluye.
      person.distrust = cause && !CAUSES.includes(cause) ? 'unsubscribe_unknown' : cause;
    }
  }
  return { bom, delimiter, header, columns, people, byRow, variants };
}

// --- Correcciones ----------------------------------------------------------------------------------

export function keyOf(correction: Correction): string {
  switch (correction.kind) {
    case 'pair': return `pair:${correction.first}-${correction.second}`;
    case 'field': return `field:${correction.row}:${correction.field}`;
    case 'order': return `order:${correction.row}`;
    default: return `${correction.kind}:${correction.rows.join('-')}`;
  }
}
const rowsOf = (correction: Correction): number[] => ('rows' in correction ? correction.rows
  : correction.kind === 'pair' ? [correction.first, correction.second] : [correction.row]);

interface Answers { unsubscribe?: boolean; permission?: boolean }
/** Solo lo que se contestó: lo que no, no pisa otra aclaración. */
const answersOf = ({ unsubscribe, permission }: Answers): Answers =>
  ({ ...(unsubscribe === undefined ? {} : { unsubscribe }), ...(permission === undefined ? {} : { permission }) });
/** De lo contestado, lo que excluye. */
export const exclusionsOf = ({ unsubscribe, permission }: Answers): Answers =>
  ({ ...(unsubscribe ? { unsubscribe } : {}), ...(permission === false ? { permission } : {}) });
/** Dos aclaraciones de una misma fila: lo que excluye gana, se dijera antes o después. */
const combine = (a: Answers | undefined, b: Answers): Answers => ({ ...a && answersOf(a), ...answersOf(b), ...exclusionsOf(a ?? {}), ...exclusionsOf(b) });

/** Añade o cambia una corrección, que pasa a ser la más reciente. */
export function put(corrections: Corrections, correction: Correction): Corrections {
  const next = new Map(corrections);
  next.delete(keyOf(correction));
  return next.set(keyOf(correction), correction);
}
export function drop(corrections: Corrections, ...keys: string[]): Corrections {
  const next = new Map(corrections);
  for (const key of keys) next.delete(key);
  return next;
}

/** Valor original de un dato en su fila. */
export function originalValue(table: ContactsTable, row: number, field: Field): string {
  const column = table.columns[field];
  return column === undefined ? '' : (table.byRow.get(row)?.cells[column] ?? '').trim();
}
/** La corrección de un dato que vale para el contacto: la más reciente de cualquiera de sus filas. */
export function fieldCorrection(corrections: Corrections, rows: number[], field: Field): Extract<Correction, { kind: 'field' }> | undefined {
  let found: Extract<Correction, { kind: 'field' }> | undefined;
  for (const correction of corrections.values()) {
    if (correction.kind === 'field' && correction.field === field && rows.includes(correction.row)) found = correction;
  }
  return found;
}
/** Corrige un dato del contacto; si queda como en el archivo, la corrección se retira. */
export function correctField(table: ContactsTable, corrections: Corrections, person: PersonRow, field: Field, text: string): Corrections {
  const value = text.trim().replace(/\s+/g, ' ');
  const rest = drop(corrections, ...person.rows.map((row) => `field:${row}:${field}`));
  const original = originalValue(table, person.row, field);
  const same = value === original || (field === 'interest' && parseInterest(value) !== null && parseInterest(value) === parseInterest(original));
  return same ? rest : put(rest, { kind: 'field', row: person.row, field, value });
}
export const moveContact = (corrections: Corrections, person: PersonRow, position: number): Corrections =>
  put(drop(corrections, ...person.rows.map((row) => `order:${row}`)), { kind: 'order', row: person.contact, position: Math.max(1, Math.trunc(position)) });

/** El motivo tiene que decir algo. */
export const reasonProblem = (reason: string): string | null =>
  ((reason.match(/[\p{L}\p{N}]/gu)?.length ?? 0) < 4 ? 'Escribe cómo lo sabes, por ejemplo «Me lo confirmó por teléfono el lunes».' : null);

/** Grupos de filas que se van uniendo; cada uno se nombra por su primera fila. */
class Groups {
  #parent = new Map<number, number>();
  find(row: number): number {
    let root = row;
    for (let up = this.#parent.get(root); up !== undefined; up = this.#parent.get(root)) root = up;
    while (row !== root) { const up = this.#parent.get(row)!; this.#parent.set(row, root); row = up; }
    return root;
  }
  join(a: number, b: number): void {
    const [first, second] = [this.find(a), this.find(b)].sort((x, y) => x - y);
    if (first !== second) this.#parent.set(second, first);
  }
}

/** Las filas iguales y las que la persona ha dicho que son la misma. */
function decidedGroups(table: ContactsTable, corrections: Corrections, except?: string): { groups: Groups; apart: [number, number][] } {
  const groups = new Groups();
  const apart: [number, number][] = [];
  for (const variants of table.variants.values()) for (const rows of variants) for (const row of rows) groups.join(rows[0], row);
  for (const [key, correction] of corrections) {
    if (correction.kind !== 'pair' || key === except) continue;
    if (correction.same) groups.join(correction.first, correction.second);
    else apart.push([correction.first, correction.second]);
  }
  return { groups, apart };
}

/** Por qué una decisión choca con otra anterior, o `null`. */
export function pairProblem(table: ContactsTable, corrections: Corrections, { first, second }: Doubt, same: boolean): string | null {
  const { groups, apart } = decidedGroups(table, corrections, `pair:${first}-${second}`);
  const [a, b] = [groups.find(first), groups.find(second)];
  if (!same) return a === b ? `Las filas ${first} y ${second} ya son la misma persona por otras decisiones. Deshaz antes una de ellas.` : null;
  const clash = apart.find(([x, y]) => (groups.find(x) === a && groups.find(y) === b) || (groups.find(x) === b && groups.find(y) === a));
  return clash ? `Antes dijiste que las filas ${clash[0]} y ${clash[1]} son distintas, y esto las uniría. Deshaz antes esa decisión.` : null;
}

const SEPARATE = new Intl.ListFormat('es', { type: 'conjunction' });
export const rowList = (rows: number[]): string =>
  `${rows.length === 1 ? 'fila' : 'filas'} ${SEPARATE.format(rows.slice(0, 6).map(String).concat(rows.length > 6 ? [`${rows.length - 6} más`] : []))}`;

/** La revisión con las correcciones puestas. Sin ninguna, dice lo mismo que el daemon. */
export function evaluate(table: ContactsTable, review: ContactsCsvReview, corrections: Corrections): Evaluation {
  const { groups, apart } = decidedGroups(table, corrections);
  const doubts: Doubt[] = [];
  const unsettled = new Set<string>();

  const enemies = new Map<number, Set<number>>();
  const part = (a: number, b: number) => { (enemies.get(a) ?? enemies.set(a, new Set()).get(a)!).add(b); };
  const separate = () => {
    enemies.clear();
    for (const [a, b] of apart) { part(groups.find(a), groups.find(b)); part(groups.find(b), groups.find(a)); }
  };
  separate();

  // Mismo correo y datos distintos: mientras no se decida cuentan como un contacto, como en el daemon.
  const loose: [number, number][] = [];
  for (const [email, variants] of table.variants) {
    if (variants.length < 2) continue;
    const clusters: { row: number; roots: Set<number> }[] = [];
    for (const [row] of variants) {
      const root = groups.find(row);
      if (clusters.some(({ roots }) => roots.has(root))) continue;
      const against = [...enemies.get(root) ?? []];
      const open = clusters.find(({ roots }) => !against.some((other) => roots.has(other)));
      if (!open) { clusters.push({ row, roots: new Set([root]) }); continue; }
      doubts.push({ first: open.row, second: row, kind: 'email' });
      unsettled.add(email);
      loose.push([open.row, row]);
      open.roots.add(root);
    }
  }
  for (const [a, b] of loose) groups.join(a, b);
  separate();
  // Correos distintos: solo se unen si la persona lo dice.
  for (const { first_row: first, second_row: second } of review.possible_matches) {
    const [a, b] = [groups.find(first), groups.find(second)];
    if (a !== b && !enemies.get(a)?.has(b)) doubts.push({ first, second, kind: 'person' });
  }

  const contacts = new Map<number, number[]>();
  for (const { row } of table.people) {
    const root = groups.find(row);
    const rows = contacts.get(root);
    if (rows) rows.push(row); else contacts.set(root, [row]);
  }

  // Aclaraciones y bajas marcadas a mano. Una baja marcada gana siempre.
  const paused = new Set<string>();
  const active = new Map<string, Correction>();
  const cleared = new Map<number, Answers & { reasons: string[] }>();
  const marked = new Set<number>();
  const touched = new Set<number>();
  const pins: { contact: number; position: number }[] = [];
  const ranks = new Map<number, { interest?: string; date?: string }>();
  const names = new Map<number, string>();
  for (const [key, given] of corrections) {
    let correction = given;
    if (given.kind === 'clear') {
      const root = groups.find(given.rows[0]);
      if (given.rows.some((row) => groups.find(row) !== root)) {
        const rest = exclusionsOf(given);
        if (Object.keys(rest).length < Object.keys(answersOf(given)).length) paused.add(key);
        if (!Object.keys(rest).length) continue;
        correction = { kind: 'clear', rows: given.rows, reason: given.reason, ...rest };
      }
    }
    active.set(key, correction);
    for (const row of rowsOf(correction)) touched.add(row);
    if (correction.kind === 'clear') {
      for (const row of correction.rows) {
        const known = cleared.get(row);
        cleared.set(row, { ...combine(known, correction), reasons: [...(known?.reasons ?? []), correction.reason] });
      }
    } else if (correction.kind === 'unsubscribe') for (const row of correction.rows) marked.add(row);
    else if (correction.kind === 'order') pins.push({ contact: groups.find(correction.row), position: correction.position });
    else if (correction.kind === 'field') {
      const root = groups.find(correction.row);
      if (correction.field === 'name') names.set(root, correction.value);
      if (correction.field === 'interest' || correction.field === 'date') ranks.set(root, { ...ranks.get(root), [correction.field]: correction.value });
    }
  }
  const facts = new Map<number, Facts>();
  for (const person of table.people) {
    const answer = cleared.get(person.row);
    facts.set(person.row, {
      unsubscribe: marked.has(person.row) || (answer?.unsubscribe ?? person.unsubscribe),
      permission: answer?.permission ?? person.permission,
      // Lo levanta solo la respuesta a eso mismo.
      distrust: person.distrust && (person.distrust.startsWith('permission') ? answer?.permission : answer?.unsubscribe === false) ? null : person.distrust,
    });
  }

  // Una baja es de la dirección: excluye también a otra persona que comparta el correo.
  const verdict = new Map<number, { cause: ExclusionCause | null; causeRows: number[] }>();
  let unique = 0;
  const byEmail = new Map<string, Map<ExclusionCause, number[]>>();
  for (const [email, variants] of table.variants) {
    const found = new Map<ExclusionCause, number[]>();
    for (const row of variants.flat().sort((a, b) => a - b)) {
      const fact = facts.get(row)!;
      for (const cause of CAUSES) {
        if (shows(fact, cause) || fact.distrust === cause) { const rows = found.get(cause); if (rows) rows.push(row); else found.set(cause, [row]); }
      }
    }
    byEmail.set(email, found);
  }
  const ranked: { contact: number; interest: number; date: string }[] = [];
  for (const [contact, rows] of contacts) {
    if (!table.byRow.get(contact)!.validEmail) { verdict.set(contact, { cause: 'invalid_email', causeRows: rows }); continue; }
    unique++;
    const scope = [...new Set(rows.map((row) => table.byRow.get(row)!.email))].map((email) => byEmail.get(email)!);
    const cause = CAUSES.find((item) => scope.some((found) => found.has(item))) ?? null;
    const causeRows = !cause ? [] : scope.length === 1 ? scope[0].get(cause)! : scope.flatMap((found) => found.get(cause) ?? []).sort((a, b) => a - b);
    verdict.set(contact, { cause, causeRows });
    if (cause) continue;
    const own = ranks.get(contact);
    const interests = own?.interest !== undefined ? [parseInterest(own.interest)] : rows.map((row) => parseInterest(originalValue(table, row, 'interest')));
    const dates = own?.date !== undefined ? [parseDate(own.date)] : rows.map((row) => parseDate(originalValue(table, row, 'date')));
    ranked.push({
      contact, interest: interests.reduce<number>((best, value) => Math.min(best, value ?? 3), 3),
      date: dates.reduce<string>((best, value) => (value && value > best ? value : best), ''),
    });
  }
  ranked.sort((a, b) => a.interest - b.interest || (a.date < b.date ? 1 : a.date > b.date ? -1 : 0) || a.contact - b.contact);
  const positions = placeContacts(ranked.map(({ contact }) => contact), pins);

  const verdicts = new Map(review.rows.map((row) => [row.row, row]));
  // Lo que es igual en todas las filas del contacto se calcula una vez.
  const shared = new Map([...contacts].map(([contact, mates]) => {
    const { cause, causeRows } = verdict.get(contact)!;
    const own = new Set(mates);
    const first = table.byRow.get(contact)!;
    const reasons = [...new Set(mates.flatMap((mate) => cleared.get(mate)?.reasons ?? []))];
    const byHand = causeRows.some((row) => own.has(row) && (cause === 'unsubscribed' ? cleared.get(row)?.unsubscribe === true : cause === 'permission_denied' && cleared.get(row)?.permission === false));
    return [contact, {
      reasons, mixed: mates.some((mate) => !sameContactData(first, table.byRow.get(mate)!)), marked: causeRows.some((row) => marked.has(row)),
      corrected: mates.some((mate) => touched.has(mate)), names: rowList(mates),
      text: explain(cause, causeRows, own, reasons, marked, byHand),
    }];
  }));
  const rows = table.people.map((person): PersonRow => {
    const { row, email } = person;
    const contact = groups.find(row);
    const mates = contacts.get(contact)!;
    const { cause, causeRows } = verdict.get(contact)!;
    const said = verdicts.get(row)!;
    const settled = said.class === 'uncertain_match' && !unsettled.has(email);
    const common = shared.get(contact)!;
    const joined = said.class !== 'exact_duplicate' && common.mixed;
    const untouched = said.exclusion_cause === cause && !common.reasons.length && !settled && !(joined && !unsettled.has(email)) && !common.marked;
    return {
      row, contact, rows: mates, class: settled ? 'unique' : said.class,
      label: said.class === 'exact_duplicate' || unsettled.has(email) ? said.class_label
        : joined ? `Misma persona: ${common.names}` : settled ? 'Persona distinta' : said.class_label,
      eligible: !cause, cause, causeRows,
      reason: untouched ? said.reason : common.text,
      position: positions.get(contact) ?? null,
      corrected: common.corrected,
      name: names.get(contact) ?? person.name, email, company: person.company,
    };
  });
  return {
    rows, byRow: new Map(rows.map((row) => [row.row, row])), doubts, facts, active, paused, unique,
    duplicates: review.exact_duplicates,
    uncertain: rows.filter((row) => row.class === 'uncertain_match').length,
    excluded: rows.filter((row) => !row.eligible).length,
    eligible: ranked.length,
  };
}
const sameContactData = (a: Person, b: Person) => a.email === b.email && sameData(a, b);

/** Pone cada contacto movido a mano en su puesto y rellena el resto con el orden propuesto. */
function placeContacts(order: number[], pins: { contact: number; position: number }[]): Map<number, number> {
  const eligible = new Set(order);
  const slots: (number | undefined)[] = new Array(order.length).fill(undefined);
  const placed = new Set<number>();
  // El último movimiento manda: si dos piden el mismo puesto, el anterior se corre.
  for (const { contact, position } of [...pins].reverse()) {
    if (!eligible.has(contact) || placed.has(contact)) continue;
    const wanted = Math.min(position, order.length) - 1;
    let slot = wanted;
    while (slot < slots.length && slots[slot] !== undefined) slot++;
    if (slot === slots.length) { slot = wanted; while (slots[slot] !== undefined) slot--; }
    slots[slot] = contact;
    placed.add(contact);
  }
  const rest = order.filter((contact) => !placed.has(contact));
  let next = 0;
  return new Map(slots.map((contact, index) => [contact ?? rest[next++], index + 1]));
}

function explain(cause: ExclusionCause | null, causeRows: number[], rows: Set<number>, reasons: string[], marked: Set<number>, byHand: boolean): string {
  if (!cause) return reasons.length ? `Lo has aclarado tú: ${reasons.join('; ')}` : 'El archivo indica permiso y no consta baja.';
  if (cause === 'invalid_email') return 'El correo está vacío o no es válido. Corrígelo en el archivo y vuelve a cargarlo.';
  if (cause === 'unsubscribed' && causeRows.some((row) => marked.has(row) && rows.has(row))) return 'Lo has marcado tú como baja.';
  if (byHand) return `${cause === 'unsubscribed' ? 'Has indicado que es baja' : 'Has indicado que no dio permiso'}: ${reasons.join('; ')}`;
  const where = rowList(causeRows);
  const text = cause === 'unsubscribed' ? `Consta una baja en la ${where}.`
    : cause === 'permission_denied' ? `No hay permiso en la ${where}.`
      : cause === 'permission_unknown' ? `No se sabe si hay permiso en la ${where}.` : `No se sabe si hay una baja en la ${where}.`;
  const fixed = causeRows.length > 1 ? text.replace('en la filas', 'en las filas') : text;
  return causeRows.some((row) => rows.has(row)) ? fixed : `${fixed} Es otra persona, pero comparten correo.`;
}

/** Qué ponía el archivo sobre la baja o el permiso de unas filas. */
export function fileSays(table: ContactsTable, rows: number[], column: 'unsubscribe' | 'permission'): string {
  const cell = table.columns[column];
  if (cell === undefined) return 'el archivo no tiene esa columna';
  const values = [...new Set(rows.map((row) => (table.byRow.get(row)?.cells[cell] ?? '').trim()))];
  if (!values.some(Boolean)) return 'el archivo no decía nada';
  const said = SEPARATE.format(values.filter(Boolean).slice(0, 6).map((value) => `«${value}»`));
  return `el archivo decía ${said}${values.includes('') ? ', y nada en alguna fila' : ''}`;
}

/** Una corrección en una frase, para la lista y para la exportación. */
export function describe(table: ContactsTable, correction: Correction): string {
  const answer = (value: boolean) => (value ? 'sí' : 'no');
  switch (correction.kind) {
    case 'pair': return `Filas ${correction.first} y ${correction.second}: ${correction.same ? 'son la misma persona' : 'son personas distintas'}`;
    case 'field': return `${FIELD_LABELS[correction.field]}: «${correction.value || 'vacío'}» (antes «${originalValue(table, correction.row, correction.field) || 'vacío'}»)`;
    case 'unsubscribe': return `Marcada como baja (${fileSays(table, correction.rows, 'unsubscribe')})`;
    case 'order': return `Puesto elegido: ${correction.position}`;
    case 'clear': return `Aclarado: ${[
      correction.unsubscribe === undefined ? '' : `baja, ${answer(correction.unsubscribe)} (${fileSays(table, correction.rows, 'unsubscribe')})`,
      correction.permission === undefined ? '' : `permiso, ${answer(correction.permission)} (${fileSays(table, correction.rows, 'permission')})`,
    ].filter(Boolean).join('; ')}. Motivo: ${correction.reason}`;
  }
}
export const correctionRows = rowsOf;

// --- Exportación -----------------------------------------------------------------------------------

const FORMULA = '[=+\\-@\\uff1d\\uff0b\\uff0d\\uff20]';
const AFTER_CUT = new RegExp(`([;\\t\\r\\n][ "]*)(?=${FORMULA})`, 'g');
const AFTER_COMMA = new RegExp(`(,[ "]*)(?=${FORMULA})`, 'g');
/**
 * Antepone un apóstrofo a lo que una hoja de cálculo podría ejecutar: al principio de la celda, como
 * `neutralize_cell`, y también tras un `;`, tabulador o salto de línea (o coma, si no es el separador), porque
 * una hoja que separe por otro carácter empezaría ahí una celda. Lo segundo aún no lo hace el daemon.
 */
export function neutralizeCell(cell: string, delimiter = ','): string {
  let safe = cell.replace(AFTER_CUT, "$1'");
  if (delimiter !== ',') safe = safe.replace(AFTER_COMMA, "$1'");
  return /^[=+\-@\t\r\n\uff1d\uff0b\uff0d\uff20]/.test(safe) ? `'${safe}` : safe;
}

/** Resumen de 64 bits (FNV-1a) para nombrar contactos. No protege nada: el correo va en el mismo archivo. */
function digest(text: string): string {
  let hash = 0xcbf29ce484222325n;
  for (const byte of new TextEncoder().encode(text)) hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x100000001b3n);
  return hash.toString(16).padStart(16, '0');
}
/** El mismo contacto da el mismo identificador en cualquier exportación, esté en la fila que esté. */
function contactId(table: ContactsTable, evaluation: Evaluation, contact: number, several: Map<string, boolean>): string {
  const person = table.byRow.get(contact)!;
  if (!person.validEmail) return `c${digest(`sin-correo\n${person.cells.join('\n')}`)}`;
  let shared = several.get(person.email);
  if (shared === undefined) {
    const first = evaluation.byRow.get(table.variants.get(person.email)![0][0])!.contact;
    several.set(person.email, shared = table.variants.get(person.email)!.some(([row]) => evaluation.byRow.get(row)!.contact !== first));
  }
  return `c${digest(shared ? [person.email, person.name, person.company, person.unsubscribe, person.permission].join('\n') : person.email)}`;
}

/** Filas en una celda. Con muchas, las primeras: el identificador ya dice cuáles van juntas. */
const someRows = (rows: number[]) => (rows.length > 50 ? `${rows.slice(0, 50).join(' ')} y ${rows.length - 50} más` : rows.join(' '));

export type ExportKind = 'eligible' | 'review';
/**
 * CSV con lo corregido. `eligible`: una fila por contacto apto, por puesto. `review`: todas las filas, con la
 * causa de cada exclusión. Conserva separador, BOM y columnas del original; las líneas acaban en CRLF.
 */
export function exportCsv(table: ContactsTable, evaluation: Evaluation, kind: ExportKind): string {
  const header = [...table.header];
  const columns = { ...table.columns };
  const need = (column: Column) => { if (columns[column] === undefined) columns[column] = header.push(NEW_HEADERS[column]!) - 1; };
  const touching = new Map<number, Correction[]>();
  const answers = new Map<number, Answers>();
  for (const correction of evaluation.active.values()) {
    if (correction.kind === 'field') need(correction.field);
    if (correction.kind === 'unsubscribe' || (correction.kind === 'clear' && correction.unsubscribe !== undefined)) need('unsubscribe');
    if (correction.kind === 'clear' && correction.permission !== undefined) need('permission');
    for (const row of rowsOf(correction)) {
      touching.set(row, [...(touching.get(row) ?? []), correction]);
      if (correction.kind === 'clear') answers.set(row, combine(answers.get(row), correction));
    }
  }
  // La baja marcada va la última: gana a cualquier aclaración.
  for (const correction of evaluation.active.values()) {
    if (correction.kind === 'unsubscribe') for (const row of correction.rows) answers.set(row, { ...answers.get(row), unsubscribe: true });
  }
  const extra = kind === 'eligible' ? ['id_contacto', 'filas_origen', 'corregido_a_mano']
    : ['id_contacto', 'fila_origen', 'filas_del_contacto', 'clase', 'apto', 'puesto', 'causa_exclusion', 'filas_de_la_causa', 'corregido_a_mano'];
  const width = header.length;
  for (const name of extra) {
    let free = name;
    for (let n = 2; header.some((cell) => normalize(cell) === free); n++) free = `${name}_${n}`;
    header.push(free);
  }

  const line = (cells: string[]) => `${cells.map((cell) => {
    const safe = neutralizeCell(cell, table.delimiter);
    return safe.includes(table.delimiter) || /["\n\r]/.test(safe) ? `"${safe.replaceAll('"', '""')}"` : safe;
  }).join(table.delimiter)}\r\n`;

  /** Lo común a las filas de un contacto, una sola vez. */
  const known = new Map<number, { id: string; rows: string; byHand: string; fields: Extract<Correction, { kind: 'field' }>[] }>();
  const several = new Map<string, boolean>();
  const contactOf = ({ contact, rows }: PersonRow) => {
    let common = known.get(contact);
    if (!common) {
      const items = [...new Set(rows.flatMap((row) => touching.get(row) ?? []))];
      common = {
        id: contactId(table, evaluation, contact, several), rows: kind === 'eligible' ? rows.join(' ') : someRows(rows),
        byHand: items.map((item) => describe(table, item)).join('; '), fields: items.filter((item) => item.kind === 'field'),
      };
      known.set(contact, common);
    }
    return common;
  };
  const cellsOf = (person: PersonRow): string[] => {
    const { row } = person;
    const cells = [...table.byRow.get(row)!.cells];
    while (cells.length < width) cells.push('');
    for (const correction of contactOf(person).fields) cells[columns[correction.field]!] = correction.value;
    const answer = answers.get(row);
    if (answer?.unsubscribe !== undefined) cells[columns.unsubscribe!] = answer.unsubscribe ? 'sí' : 'no';
    if (answer?.permission !== undefined) cells[columns.permission!] = answer.permission ? 'sí' : 'no';
    return cells;
  };

  let out = `${table.bom ? '\ufeff' : ''}${line(header)}`;
  if (kind === 'eligible') {
    const contacts = evaluation.rows.filter((row) => row.eligible && row.row === row.contact).sort((a, b) => a.position! - b.position!);
    for (const person of contacts) {
      const { id, rows, byHand } = contactOf(person);
      out += line([...cellsOf(person), id, rows, byHand]);
    }
  } else {
    for (const row of evaluation.rows) {
      const { id, rows, byHand } = contactOf(row);
      out += line([
        ...cellsOf(row), id, String(row.row), rows, row.label,
        row.eligible ? 'sí' : 'no', row.position ? String(row.position) : '', row.cause ? CAUSE_LABELS[row.cause] : '', someRows(row.causeRows), byHand,
      ]);
    }
  }
  return out;
}

// --- Lista -----------------------------------------------------------------------------------------

export type RowSort = 'row' | 'position' | 'name';
const collator = new Intl.Collator('es', { sensitivity: 'base', numeric: true });
/** Filas en el orden elegido y que contienen lo buscado (nombre, correo, empresa o número de fila). */
export function arrange(rows: PersonRow[], sort: RowSort, query: string): PersonRow[] {
  const text = normalize(query);
  const found = text ? rows.filter((row) => String(row.row) === text || normalize(`${row.name} ${row.email} ${row.company}`).includes(text)) : [...rows];
  if (sort === 'position') return found.sort((a, b) => (a.position ?? Infinity) - (b.position ?? Infinity) || a.row - b.row || 0);
  if (sort === 'name') return found.sort((a, b) => Number(!a.name) - Number(!b.name) || collator.compare(a.name, b.name) || a.row - b.row);
  return found;
}
