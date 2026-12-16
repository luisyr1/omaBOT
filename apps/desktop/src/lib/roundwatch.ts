// RONDA.md desde el editor del agente (#412): qué vigilar en sus rondas, además de las señales
// de omaBOT. Se guarda con `set_round` y la versión leída (`watch_base`): si el fichero ha
// cambiado entre medias (a mano, con `omabot ronda config --vigila` u otra ventana), el daemon
// responde con un conflicto y no pisa nada. La lógica, sin interfaz.
//
// Es la vía de la persona: las rutas protegidas (#343) impiden que un bot escriba su RONDA.md
// desde un turno, pero esto no pasa por el puente de permisos.

/** Lo justo de `RoundInfo` para saber si RONDA.md ha cambiado. */
export interface WatchFile {
  watch: string;
  watch_version?: string;
}

/** Tamaño máximo de RONDA.md (bytes UTF-8), como `MAX_ROUND_FILE_BYTES` del daemon. */
export const MAX_ROUND_FILE_BYTES = 4 * 1024;

/** Lo que dice el daemon cuando RONDA.md ha cambiado desde que se leyó. */
const CONFLICT_MARK = 'ha cambiado desde que lo abriste';

/** ¿Es este error el conflicto de versión de RONDA.md? */
export function isWatchConflict(err: unknown): boolean {
  return String(err).includes(CONFLICT_MARK);
}

/**
 * Cómo está lo que se edita frente a lo leído (`loaded`) y a lo último que se sabe del daemon
 * (`live`, del evento `round_changed`). `dirty`: hay cambios sin guardar. `outdated`: el
 * fichero ha cambiado fuera desde que se leyó; guardar daría conflicto.
 */
export function watchStatus(
  text: string,
  loaded: WatchFile,
  live?: WatchFile | null,
): { dirty: boolean; outdated: boolean } {
  const dirty = text !== loaded.watch;
  const outdated =
    !!live &&
    (live.watch_version && loaded.watch_version
      ? live.watch_version !== loaded.watch_version
      : live.watch !== loaded.watch);
  return { dirty, outdated };
}
