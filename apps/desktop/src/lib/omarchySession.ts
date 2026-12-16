/** Sigue el tema solo durante la sesión activa de esta ventana. */
export function omarchySession(
  listen: (receive: (id: number, value: unknown) => void) => Promise<() => void>,
  follow: (active: boolean, session: number) => Promise<unknown>,
  apply: (value: unknown) => void,
) {
  let generation = 0;
  let unlisten: (() => void) | undefined;
  return async (active: boolean) => {
    const id = ++generation;
    unlisten?.();
    unlisten = undefined;
    let received = false;
    try {
      if (!active) {
        await follow(false, id);
        return;
      }
      const off = await listen((session, value) => {
        if (id === generation && session === id) {
          received = true;
          apply(value);
        }
      });
      if (id !== generation) {
        off();
        return;
      }
      unlisten = off;
      await follow(true, id);
    } catch {
      if (active && id === generation && !received) {
        unlisten?.();
        unlisten = undefined;
        apply(null);
      }
    }
  };
}
