// Combina la visibilidad del compositor y la de la webview. El primer evento
// puede llegar mientras sigue en vuelo la respuesta inicial del puente.
export async function trackVisibility(
  page: Pick<Document, 'visibilityState' | 'addEventListener'>,
  listen: (changed: (shown: boolean) => void) => Promise<unknown>,
  snapshot: () => Promise<boolean>,
  changed: (visible: boolean) => void,
) {
  let shown: boolean | undefined;
  let previous: boolean | undefined;
  const sync = () => {
    const visible = shown !== false && page.visibilityState !== 'hidden';
    if (visible !== previous) {
      previous = visible;
      changed(visible);
    }
  };
  page.addEventListener('visibilitychange', sync);
  sync();
  await listen(value => {
    shown = value;
    sync();
  });
  const initial = await snapshot();
  if (shown === undefined) {
    shown = initial;
    sync();
  }
}
