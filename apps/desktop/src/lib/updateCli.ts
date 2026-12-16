import { isOffer, type InstallReason, type UpdateAdapter, type UpdateOffer, type UpdateResult } from './update.ts';

// Contrato de #799. El perfil se selecciona al arrancar el escritorio.
type Request =
  | { action: 'check' }
  | { action: 'install'; origin: UpdateOffer['origin']; sha: string }
  | { action: 'cancel' | 'result'; id: string };
export type RunUpdate = (request: Request, progress?: (event: unknown) => void) => Promise<unknown>;

const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;

function validOrigin({ channel, url, branch }: UpdateOffer['origin']) {
  const match = /^https:\/\/([a-zA-Z0-9.-]+)(?::([0-9]+))?\/([a-zA-Z0-9._/-]+)$/.exec(url);
  if (channel !== 'development' || !match) return false;
  const [, host, port, path] = match;
  if (port && (+port < 1 || +port > 65535)) return false;
  if (host.length > 253 || host.split('.').some(s => !s || s.length > 63 || s.startsWith('-') || s.endsWith('-'))) return false;
  if (/^[0-9.]+$/.test(host) && (host.split('.').length !== 4 ||
      host.split('.').some(s => +s > 255 || String(+s) !== s))) return false;
  return path.split('/').every(s => s && s !== '.' && s !== '..') &&
    branch !== 'HEAD' && !branch.startsWith('-') && !branch.endsWith('.') && !branch.includes('..') &&
    branch.split('/').every(s => /^[a-zA-Z0-9_-][a-zA-Z0-9._-]*$/.test(s) && !s.endsWith('.lock'));
}

function event(value: unknown, type: string) {
  const data = value as Record<string, unknown> | null;
  if (data?.schema !== 1 || data.type !== type || typeof data.operation_id !== 'string' ||
      !uuid.test(data.operation_id)) return;
  return { id: data.operation_id, stage: data.stage, status: data.status, permission: data.can_install,
           reason: data.reason };
}

const reasons: readonly unknown[] = ['profile_error', 'build_error', 'unsupported_daemon'] satisfies InstallReason[];

// Estados terminales del contrato de #799 (#971) para una operación concreta.
// Perfil, compilación y daemon antiguo llegan como install_error con reason.
function terminalResult(value: unknown, id: string | null) {
  const result = event(value, 'result');
  if (!result || result.permission !== false || (id && result.id !== id)) return;
  if (result.status === 'install_error') {
    return result.reason === undefined || reasons.includes(result.reason) ? result : undefined;
  }
  if (result.reason !== undefined) return;
  switch (result.status) {
    case 'installed': case 'up_to_date': case 'cancelled': case 'interrupted':
    case 'config_error': case 'source_error': case 'install_disabled': case 'target_changed':
    case 'state_error':
      return result;
  }
}

function outcome(result: ReturnType<typeof terminalResult>, reopen: boolean): UpdateResult {
  switch (result?.status) {
    case 'installed': return { state: 'updated', reopen };
    case 'up_to_date': return { state: 'updated', reopen: false };
    case 'cancelled': return { state: 'cancelled' };
    default:
      return result?.reason ? { state: 'failed', reason: result.reason as InstallReason } : { state: 'failed' };
  }
}

// Solo la instancia predeterminada puede instalar. Con perfil explícito, o con
// un destino que el escritorio no acepta, la oferta queda como aviso informativo.
const DEFAULT_PROFILE = 'omabot';

function withoutOperation(value: unknown, status: 'busy' | 'no_result') {
  const data = value as Record<string, unknown> | null;
  return data?.schema === 1 && data.type === 'result' && data.status === status &&
    data.can_install === false && data.operation_id === undefined;
}

// Comprobación válida sin oferta del contrato de #799: sin permiso y con
// identidades coherentes (mismo SHA al día; instalado desconocido sin revisión).
function withoutOffer(value: unknown) {
  const data = value as {
    schema?: unknown; type?: unknown; status?: unknown; can_install?: unknown;
    installed?: { sha?: unknown }; candidate?: { sha?: unknown };
  } | null;
  if (data?.schema !== 1 || data.type !== 'result' || data.can_install !== false || 'operation_id' in data) {
    return false;
  }
  const sha = (s: unknown) => typeof s === 'string' && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(s);
  const installed = data.installed?.sha;
  const candidate = data.candidate?.sha;
  if (!sha(candidate)) return false;
  return data.status === 'up_to_date' ? installed === candidate
    : data.status === 'unknown_revision' && installed === null;
}

export function cliAdapter(profile: string, storage: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>,
                           run: RunUpdate): UpdateAdapter {
  const key = 'omabot.update.' + profile;
  let waiting: string | undefined;
  let shown: string | undefined;
  let offer: UpdateOffer | undefined;
  return {
    async check() {
      offer = undefined;
      const id = storage.getItem(key);
      if (id && uuid.test(id) && shown !== id) {
        let result: unknown;
        try {
          result = await run({ action: 'result', id });
        } catch {
          return { state: 'failed' };
        }
        if (withoutOperation(result, 'busy')) return { state: 'busy' };
        const terminal = terminalResult(result, id);
        if (!terminal && !withoutOperation(result, 'no_result')) return { state: 'failed' };
        // El resultado recuperado no debe ocultar futuras ofertas en cada arranque.
        if (storage.getItem(key) === id) storage.removeItem(key);
        return outcome(terminal, false);
      }
      if (id) storage.removeItem(key);
      const result = await run({ action: 'check' });
      if (!isOffer(result) || 'operation_id' in result) {
        // Solo una comprobación válida sin oferta retira el aviso. Un fallo de la
        // consulta (null del puente, error de la CLI o salida ajena) se lanza para
        // conservar el resultado anterior y su botón de reintento.
        if (withoutOffer(result)) return;
        throw new Error('Comprobación de actualización no válida');
      }
      if (!result.can_install || profile !== DEFAULT_PROFILE || !validOrigin(result.origin)) {
        return { state: 'checked', result: { ...result, can_install: false } };
      }
      offer = structuredClone(result);
      return { state: 'checked', result };
    },
    async install(selected, progress) {
      const approved = offer;
      offer = undefined;
      if (!approved?.can_install || !selected.can_install ||
          approved.origin.channel !== selected.origin.channel || approved.origin.url !== selected.origin.url ||
          approved.origin.branch !== selected.origin.branch || approved.candidate.sha !== selected.candidate.sha) {
        return { state: 'failed' };
      }
      let id: string | null = null;
      let active = true;
      let invalid = false;
      let stage = 0;
      try {
        const result = await run({ action: 'install', origin: approved.origin, sha: approved.candidate.sha }, value => {
          if (!active || invalid) return;
          const item = event(value, 'progress');
          const step = item?.stage;
          if (!item || (id && item.id !== id) ||
              (step !== 'waiting' && step !== 'installing' && step !== 'restarting')) {
            invalid = true;
            waiting = undefined;
            return;
          }
          const next = { waiting: 1, installing: 2, restarting: 3 }[step];
          if (next <= stage) return;
          stage = next;
          id = item.id;
          storage.setItem(key, id);
          waiting = step === 'waiting' ? id : undefined;
          progress(step);
        });
        if (invalid) return { state: 'failed' };
        if (!id && withoutOperation(result, 'busy')) return { state: 'busy' };
        const terminal = terminalResult(result, id);
        if (terminal) {
          shown = terminal.id;
          storage.setItem(key, shown);
        }
        return outcome(terminal, true);
      } finally {
        active = false;
        waiting = undefined;
      }
    },
    async cancel() {
      const id = waiting;
      if (!id) return false;
      const result = event(await run({ action: 'cancel', id }), 'result');
      return result?.id === id && result.permission === false && result.status === 'cancel_requested';
    },
  };
}
