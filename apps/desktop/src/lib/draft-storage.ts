// Guardado local de los borradores de documento, hoja y presentación. Regla única: lo que la persona
// tiene escrito va primero y aparte; el historial, después y solo si cabe. Lo que no se ha podido
// guardar se dice, nunca se da por hecho.

import { dropOldestSent } from './sent-review.ts';

export type LocalStorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem' | 'key' | 'length'>;

/** Cómo se parte un borrador para guardarlo por piezas. Sin `core`, se guarda entero en una clave. */
export interface DraftShape<T> {
  /** Lo imprescindible, sin historial. */
  core?: (draft: T) => T;
  /** Une lo imprescindible con el historial que quedó guardado con el borrador completo. */
  join?: (full: T, core: T) => T;
  /** Cambia cuando cambia el historial: si no, basta con guardar lo imprescindible. */
  heavy?: (draft: T) => string;
  /** Suelta historial antiguo; `null` cuando ya no queda nada que soltar. */
  trim?: (draft: T) => T | null;
  /** ¿Tiene forma de borrador? Lo que no la tiene no se usa, pero tampoco se pisa: se aparta. */
  valid?: (value: unknown) => boolean;
  /** De qué texto de la página salió: solo se mezclan historiales de la misma base. */
  base?: (draft: T) => string;
  /** Número de versión de la página de la que salió. */
  version?: (draft: T) => number;
  /** ¿Dicen lo mismo, historial aparte? */
  same?: (a: T, b: T) => boolean;
  /** ¿Está tal como se abrió, sin nada de la persona? */
  blank?: (draft: T) => boolean;
}

/**
 * `saved`: todo guardado. `trimmed`: guardado tras soltar versiones antiguas. `partial`: el texto está
 * guardado, el historial nuevo no. `failed`: no se ha guardado nada. `conflict`: otra ventana ha
 * guardado después de la última lectura, así que no se escribe encima.
 */
export type SaveState = 'saved' | 'trimmed' | 'partial' | 'failed' | 'conflict';
export interface SaveResult<T> { state: SaveState; draft: T }

const coreKey = (key: string) => `${key}:actual`;
/**
 * Quién guardó por última vez, en qué paso y a partir de qué marca ajena (`3-abc~2-xyz`): así una ventana
 * sabe si otra ha escrito, y si lo hizo sin haber visto lo suyo.
 */
const markKey = (key: string) => `${key}:marca`;
const markId = (mark: string | null) => mark?.split('~')[0] ?? '';

type Stamped<T> = T & { saved?: number; huella?: string };
function parse<T>(raw: string | null, shape: DraftShape<T>): Stamped<T> | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw) as Stamped<T>;
    return typeof value === 'object' && value !== null && (shape.valid?.(value) ?? true) ? value : null;
  } catch { return null; }
}

/** Siempre mide lo mismo: ponerla al día no puede fallar por falta de sitio. */
const NOTHING = '-'.repeat(16);
/**
 * Huella del borrador completo, guardada con lo imprescindible. Las versiones anteriores de la aplicación
 * solo conocen la clave principal: si la huella no coincide, una de ellas ha escrito ahí.
 */
export function fingerprint(raw: string | null): string {
  if (raw === null) return NOTHING;
  let [a, b] = [0x811c9dc5, raw.length];
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    a = Math.imul(a ^ code, 0x01000193);
    b = Math.imul(b ^ code, 0x5bd1e995) + 1;
  }
  return [a, b].map((part) => (part >>> 0).toString(16).padStart(8, '0')).join('');
}

/** Algo guardado que no se pudo leer y se apartó. La huella dice si sigue siendo lo mismo que se enseñó. */
export interface AsideText { name: string; huella: string }
export type AsideRead = { state: 'ok'; text: string; huella: string } | { state: 'missing' } | { state: 'unavailable' };

/** Guarda y recupera un borrador en `key`. `getStorage` puede fallar: hay perfiles sin almacenamiento. */
export function draftStorage<T extends object>(getStorage: () => LocalStorageLike | undefined, key: string, shape: DraftShape<T> = {}) {
  let stamp = 0;
  const writer = Math.random().toString(36).slice(2, 10);
  let seen: string | null = null;
  /** La última marca de otra ventana que se tuvo en cuenta aquí. */
  let parent = '';
  /** Historial que ya está en el borrador completo guardado. */
  let stored: string | null = null;
  /** Huella del borrador completo que esta ventana conoce. */
  let known = NOTHING;
  /** Borrador completo escrito por otra versión de la aplicación, pendiente de que la persona elija. */
  let split: string | null = null;
  /** Claves con algo que no se puede leer. */
  let broken: string[] = [];
  /** Lo que ya se apartó por no poder leerse, de esta página en cualquiera de sus versiones. */
  let aside: AsideText[] = [];

  function storage(): LocalStorageLike | undefined {
    try { return getStorage(); } catch { return undefined; }
  }
  function put(target: LocalStorageLike, name: string, value: string): boolean {
    for (;;) {
      try { target.setItem(name, value); return true; } catch {
        // Un borrador nunca se queda fuera por las copias de lo que se envió al bot, sean de la página que sean.
        if (!dropOldestSent(target)) return false;
      }
    }
  }
  const get = (target: LocalStorageLike, name: string) => { try { return target.getItem(name); } catch { return null; } };

  const mark = (target: LocalStorageLike) => get(target, markKey(key));
  function marked(): boolean {
    const target = storage();
    const now = target ? mark(target) : null;
    return now !== null && now !== seen;
  }
  /**
   * ¿Ha escrito otra ventana encima de lo último de aquí sin haberlo visto? Lo que guarda una tarda un
   * instante en llegar a las demás.
   */
  function overtaken(): boolean {
    const target = storage();
    return !!target && marked() && markId(seen).endsWith(`-${writer}`) && mark(target)?.split('~')[1] !== markId(seen);
  }
  /** ¿Ha guardado otra ventana, u otra versión de la aplicación, desde la última vez que se leyó o se guardó aquí? */
  const foreign = () => split !== null || marked();
  /** ¿Estaba guardado y lo han borrado desde otra ventana? */
  function missing(): boolean {
    const target = storage();
    return !!target && seen !== null && [markKey(key), key, coreKey(key)].every((name) => get(target, name) === null);
  }

  function findAside(target: LocalStorageLike): AsideText[] | undefined {
    const home = key.replace(/:v\d+(-\d+)?$/, '');
    const found: AsideText[] = [];
    try {
      for (let i = 0; i < target.length; i++) {
        const name = target.key(i);
        if (!name?.startsWith(home) || !/^(:v\d+(-\d+)?)?(:actual)?:ilegible(-\d+)?$/.test(name.slice(home.length))) continue;
        found.push({ name, huella: fingerprint(get(target, name)) });
      }
    } catch { return undefined; }
    return found.sort((a, b) => (a.name < b.name ? -1 : 1));
  }

  /** Aparta, sin borrarlo, lo que no se ha podido leer antes de escribir en su sitio. */
  function setAside(target: LocalStorageLike): boolean {
    for (const name of broken) {
      const raw = get(target, name);
      if (raw === null) continue;
      let to = `${name}:ilegible`;
      for (let n = 2; get(target, to) !== null; n++) to = `${name}:ilegible-${n}`;
      try { target.removeItem(name); } catch { return false; }
      if (put(target, to, raw)) continue;
      put(target, name, raw);
      return false;
    }
    if (broken.length) {
      known = fingerprint(get(target, key));
      const found = findAside(target);
      if (found) aside = found;
    }
    broken = [];
    return true;
  }

  function write(target: LocalStorageLike, name: string, raw: string): boolean {
    if (!put(target, name, raw)) return false;
    const own = `${stamp}-${writer}~${parent}`;
    if (put(target, markKey(key), own)) seen = own;
    return true;
  }
  const writeCore = (target: LocalStorageLike, draft: T) => write(target, coreKey(key), JSON.stringify({ ...shape.core!(draft), saved: stamp, huella: known }));
  function writeFull(target: LocalStorageLike, draft: T): boolean {
    const raw = JSON.stringify({ ...draft, saved: stamp });
    if (!write(target, key, raw)) return false;
    known = fingerprint(raw);
    stored = shape.heavy?.(draft) ?? null;
    if (shape.core) writeCore(target, draft);
    return true;
  }

  /** Lo último guardado, como JSON del borrador entero, o `null` si no hay nada que se pueda leer. */
  function read(): string | null {
    const target = storage();
    stored = split = null;
    broken = [];
    if (target) {
      const found = findAside(target);
      if (found) aside = found;
    }
    if (!target) return null;
    seen = mark(target);
    parent = markId(seen);
    const raw = get(target, key);
    const rawCore = shape.core ? get(target, coreKey(key)) : null;
    known = fingerprint(raw);
    const [full, core] = [parse(raw, shape), parse(rawCore, shape)];
    if (raw && !full) broken.push(key);
    if (rawCore && !core) broken.push(coreKey(key));
    stamp = Math.max(core?.saved ?? 0, full?.saved ?? 0);
    if (!core) return full ? raw : null;
    const { huella, ...rest } = core;
    const text = rest as unknown as T;
    if (!full) return JSON.stringify(text);
    const related = !shape.base || shape.base(full) === shape.base(text);
    const joined = () => JSON.stringify(related && shape.join ? shape.join(full, text) : text);
    // Lo imprescindible se guarda más a menudo: si nadie más ha tocado el completo, es lo más nuevo.
    if (huella === undefined ? (core.saved ?? 0) >= (full.saved ?? 0) : huella === known) return joined();
    if (related && shape.same?.(full, text)) return joined();
    if (shape.blank?.(full)) return JSON.stringify(text);
    if (shape.blank?.(text)) return raw;
    split = raw;
    return JSON.stringify(text);
  }

  return {
    foreign, missing, overtaken, read,
    /** ¿La otra copia viene de otra versión de la aplicación? */
    split: () => split !== null,
    /** ¿Había algo guardado que no se ha podido leer? */
    damaged: () => broken.length > 0,
    /** Lo apartado por no poder leerse; siempre la misma lista mientras no cambie. */
    aside: () => aside,
    /** Lo apartado, tal como se guardó. */
    asideText(items: AsideText[]): AsideRead {
      const target = storage();
      if (!target) return { state: 'unavailable' };
      const texts: string[] = [];
      try {
        for (const { name } of items) {
          const text = target.getItem(name);
          if (text === null) return { state: 'missing' };
          texts.push(text);
        }
      } catch { return { state: 'unavailable' }; }
      const text = texts.join('\n\n');
      return { state: 'ok', text, huella: fingerprint(text) };
    },
    /** Borra lo apartado que se enseñó. Si otra ventana ha puesto algo distinto en su sitio, eso no se toca. */
    dropAside(items: AsideText[]): boolean {
      const target = storage();
      if (!target) return false;
      for (const { name, huella } of items) {
        const raw = get(target, name);
        if (raw === null || fingerprint(raw) !== huella) continue;
        try { target.removeItem(name); } catch { return false; }
      }
      const found = findAside(target);
      if (!found) return false;
      aside = found;
      return items.every(({ name }) => !found.some((item) => item.name === name));
    },
    /** Las copias guardadas distintas de la que se tiene delante, de más antigua a más nueva. */
    others(): string[] {
      const own = !marked() && split !== null ? split : null;
      const first = read();
      return (own !== null ? [own] : [first, split]).filter((raw) => raw !== null);
    },

    /**
     * Guarda, salvo que otra ventana haya escrito antes; `over` es que la persona ya lo ha resuelto.
     * `quiet` no aparta el historial para probar: si no cabe, no se ha tocado nada.
     */
    save(draft: T, over = false, quiet = false): SaveResult<T> {
      const target = storage();
      if (!target) return { state: 'failed', draft };
      if (missing()) {
        [seen, stored, known, split] = [null, null, NOTHING, null];
      }
      const heavy = shape.heavy?.(draft) ?? null;
      const history = () => heavy === null || heavy !== stored;
      if (!over && !foreign() && history()) {
        // Otra versión de la aplicación escribe sin dejar marca: se nota en el borrador completo.
        const raw = get(target, key);
        if (raw !== null && fingerprint(raw) !== known) {
          const full = parse(raw, shape);
          if (!full) broken = [...new Set([...broken, key])];
          else if (!shape.blank?.(full)) split = raw;
        }
      }
      if (foreign()) {
        if (!over) return { state: 'conflict', draft };
        if (marked()) parent = markId(mark(target));
        stamp = Math.max(stamp, Number.parseInt(mark(target) ?? '0', 10) || 0);
        stored = null;
      }
      if (!setAside(target)) return { state: 'failed', draft };
      stamp += 1;
      if (!shape.core) {
        if (!writeFull(target, draft)) return { state: 'failed', draft };
        split = null;
        return { state: 'saved', draft };
      }

      let freed = false;
      if (!writeCore(target, draft)) {
        if (quiet) return { state: 'failed', draft };
        // No cabe ni el texto: el historial guardado le deja su sitio.
        const [old, before] = [get(target, key), known];
        try { target.removeItem(key); } catch { /* Se intenta igual. */ }
        freed = true;
        known = NOTHING;
        if (!writeCore(target, draft)) {
          if (old !== null) put(target, key, old);
          known = before;
          return { state: 'failed', draft };
        }
      }
      split = null;
      if (!freed && !history()) return { state: 'saved', draft };
      for (let current: T | null = draft; current; current = shape.trim?.(current) ?? null) {
        if (writeFull(target, current)) return { state: current === draft ? 'saved' : 'trimmed', draft: current };
      }
      stored = null;
      return { state: 'partial', draft };
    },

    /** El texto está guardado y el historial no: lo vuelve a intentar sin tocar nada si no cabe. */
    refill(draft: T): SaveState {
      const target = storage();
      if (!target || foreign() || missing()) return 'partial';
      stamp += 1;
      return writeFull(target, draft) ? 'saved' : 'partial';
    },
  };
}
export type DraftStorage<T extends object> = ReturnType<typeof draftStorage<T>>;

/** Borra un borrador guardado entero. Solo cuando la persona lo pide o no tiene nada suyo. */
export function removeDraft(getStorage: () => LocalStorageLike | undefined, key: string): void {
  try {
    const target = getStorage();
    for (const name of [key, coreKey(key), markKey(key)]) target?.removeItem(name);
  } catch { /* Sin almacenamiento no hay nada que borrar. */ }
}

/**
 * De qué es un borrador guardado respecto a la página abierta: de esta versión, con algo de la persona
 * (`same`) o tal como se abrió (`blank`); de otra (`other`); o nada que ofrecer (`none`).
 */
export type DraftKin = 'same' | 'blank' | 'other' | 'none';

/**
 * Una versión anterior de la aplicación guarda siempre en la clave principal: si la página ya va por otra
 * versión, ahí está ahora el borrador de la nueva y en `:actual` el de la anterior. Cada uno, a su clave.
 */
function separate<T extends object>(target: LocalStorageLike, key: string, shape: DraftShape<T>): void {
  const raw = target.getItem(key);
  const rawCore = target.getItem(coreKey(key));
  const [full, core] = [parse(raw, shape), parse(rawCore, shape)];
  if (!full || !core || !shape.base || core.huella === undefined || core.huella === fingerprint(raw) || shape.base(full) === shape.base(core)) return;
  const wanted = `${key}:v${shape.version?.(core) ?? 0}`;
  let name = wanted;
  for (let n = 2; [name, coreKey(name)].some((taken) => target.getItem(taken) !== null); n++) name = `${wanted}-${n}`;
  // Se quita antes de ponerlo en su sitio nuevo: con el almacenamiento lleno no cabrían los dos.
  target.removeItem(coreKey(key));
  try { target.setItem(coreKey(name), rawCore!); } catch { target.setItem(coreKey(key), rawCore!); }
}

/**
 * Dónde se guarda el borrador de esta versión de la página y qué otros hay, de la más nueva a la más
 * antigua. Cuando el bot publica una versión nueva, el borrador de la anterior se queda donde estaba: el
 * de la nueva va en su propia clave (`…:v6`), así que ninguno pisa al otro. `extra` son claves con algo
 * que aún no está en el almacenamiento.
 */
export function draftSlots<T extends object>(getStorage: () => LocalStorageLike | undefined, key: string, version: number, kin: (key: string) => DraftKin, shape: DraftShape<T> = {}, extra: string[] = []): { home: string; others: string[] } {
  const own = `${key}:v${version}`;
  const names: string[] = [];
  const add = (name: string | null) => {
    const versioned = name?.match(/^(.*:v\d+(?:-\d+)?)(?::(?:actual|marca))?$/)?.[1];
    if (versioned?.startsWith(`${key}:v`) && /^\d+(-\d+)?$/.test(versioned.slice(key.length + 2)) && !names.includes(versioned)) names.push(versioned);
  };
  extra.forEach(add);
  try {
    const target = getStorage();
    if (target) separate(target, key, shape);
    for (let i = 0; target && i < target.length; i++) add(target.key(i));
  } catch { /* Sin almacenamiento solo cuenta lo que hay en memoria. */ }
  const [first, mine] = [kin(key), names.includes(own) ? kin(own) : null];
  const home = mine === 'same' ? own : first === 'same' ? key : mine !== null || first === 'other' ? own : key;
  const number = (name: string) => Number.parseInt(name.slice(key.length + 2), 10);
  const others = [...names.sort((a, b) => number(b) - number(a)), key]
    .filter((name) => name !== home && ['same', 'other'].includes(kin(name)));
  return { home, others };
}

/**
 * Avisa cuando otra ventana guarda o borra el borrador `key()`, y con `room` cuando libera sitio. Devuelve la
 * función para dejar de escuchar.
 */
export function onDraftSaved(key: () => string, run: () => void, room: () => void = () => {}): () => void {
  const listen = (event: StorageEvent) => {
    if (event.key === null || event.key === markKey(key())) run();
    else if ((event.newValue?.length ?? 0) < (event.oldValue?.length ?? 0)) room();
  };
  window.addEventListener('storage', listen);
  return () => window.removeEventListener('storage', listen);
}
