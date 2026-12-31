// Lleva el borrador abierto de un editor: guarda lo que cambia, se entera de lo que hacen otras ventanas y
// no deja cerrar ni cambiar de borrador sin decir qué falta por guardar. Lo usan documento, hoja y presentación.
import { draftStorage, onDraftSaved, type AsideRead, type AsideText, type DraftShape, type DraftStorage, type LocalStorageLike, type SaveState } from './draft-storage.ts';

/** Lo que la persona tiene que saber del guardado. */
export interface DraftView {
  state: SaveState;
  /** Versiones antiguas que se han quitado para poder guardar. */
  dropped: number;
  /** Se acaba de poner al día con lo guardado en otra ventana. */
  synced: boolean;
  /** Otra ventana lo ha borrado; aquí sigue a la vista. */
  gone: boolean;
  /** La otra copia la escribió otra versión de la aplicación, no otra ventana. */
  split: boolean;
  /** Había un borrador guardado que no se puede leer. */
  damaged: boolean;
  /** Textos apartados individualmente para copiarlos o descartarlos. */
  aside?: { items: { id: string; read: () => AsideRead; /** `false` si cambió o no se pudo quitar. */ discard: () => boolean }[] };
  /** Lo que se ha pedido y no se ha hecho porque hay algo sin guardar. */
  blocked?: 'close' | 'switch';
}
const CALM: DraftView = { state: 'saved', dropped: 0, synced: false, gone: false, split: false, damaged: false };

export interface KeeperOptions<T extends object> {
  getStorage: () => LocalStorageLike | undefined;
  shape: DraftShape<T>;
  get: () => T;
  set: (draft: T) => void;
  show: (view: DraftView) => void;
  /** Borrador que se abre con lo guardado en `key`; si no sirve, uno nuevo. */
  open: (raw: string | null, key: string) => T;
  /** Lo que hay guardado, de la versión que sea, o `null`. */
  parse: (raw: string | null) => T | null;
  /** Deja en el historial del primero lo que solo tiene el segundo. Sin historial, no se da. */
  merge?: (keep: T, other: T, label: string) => T;
  /** Cuántas versiones tiene el historial. */
  count?: (draft: T) => number;
}

/**
 * Lo que no se pudo guardar de un borrador cuya vista ya no está (cambiar de canal, volver a la lista). Sigue
 * aquí mientras la aplicación esté abierta y se recupera al volver.
 */
const unsaved = new Map<string, { draft: object; storage: DraftStorage<any>; state: SaveState }>();
/** Por qué no se guardó: otra ventana lo cambió, hay otra copia de otra versión de la aplicación, o no cabe. */
export type UnsavedCause = 'conflict' | 'split' | 'failed';
export interface UnsavedDraft { key: string; cause: UnsavedCause }
export const unsavedDrafts = (): UnsavedDraft[] => [...unsaved].map(([key, { storage, state }]) => ({ key, cause: state !== 'conflict' ? 'failed' : storage.split() ? 'split' : 'conflict' }));
export const unsavedKeys = (): string[] => [...unsaved.keys()];
export const unsavedDraft = (key: string): string | null => {
  const kept = unsaved.get(key);
  return kept ? JSON.stringify(kept.draft) : null;
};
/** Un borrador como texto: la hoja, con tabuladores, y la presentación, por diapositivas. */
function draftText(source: object | undefined): string {
  const draft = source as { markdown?: string; rows?: string[][]; slides?: SlideText[]; approved?: { slide: SlideText }[] } | undefined;
  const cell = (text: string) => (/[\t\r\n"]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text);
  return draft?.markdown ?? draft?.rows?.map((row) => row.map(cell).join('\t')).join('\n')
    ?? slidesText(draft?.slides, draft?.approved);
}
interface SlideText { title: string; elements: { text: string }[]; notes: string }
/** Con las versiones aprobadas que ya no son las del borrador: también se perderían. */
function slidesText(slides: SlideText[] = [], approved: { slide: SlideText }[] = []): string {
  const one = ({ title, elements, notes }: SlideText) => [title, ...elements.map(({ text }) => text), notes && `Notas: ${notes}`].filter(Boolean).join('\n');
  const now = slides.map(one);
  return [...now, ...approved.map(({ slide }) => one(slide)).filter((text) => !now.includes(text)).map((text) => `Versión aprobada:\n${text}`)].join('\n\n');
}
export const unsavedText = (key: string): string => draftText(unsaved.get(key)?.draft);
export const forgetUnsaved = (key: string): void => { if (unsaved.delete(key)) changed(); };
const watchers = new Set<(drafts: UnsavedDraft[]) => void>();
const changed = () => { for (const watcher of watchers) watcher(unsavedDrafts()); touched(); };

/** Editores abiertos: lo suyo también se pierde al cerrar la aplicación, aunque el aviso global no lo cuente. */
interface OpenEditor { key: () => string; draft: () => object; pending: () => boolean; save: () => void }
const editors = new Set<OpenEditor>();
const pendingWatchers = new Set<() => void>();
const touched = () => { for (const watcher of pendingWatchers) watcher(); };
/** Avisa cada vez que puede haber cambiado lo que queda por guardar, con editor o sin él. */
export function watchPending(run: () => void): () => void {
  pendingWatchers.add(run);
  run();
  return () => { pendingWatchers.delete(run); };
}
/** Lo que se perdería al cerrar ahora la aplicación. `open`: su editor está a la vista. */
export const pendingDrafts = (): { key: string; text: () => string; open: boolean }[] => [
  ...[...editors].filter((editor) => editor.pending()).map((editor) => ({ key: editor.key(), text: () => draftText(editor.draft()), open: true })),
  ...[...unsaved].map(([key, { draft }]) => ({ key, text: () => draftText(draft), open: false })),
];
export const hasPending = (): boolean => unsaved.size > 0 || [...editors].some((editor) => editor.pending());
/** Último intento antes de cerrar. */
export function savePending(): void {
  for (const editor of editors) editor.save();
  retryUnsaved();
}
/** Vuelve a intentar guardar lo que quedó sin vista. */
export function retryUnsaved(quiet = false): void {
  const told = () => JSON.stringify(unsavedDrafts());
  const before = told();
  for (const [key, kept] of unsaved) {
    kept.state = kept.storage.save(kept.draft, false, quiet).state;
    if (['saved', 'trimmed'].includes(kept.state)) unsaved.delete(key);
  }
  if (told() !== before) changed();
}

/**
 * Cuida de lo que quedó sin vista mientras la aplicación esté abierta: dice qué queda, lo reintenta al volver
 * a la ventana o cuando se libera sitio, y frena el cierre de la página. Solo escucha: en reposo no hace nada.
 */
export function watchUnsaved(run: (drafts: UnsavedDraft[]) => void): () => void {
  const back = () => { if (unsaved.size && document.visibilityState !== 'hidden') retryUnsaved(); };
  // Lo que hace otra ventana se prueba sin escribir a medias, o dos sin sitio se avisarían sin parar.
  const room = () => { if (unsaved.size) retryUnsaved(true); };
  const warn = (event: BeforeUnloadEvent) => {
    if (!unsaved.size) return;
    retryUnsaved();
    if (unsaved.size) event.preventDefault();
  };
  const stop = onDraftSaved(() => '', room, room);
  watchers.add(run);
  window.addEventListener('focus', back);
  document.addEventListener('visibilitychange', back);
  window.addEventListener('beforeunload', warn);
  run(unsavedDrafts());
  return () => {
    stop();
    watchers.delete(run);
    window.removeEventListener('focus', back);
    document.removeEventListener('visibilitychange', back);
    window.removeEventListener('beforeunload', warn);
  };
}

export interface DraftPlace { key: string; kind: 'documento' | 'hoja' | 'presentación'; channelId: string; pageId?: string }
/** De qué es el borrador guardado en `key` y dónde se abre. */
export function draftPlace(key: string): DraftPlace | undefined {
  const [, name, rest] = /^omabot\.(document|spreadsheet|presentation)-draft\.(?:v1:)?(.+)$/.exec(key) ?? [];
  if (!rest) return undefined;
  if (name === 'presentation') return { key, kind: 'presentación', channelId: rest };
  const [channelId, pageId] = rest.split(':');
  return pageId ? { key, kind: name === 'document' ? 'documento' : 'hoja', channelId, pageId } : undefined;
}

export function draftKeeper<T extends object>(options: KeeperOptions<T>) {
  const { getStorage, shape, get, set, open, parse, merge, count = () => 0 } = options;
  let key = '';
  let storage: DraftStorage<T>;
  /** El último borrador que quedó guardado; si no es el que se ve, falta algo por guardar. */
  let lastSaved: T | undefined;
  let recovered = false;
  let view = CALM;
  const tell = (change: Partial<DraftView>) => {
    const next = { ...view, ...change };
    if ((Object.keys(next) as (keyof DraftView)[]).every((name) => next[name] === view[name])) return;
    view = next;
    options.show(view);
  };
  const pending = () => get() !== lastSaved;
  let asideSeen: AsideText[] = [];
  let asideShown: DraftView['aside'];
  /** Lo que no se puede leer: aún en su sitio (`damaged`) o ya apartado. */
  function unreadable(): Pick<DraftView, 'damaged' | 'aside'> {
    const items = storage.aside();
    if (items !== asideSeen) {
      asideSeen = items;
      asideShown = !items.length ? undefined : { items: items.map((item) => ({
        id: item.name,
        read: () => storage.asideText([item]),
        discard() {
          const discarded = storage.dropAside([item]);
          tell(unreadable());
          // Se ha hecho sitio: quizá ya quepa lo que no cabía.
          if (view.state === 'failed' || view.state === 'partial') refresh();
          return discarded;
        },
      })) };
    }
    return { damaged: storage.damaged(), aside: asideShown };
  }

  /** Prepara el borrador de `next`. Después de ponerlo a la vista hay que llamar a `begin`. */
  function load(next: string): T {
    key = next;
    const kept = unsaved.get(key);
    forgetUnsaved(key);
    recovered = !!kept;
    storage = kept ? kept.storage : draftStorage(getStorage, key, shape);
    return open(kept ? JSON.stringify(kept.draft) : storage.read(), key);
  }
  function begin(): void {
    // Abrirlo no es cambiarlo: solo se guarda cuando hay algo nuevo, para no confundir a otra ventana.
    lastSaved = recovered ? undefined : get();
    tell({ ...CALM, blocked: undefined, state: storage.foreign() ? 'conflict' : 'saved', split: storage.split(), ...unreadable() });
    touched();
  }

  /** Guarda el borrador; si para que quepa hay que soltar versiones, también se quitan de la vista. */
  function persist(over = false, quiet = false): void {
    try { write(over, quiet); } finally { touched(); }
  }
  function write(over: boolean, quiet: boolean): void {
    const draft = get();
    if (draft === lastSaved && !over) return;
    const result = storage.save(draft, over, quiet);
    tell(unreadable());
    if (result.state === 'conflict' || result.state === 'failed') {
      // No se da por guardado: así, si otra ventana guarda, se pregunta en vez de poner lo suyo encima.
      if (over) lastSaved = undefined;
      tell({ state: result.state, split: storage.split() });
      return;
    }
    let { dropped } = view;
    if (result.draft !== draft) {
      dropped += count(draft) - count(result.draft);
      set(result.draft);
    }
    lastSaved = get();
    tell({ state: result.state, dropped, synced: false, gone: false, split: false, blocked: undefined });
  }

  /**
   * Se pone al día con el almacenamiento: lo que ha guardado o borrado otra ventana, y lo que aquí no cabía.
   * Con `quiet` (avisos de otras ventanas) un intento fallido no escribe nada: si no, dos ventanas sin sitio
   * se avisarían la una a la otra sin parar.
   */
  function refresh(quiet = false): void {
    if (!quiet && unsaved.size) retryUnsaved();
    if (storage.missing()) {
      if (pending()) persist(false, quiet);
      else tell({ gone: true });
    } else if (storage.foreign()) {
      // Una elección pendiente al abrir ya está a la vista.
      if (view.state === 'conflict') return;
      if (view.state === 'partial' || storage.overtaken()) lastSaved = undefined;
      if (pending()) { tell({ state: 'conflict', split: storage.split() }); return; }
      const theirs = parse(storage.others()[0] ?? null);
      if (!theirs) return;
      set(theirs);
      lastSaved = get();
      tell({ state: storage.foreign() ? 'conflict' : 'saved', split: storage.split(), synced: true, gone: false });
    } else if (pending()) persist(false, quiet);
    else if (view.state === 'partial') tell({ state: storage.refill(get()) });
  }

  /** La persona elige con cuál se queda; el otro pasa al historial, si lo hay. */
  function settle(mine: boolean): void {
    const [here, away] = view.split ? ['Lo que había en esta copia', 'Lo que había en la otra copia'] : ['Lo que había en esta ventana', 'Lo que había en la otra ventana'];
    const others = storage.others().map(parse).filter((draft) => draft !== null);
    const theirs = others.at(-1);
    if (mine || !theirs) {
      if (merge) set(others.reduce((keep, other) => merge(keep, other, away), get()));
    } else {
      set(merge ? merge(others.slice(0, -1).reduce((keep, other) => merge(keep, other, away), theirs), get(), here) : theirs);
    }
    persist(true);
  }

  /** ¿Se puede dejar este borrador? Si queda algo sin guardar, no, y se dice. */
  function leave(why: 'close' | 'switch'): boolean {
    persist();
    if (!pending()) return true;
    tell({ blocked: why });
    return false;
  }

  /** Escucha a las otras ventanas y a que pueda haber sitio. Devuelve cómo dejarlo, que guarda por última vez. */
  function listen(): () => void {
    // Se espera un poco: lo que otra ventana acaba de guardar tarda en verse aquí, y eso va antes.
    let soon: ReturnType<typeof setTimeout> | undefined;
    const later = (run: () => void) => { clearTimeout(soon); soon = setTimeout(run, 400); };
    const back = () => { if (document.visibilityState !== 'hidden') later(() => { retryUnsaved(); refresh(); }); };
    const room = () => { if (view.state === 'failed' || view.state === 'partial') later(() => refresh(true)); };
    const hide = () => persist();
    const warn = (event: BeforeUnloadEvent) => {
      persist();
      if (pending() || unsaved.size) event.preventDefault();
    };
    const stop = onDraftSaved(() => key, () => refresh(true), room);
    window.addEventListener('focus', back);
    window.addEventListener('pageshow', back);
    document.addEventListener('visibilitychange', back);
    window.addEventListener('pagehide', hide);
    window.addEventListener('beforeunload', warn);
    const editor: OpenEditor = { key: () => key, draft: get, pending, save: () => persist() };
    editors.add(editor);
    touched();
    return () => {
      stop();
      clearTimeout(soon);
      window.removeEventListener('focus', back);
      window.removeEventListener('pageshow', back);
      document.removeEventListener('visibilitychange', back);
      window.removeEventListener('pagehide', hide);
      window.removeEventListener('beforeunload', warn);
      release();
      editors.delete(editor);
      touched();
    };
  }
  /** La vista se cierra: lo que no se haya podido guardar se queda en memoria. */
  function release(): void {
    persist();
    if (!pending()) return;
    unsaved.set(key, { draft: get(), storage, state: view.state });
    changed();
  }

  /** Acaba de cambiar y aún no se ha guardado: se espera a que la persona pare de teclear. */
  return { touch: touched, load, begin, persist, refresh, settle, leave, listen, release, view: () => view };
}
