import { NO_FILTERS, type Filters } from './complements';
import type { GatewayKind } from './types';

/** Búsqueda de complementos: sobrevive a consultar una conexión y volver. No se guarda en disco. */
export const finder = $state({
  filters: { ...NO_FILTERS } as Filters,
  opened: {} as Record<string, boolean>,
  /** Última ficha desde la que se fue a una conexión. */
  last: null as string | null,
  /** Pasarela que debe enseñar la vista «Pasarelas» al abrirse desde una ficha. */
  gateway: null as GatewayKind | null,
  /** Se vuelve desde una pasarela: el foco va a `last`. */
  returning: false,
  /** Ficha abierta desde un paquete; se conserva aunque los filtros no la incluyan. */
  packageEntry: null as string | null,
  packageContext: null as { packId: string; complementId: string } | null,
});
