export interface GalleryConnectionEvent {
  state: 'connected' | 'disconnected';
  socket: string;
  error?: string;
  retry_in_ms?: number;
}

/** Enlace falso de la galería: un corte por ensayo y eventos reales para el store de la app. */
export function createGalleryConnection(
  initiallyConnected: boolean,
  cutOnNextCreate: boolean,
  emit: (event: GalleryConnectionEvent) => Promise<void>,
) {
  let connected = initiallyConnected;
  let cutPending = cutOnNextCreate;
  return {
    get connected() { return connected; },
    async cutAfterCreate() {
      if (!cutPending) return false;
      cutPending = false;
      connected = false;
      await emit({ state: 'disconnected', socket: 'simulado', error: 'Conexión ficticia cerrada', retry_in_ms: 3000 });
      return true;
    },
    /** Corte a mano, sin alta de por medio. */
    async disconnect() {
      if (!connected) return;
      connected = false;
      await emit({ state: 'disconnected', socket: 'simulado', error: 'Conexión ficticia cerrada', retry_in_ms: 3000 });
    },
    async reconnect() {
      if (connected) return;
      connected = true;
      await emit({ state: 'connected', socket: 'simulado' });
    },
  };
}
