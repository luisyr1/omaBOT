// Paleta de órdenes (Ctrl+K, #130) y atajos de teclado: la lógica sin interfaz.
// La búsqueda en las conversaciones la hace el daemon (FTS5, #129); aquí solo se ordena lo
// que la app ya tiene a mano (bots, canales, rutinas, ajustes y acciones).

/** Grupo de la paleta, en el orden en que se muestran. */
export type PaletteSection = 'bots' | 'channels' | 'actions' | 'settings' | 'routines';

export const SECTION_LABELS: Record<PaletteSection, string> = {
  bots: 'Bots',
  channels: 'Canales',
  actions: 'Acciones',
  settings: 'Ajustes',
  routines: 'Rutinas',
};

const SECTION_ORDER: PaletteSection[] = ['bots', 'channels', 'actions', 'settings', 'routines'];

export interface PaletteItem {
  id: string;
  section: PaletteSection;
  label: string;
  /** Texto secundario (rol, descripción, instrucción…). */
  hint?: string;
  /** Más palabras que encuentran este elemento (no se muestran). */
  keywords?: string;
  /** Atajo de teclado que hace lo mismo, para mostrarlo. */
  shortcut?: string;
  /** Sube en la lista (p. ej. bots con mensajes sin leer). */
  boost?: number;
  /** Para cosas en marcha: antes de hacerlo se pregunta. */
  confirm?: { title: string; detail: string; accept: string };
  run: () => void;
}

/** Minúsculas y sin tildes, para comparar. */
export function fold(s: string): string {
  return s
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLowerCase();
}

/**
 * Cuánto se parece `text` a `query` (más es mejor), o `null` si no casa. Sin tildes ni
 * mayúsculas. Gana, por este orden: igual, empieza por, una palabra empieza por, contiene y,
 * por último, las letras en orden (con premio por seguidas y por inicio de palabra).
 */
export function fuzzyScore(query: string, text: string): number | null {
  const q = fold(query.trim());
  if (!q) return 0;
  const t = fold(text);
  if (t === q) return 1000;
  if (t.startsWith(q)) return 900 - Math.min(t.length - q.length, 99);
  const words = t.split(/[^\p{L}\p{N}]+/u);
  if (words.some((w) => w.startsWith(q))) return 800 - Math.min(t.length, 99);
  const at = t.indexOf(q);
  if (at >= 0) return 700 - Math.min(at, 99);
  // Letras en orden.
  let score = 0;
  let ti = 0;
  let prev = -2;
  for (const ch of q) {
    if (ch === ' ') continue;
    const found = t.indexOf(ch, ti);
    if (found < 0) return null;
    if (found === prev + 1) score += 8;
    if (found === 0 || /[^\p{L}\p{N}]/u.test(t[found - 1])) score += 6;
    score += 1;
    prev = found;
    ti = found + 1;
  }
  return Math.min(score, 500) - Math.min(t.length, 99) / 10;
}

/** Lo que solo casa por letras sueltas en orden queda por debajo (ver `fuzzyScore`). */
const LITERAL_SCORE = 600;

/**
 * Puntuación de un elemento: la mejor entre su etiqueta, su pista y sus palabras clave. En lo que
 * no es la etiqueta no valen las letras sueltas: «piñones» casaba con las palabras de «Parar todo».
 */
export function itemScore(query: string, item: PaletteItem): number | null {
  const label = fuzzyScore(query, item.label);
  const others = [item.keywords, item.hint]
    .filter((s): s is string => !!s)
    .map((s) => fuzzyScore(query, s))
    .filter((s): s is number => s !== null && s >= LITERAL_SCORE)
    // Lo que no es la etiqueta cuenta menos.
    .map((s) => s / 2);
  const all = [label, ...others].filter((s): s is number => s !== null);
  if (!all.length) return null;
  return Math.max(...all) + (item.boost ?? 0);
}

/** ¿El elemento contiene la consulta tal cual, no solo sus letras sueltas? */
export function matchesLiterally(query: string, item: PaletteItem): boolean {
  return [item.label, item.keywords, item.hint].some((s) => (s ? (fuzzyScore(query, s) ?? 0) >= LITERAL_SCORE : false));
}

/**
 * Los elementos que casan con `query`, agrupados por sección (en el orden fijo de las
 * secciones) y, dentro de cada una, del que mejor casa al que peor. Sin consulta, el orden de
 * entrada. Como mucho `perSection` por sección.
 */
export function rank(items: PaletteItem[], query: string, perSection = 6): PaletteItem[] {
  const scored = items
    .map((item, i) => ({ item, i, score: itemScore(query, item) }))
    .filter((x): x is { item: PaletteItem; i: number; score: number } => x.score !== null);
  const out: PaletteItem[] = [];
  for (const section of SECTION_ORDER) {
    const inSection = scored
      .filter((x) => x.item.section === section)
      .sort((a, b) => (query.trim() ? b.score - a.score : 0) || (b.item.boost ?? 0) - (a.item.boost ?? 0) || a.i - b.i)
      .slice(0, perSection)
      .map((x) => x.item);
    out.push(...inSection);
  }
  return out;
}

/** La consulta busca en las conversaciones: dos letras o más, o algo entre comillas. */
export function wantsFullText(query: string): boolean {
  const q = query.trim();
  return q.startsWith('"') ? q.replace(/"/g, '').trim().length > 0 : [...q].length >= 2;
}

// ── Atajos ──

export interface Shortcut {
  keys: string;
  what: string;
}

export const SETTINGS_SHORTCUT = 'Ctrl+,';

/** La hoja de atajos (Ctrl+/). En Linux se escriben «Ctrl», «Alt» y «Mayús», no símbolos. */
export const SHORTCUTS: Shortcut[] = [
  { keys: 'Ctrl+K', what: 'Paleta: ir a un bot, canal, rutina o ajuste, hacer algo o buscar en las conversaciones' },
  { keys: 'Ctrl+1 … Ctrl+9', what: 'Ir al bot 1–9 (el principal y luego el equipo, como en la barra)' },
  { keys: 'Ctrl+/  o  ?', what: 'Esta hoja de atajos' },
  { keys: 'Alt+N', what: 'Te necesita: preguntas, aprobaciones y PR listos' },
  { keys: SETTINGS_SHORTCUT, what: 'Abrir Ajustes' },
  { keys: 'Esc', what: 'Cerrar la paleta o la hoja; en el chat, dos veces seguidas, parar al bot ocupado y lo que encargó' },
  { keys: 'Enter', what: 'Enviar (Mayús+Enter: salto de línea)' },
  { keys: 'Ctrl+Enter', what: 'Con el bot ocupado: dirigir el turno en curso' },
  { keys: '↑ ↓  o  Ctrl+P Ctrl+N', what: 'Moverse por la paleta; Enter elige' },
];

/** Qué hace una pulsación en cualquier sitio de la app (sin contar la propia paleta). */
export type GlobalKey =
  | { kind: 'palette' }
  | { kind: 'help' }
  | { kind: 'bot'; index: number }
  | { kind: 'inbox' }
  | { kind: 'settings' }
  | null;

export interface KeyLike {
  key: string;
  code?: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

/**
 * Atajo global de una pulsación. `typing`: el foco está en un campo de texto (allí `?` es
 * texto, no la hoja de atajos). Ctrl+/ vale con cualquier distribución: en la española «/»
 * va con Mayús.
 */
export function globalKey(e: KeyLike, typing: boolean): GlobalKey {
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && !e.altKey && e.key.toLowerCase() === 'k') return { kind: 'palette' };
  if (ctrl && !e.altKey && (e.key === '/' || e.code === 'Slash')) return { kind: 'help' };
  if (ctrl && !e.altKey && !e.shiftKey) {
    if (e.key === ',') return { kind: 'settings' };
    const m = /^(?:Digit|Numpad)([1-9])$/.exec(e.code ?? '') ?? /^([1-9])$/.exec(e.key);
    if (m) return { kind: 'bot', index: Number(m[1]) - 1 };
  }
  if (e.altKey && !ctrl && e.key.toLowerCase() === 'n') return { kind: 'inbox' };
  if (!typing && !ctrl && !e.altKey && e.key === '?') return { kind: 'help' };
  return null;
}
