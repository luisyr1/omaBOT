// Foto de las pasarelas al conectar y reconectar (#522), sin Svelte para probarla con node.
//
// `store.gateways` se alimenta con `gateway_changed`, pero esos eventos solo llegan cuando
// algo cambia: una pasarela que ya estaba en error al abrir la app no avisaría nunca. Al
// conectar se pide `gateway_status` y se combina con lo que haya llegado en vivo mientras.

/** Una petición de foto en curso; `live` son las pasarelas que han cambiado durante ella. */
export interface GatewayRequest {
  readonly live: Set<string>;
}

/** Combina la foto con el estado actual: manda la foto (lo que no trae desaparece, también
 * un error antiguo), salvo las pasarelas que han cambiado en vivo durante la petición, que
 * son al menos igual de recientes. */
export function mergeGatewaySnapshot<T extends { kind: string }>(
  current: Readonly<Record<string, T>>,
  snapshot: readonly T[],
  live: ReadonlySet<string>,
): Record<string, T> {
  const out: Record<string, T> = {};
  for (const g of snapshot) out[g.kind] = g;
  for (const kind of live) {
    const g = current[kind];
    if (g) out[kind] = g;
  }
  return out;
}

/** Ordena las fotos frente a los eventos en vivo y frente a reconexiones. Solo cuenta la
 * última petición: una que termina tarde, tras otra más nueva, se descarta. */
export class GatewaySync {
  #request: GatewayRequest | null = null;

  /** Empieza una petición de foto. */
  begin(): GatewayRequest {
    const r = { live: new Set<string>() };
    this.#request = r;
    return r;
  }

  /** Ha llegado `gateway_changed` de esta pasarela. */
  live(kind: string) {
    this.#request?.live.add(kind);
  }

  /** Aplica la foto si la petición sigue vigente; si no, `null` (no hay que tocar nada). */
  settle<T extends { kind: string }>(r: GatewayRequest, current: Readonly<Record<string, T>>, snapshot: readonly T[]): Record<string, T> | null {
    if (this.#request !== r) return null;
    this.#request = null;
    return mergeGatewaySnapshot(current, snapshot, r.live);
  }

  /** La petición falló: deja de seguirla. Lo que haya llegado en vivo se queda, porque es
   * de esta conexión. */
  abandon(r: GatewayRequest) {
    if (this.#request === r) this.#request = null;
  }

  /** Se perdió la conexión: olvida la petición en curso y devuelve el estado vacío con el
   * que hay que sustituir el anterior. Lo de la conexión perdida no vale para la siguiente
   * (una pasarela puede haberse recuperado o caído mientras). */
  lost<T>(): Record<string, T> {
    this.#request = null;
    return {};
  }
}
