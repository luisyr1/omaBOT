// Cerrar la ventana de escritorio con un borrador sin guardar (#1573). Con alguien escuchando, Tauri ya no
// cierra por su cuenta y espera a esta página: por eso solo se escucha mientras hay algo pendiente, y ante
// cualquier fallo la ventana se cierra. Cerrar la principal cierra la aplicación; no se esconde en la bandeja.

export interface ClosableWindow {
  onCloseRequested: (handler: (event: { preventDefault: () => void }) => void | Promise<void>) => Promise<() => void>;
  destroy: () => Promise<void>;
}
export interface CloseGuardOptions {
  window: () => ClosableWindow;
  /** ¿Queda algo sin guardar? */
  pending: () => boolean;
  /** Último intento de guardarlo. */
  save: () => void;
  /** Pregunta a la persona. `false` si no se ha podido enseñar la pregunta. */
  ask: () => boolean;
  /** No se ha podido cerrar desde aquí: la próxima vez cierra el sistema. */
  stuck?: () => void;
  /** Lo que se sigue escuchando sin nada pendiente: al teclear, lo pendiente va y viene. */
  linger?: number;
  /** Lo que se espera a que la ventana se cierre. */
  patience?: number;
}

export function closeGuard({ window: target, pending, save, ask, stuck, linger = 2000, patience = 3000 }: CloseGuardOptions) {
  let unlisten: (() => void) | undefined;
  let starting = false;
  /** Ya no se frena más: o se está cerrando o no se ha podido. */
  let done = false;
  let calm: ReturnType<typeof setTimeout> | undefined;

  function release() {
    clearTimeout(calm);
    calm = undefined;
    const stop = unlisten;
    unlisten = undefined;
    try { stop?.(); } catch { /* La ventana ya no está. */ }
  }

  /** Cierra la ventana. Si no se puede, deja de escuchar para que la cierre el sistema. */
  async function leave(): Promise<void> {
    done = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([target().destroy(), new Promise((_, fail) => { timer = setTimeout(() => fail(new Error('sin respuesta')), patience); })]);
    } catch {
      release();
      try { stuck?.(); } catch { /* Solo era un aviso. */ }
    } finally { clearTimeout(timer); }
  }

  async function requested(event: { preventDefault: () => void }): Promise<void> {
    // Siempre se cierra desde `leave`: si lo hiciera Tauri y fallara, nadie dejaría de escuchar.
    event.preventDefault();
    let stay = false;
    try {
      if (!done) {
        if (pending()) save();
        stay = pending() && ask();
      }
    } catch { stay = false; }
    if (!stay) await leave();
  }

  /** Hay que llamarla cada vez que puede haber cambiado lo pendiente. */
  function update(): void {
    if (done) return;
    if (!pending()) {
      if (unlisten) calm ??= setTimeout(() => { calm = undefined; if (!pending()) release(); }, linger);
      return;
    }
    clearTimeout(calm);
    calm = undefined;
    if (unlisten || starting) return;
    starting = true;
    // Si no se puede escuchar, la ventana se cierra como siempre.
    void (async () => target().onCloseRequested(requested))().then((stop) => {
      unlisten = stop;
      starting = false;
      if (done) release();
      else update();
    }, () => { starting = false; });
  }

  return { update, leave, stop() { done = true; release(); } };
}
