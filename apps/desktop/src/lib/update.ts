import { get, writable } from 'svelte/store';

// Campos de la comprobación v1 que usa la vista.
export interface UpdateOffer {
  status: 'available';
  can_install: boolean;
  /** Por qué esta instalación no se puede actualizar así. Una CLI anterior no lo manda. */
  blocked?: 'no_service' | 'incomplete_service';
  origin: { channel: string; url: string; branch: string };
  installed: { version: string; sha: string };
  candidate: { version: string; sha: string };
}

type UpdateCheck = UpdateOffer | { status: 'up_to_date' | 'unknown_revision'; can_install: false };
export type UpdateProgress = 'preparing' | 'waiting' | 'installing' | 'restarting';
// Motivos de install_error en el contrato de #799 que la vista explica aparte.
export type InstallReason = 'profile_error' | 'build_error' | 'unsupported_daemon';
export type UpdateResult = { state: 'updated'; reopen: boolean } | { state: 'failed'; reason?: InstallReason } |
  { state: 'cancelled' | 'busy' };
export type UpdateSnapshot = { state: 'checked'; result: UpdateCheck } | UpdateResult;

export interface UpdateAdapter {
  // Incluye el resultado pendiente aunque el daemon siga desconectado.
  check(): Promise<UpdateSnapshot | undefined>;
  install?(offer: UpdateOffer, progress: (step: UpdateProgress) => void): Promise<UpdateResult>;
  cancel?(): Promise<boolean>;
}

// La CLI antigua puede responder con ayuda o con otro contrato.
export function isOffer(value: unknown): value is UpdateOffer {
  if (!value || typeof value !== 'object') return false;
  const data = value as Partial<UpdateOffer> & { schema?: unknown; type?: unknown; message?: unknown };
  const { installed, candidate, origin } = data;
  const sha = (s: unknown) => typeof s === 'string' && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(s);
  return data.schema === 1 && data.type === 'result' && data.status === 'available' &&
    typeof data.can_install === 'boolean' && sha(installed?.sha) && sha(candidate?.sha) &&
    installed?.sha !== candidate?.sha &&
    [data.message, installed?.version, candidate?.version, origin?.channel, origin?.url, origin?.branch]
      .every(s => typeof s === 'string' && s.trim().length > 0);
}

export function readOnlyNotice(query: () => Promise<unknown>) {
  return createUpdateNotice({
    async check() {
      const result = await query();
      if (!isOffer(result)) return undefined;
      return { state: 'checked', result: { ...result, can_install: false } };
    },
  });
}

type Notice = { state: 'checked'; offer: UpdateOffer } | UpdateResult |
  { state: 'progress'; step: UpdateProgress; cancellation?: 'pending' | 'failed' } | undefined;

export function createUpdateNotice(adapter: UpdateAdapter) {
  const notice = writable<Notice>();
  let checking = false;
  let waiting = false;

  async function check() {
    const state = get(notice)?.state;
    if (checking || state === 'progress') return;
    checking = true;
    try {
      // Retira el botón para que una pulsación en curso no confirme otro destino.
      if (state === 'checked') notice.set(undefined);
      const snapshot = await adapter.check();
      if (snapshot?.state === 'checked') {
        // El adaptador puede reutilizar la respuesta. Conserva el destino mostrado
        // hasta que otra comprobación lo sustituya y la persona vuelva a elegir.
        notice.set(snapshot.result.status === 'available'
          ? { state: 'checked', offer: structuredClone(snapshot.result) }
          : undefined);
      } else {
        notice.set(snapshot);
      }
    } catch {
      // Consulta inicial discreta. En un reintento se conserva el aviso de fallo.
    } finally {
      checking = false;
    }
  }

  async function install() {
    const selected = get(notice);
    if (!adapter.install || selected?.state !== 'checked' || selected.offer.can_install !== true || checking) return;
    let active = true;
    const progress = (step: UpdateProgress) => {
      if (!active || (waiting && step === 'waiting')) return;
      waiting = step === 'waiting';
      notice.set({ state: 'progress', step });
    };
    progress('preparing');
    let result: UpdateResult;
    try {
      result = await adapter.install(selected.offer, progress);
    } catch {
      result = { state: 'failed' };
    }
    active = false;
    waiting = false;
    notice.set(result);
  }

  async function cancel() {
    const current = get(notice);
    if (!adapter.cancel || current?.state !== 'progress' || current.step !== 'waiting' ||
        current.cancellation === 'pending') return;
    const pending = { ...current, cancellation: 'pending' } as const;
    notice.set(pending);
    // La solicitud no equivale al resultado. Puede haberse entregado ya al instalador.
    const accepted = await adapter.cancel().catch(() => false);
    if (!accepted && get(notice) === pending) notice.set({ ...current, cancellation: 'failed' });
  }

  return { subscribe: notice.subscribe, check, install, cancel: adapter.cancel ? cancel : undefined };
}
