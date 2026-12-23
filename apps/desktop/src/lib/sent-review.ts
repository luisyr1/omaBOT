// Lo que se envió al bot, para comparar con ello lo que devuelva (#1248). Se guarda junto al borrador, en su propia
// clave (`…:enviado`): así, al cerrar y volver a abrir, lo que la persona tocó después de enviarlo sigue siendo un
// conflicto y no parece un cambio del bot. No forma parte del borrador ni cambia su formato.
import { fingerprint, type LocalStorageLike } from './draft-storage.ts';

/** Más grande que esto no se guarda: el sitio es para los borradores. */
export const SENT_LIMIT = 600_000;
const sentKey = (key: string) => `${key}:enviado`;
/** Huellas de las respuestas ya leídas: las de este envío (`now`) y las de los anteriores (`old`). */
const seenKey = (key: string) => `${key}:revisado`;
const SEEN_LIMIT = 30;
interface Seen { old: string[]; now: string[] }

/**
 * Quita la copia más antigua de lo enviado, de cualquier borrador. Lo llama el guardado cuando un borrador no cabe:
 * lo que la persona escribe va siempre antes. `false` si no queda ninguna.
 */
export function dropOldestSent(target: LocalStorageLike): boolean {
  let oldest: { name: string; at: number } | undefined;
  try {
    for (let i = 0; i < target.length; i++) {
      const name = target.key(i);
      if (!name?.endsWith(':enviado')) continue;
      // Por cómo empieza, y no solo por el nombre: un borrador nunca se toma por una copia.
      const at = /^\{"at":(\d+),"content":/.exec(target.getItem(name)?.slice(0, 60) ?? '')?.[1];
      if (at && (!oldest || Number(at) < oldest.at)) oldest = { name, at: Number(at) };
    }
    if (!oldest) return false;
    target.removeItem(oldest.name);
    return target.getItem(oldest.name) === null;
  } catch { return false; }
}

interface Sent<T> { content: T; replies: string[]; /** Hay más de un envío distinto sin terminar de revisar. */ several: boolean }

export function sentReview<T>(getStorage: () => LocalStorageLike | undefined, valid: (value: unknown) => value is T) {
  let key = '';
  let now: Sent<T> | undefined;
  /** Lo que esta ventana sabe que está guardado. */
  let raw: string | null = null;
  let finished = false;

  const storage = () => { try { return getStorage(); } catch { return undefined; } };
  const stored = () => { try { return storage()?.getItem(sentKey(key)) ?? null; } catch { return null; } };
  function read(): void {
    now = undefined;
    finished = false;
    raw = stored();
    try {
      const value = JSON.parse(raw ?? 'null') as Partial<Sent<unknown>> | null;
      if (value && valid(value.content) && Array.isArray(value.replies) && value.replies.every((id) => typeof id === 'string')) {
        now = { content: value.content, replies: value.replies, several: value.several === true };
      }
    } catch { /* Ilegible: no se sabe qué se envió. */ }
  }
  /** Quita lo guardado, si sigue siendo lo de esta ventana. Aquí se sigue sabiendo. */
  function drop(): void {
    if (raw === null || stored() !== raw) return;
    try { storage()?.removeItem(sentKey(key)); raw = null; } catch { /* Sigue guardado. */ }
  }
  function write(): void {
    drop();
    const text = JSON.stringify({ at: Date.now(), ...now });
    if (text.length > SENT_LIMIT) {
      // Si queda lo de otro envío, al volver se tomaría por este.
      try { storage()?.removeItem(sentKey(key)); } catch { /* Sin almacenamiento no hay nada que quitar. */ }
      return;
    }
    try { storage()?.setItem(sentKey(key), text); raw = text; } catch {
      try { storage()?.removeItem(sentKey(key)); } catch { /* Igual que arriba. */ }
    }
  }

  let seen: Seen = { old: [], now: [] };
  /** Se relee: otra ventana puede haber revisado o enviado algo. */
  function readSeen(): void {
    try {
      const value = JSON.parse(storage()?.getItem(seenKey(key)) ?? 'null') as Partial<Seen> | null;
      const list = (items: unknown) => (Array.isArray(items) ? items.filter((item): item is string => typeof item === 'string') : []);
      if (value) seen = { old: [...new Set([...seen.old, ...list(value.old)])], now: [...new Set([...seen.now, ...list(value.now)])] };
    } catch { /* Vale lo que se sabe en esta ventana. */ }
  }
  function writeSeen(next: Seen): void {
    seen = { old: next.old.slice(-SEEN_LIMIT), now: next.now.slice(-SEEN_LIMIT) };
    try { storage()?.setItem(seenKey(key), JSON.stringify(seen)); } catch { /* Aquí se sigue sabiendo. */ }
  }

  return {
    /** Pasa al borrador `next` y devuelve las respuestas que se esperaban de él. */
    open(next: string): string[] {
      key = next;
      seen = { old: [], now: [] };
      readSeen();
      read();
      return now?.replies ?? [];
    },
    /** Se acaba de enviar `content`. */
    remember(content: T, replies: string[]): void {
      const last = stored();
      // Otra ventana envió algo y sigue sin revisarse.
      const other = last !== null && last !== raw;
      const before = finished ? undefined : now;
      now = { content, replies, several: other || (!!before && (before.several || JSON.stringify(before.content) !== JSON.stringify(content))) };
      finished = false;
      write();
      // Lo leído hasta ahora contestaba a envíos anteriores.
      readSeen();
      if (seen.now.length) writeSeen({ old: [...seen.old, ...seen.now], now: [] });
    },
    /** Lo último enviado, si se conoce. */
    known(): T | undefined { if (!now) read(); return now?.content; },
    /**
     * Contra qué comparar una respuesta. `sure`: se sabe que eso es lo que leyó el bot. Una respuesta pegada puede
     * ser de cualquier envío: con varios pendientes, si otra ventana envió después o si `answer` (la respuesta, ya
     * leída) se revisó antes del último envío, no se sabe.
     */
    base(pasted: boolean, answer: unknown): { content?: T; sure: boolean } {
      if (!now) read();
      readSeen();
      const mark = fingerprint(JSON.stringify(answer));
      const old = pasted && seen.old.includes(mark);
      if (!seen.old.includes(mark) && !seen.now.includes(mark)) writeSeen({ ...seen, now: [...seen.now, mark] });
      const other = pasted && stored() !== null && stored() !== raw;
      return { content: now?.content, sure: !!now && !(pasted && (now.several || other || old)) };
    },
    /** Todo decidido: ya no hace falta guardarlo. */
    finish(): void { finished = true; drop(); },
    /** Vuelve a quedar algo por decidir. Si otra ventana ha enviado entretanto, lo suyo no se toca. */
    reopen(): void { if (now && finished) { finished = false; if (stored() === null) write(); } },
  };
}

export function removeSent(getStorage: () => LocalStorageLike | undefined, key: string): void {
  try { for (const name of [sentKey(key), seenKey(key)]) getStorage()?.removeItem(name); } catch { /* Sin almacenamiento no hay nada que borrar. */ }
}
