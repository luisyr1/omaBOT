// Conectar Google y ver la agenda de hoy (#1654): lo que no es pantalla. El puente (`google.rs`) solo
// acepta estas operaciones y devuelve estados cerrados. La agenda es dato ajeno: vive en memoria
// mientras se ve la pantalla y no pasa por registros, almacenamiento, direcciones ni historial.
import { invoke, isWeb } from './transport.ts';

export const GOOGLE_CAPABILITY = 'google_calendar_connect_v1';

// Las dos salen en las guías de Google (docs/protocolo-google.md). La segunda pregunta por el proyecto:
// no hay forma documentada de pasárselo.
export const CONSOLE_URL = 'https://console.cloud.google.com/auth/overview/personal?clientType=desktop';
export const CALENDAR_API_URL = 'https://console.cloud.google.com/flows/enableapi?apiid=calendar-json.googleapis.com';
export const ACCOUNT_URL = 'https://myaccount.google.com/connections';

export interface AgendaEvent {
  title: string | null;
  place: string | null;
  calendar: string;
  all_day: boolean;
  from: string | null;
  to: string | null;
  start_ms: number;
  end_ms: number;
  guests: number;
  declined: boolean;
}
export interface Agenda { day: string; events: AgendaEvent[]; truncated: boolean; unread: number }
export interface GoogleKey { client_id: string; client_secret: string }

export type GoogleReply =
  | { state: 'disconnected' }
  | { state: 'waiting'; auth_url: string; seconds_left: number }
  | { state: 'connected'; account: string; needs_reconnect: boolean; needs_key: boolean; unconfirmed: boolean; project: string }
  | { state: 'agenda'; agenda: Agenda }
  | { state: 'removed'; revoked: boolean }
  | { state: 'failed'; problem: string; keyring?: string };

const BRIDGE = ['offline', 'unsupported', 'unknown'] as const;

/** Nunca lanza: un error desconocido se queda en «no se sabe», sin arrastrar su texto. */
async function send(req: Record<string, unknown>): Promise<GoogleReply> {
  try {
    return await invoke<GoogleReply>('google_account', { req });
  } catch (error) {
    const known = BRIDGE.find((reason) => reason === error);
    return { state: 'failed', problem: known === 'offline' ? 'daemon_offline' : (known ?? 'unknown') };
  }
}

/** Separable para probar la pantalla sin Tauri ni Google. */
export const google = {
  host: (): 'linux' | 'mac' | 'web' => (isWeb() ? 'web' : /Mac/.test(globalThis.navigator?.userAgent ?? '') ? 'mac' : 'linux'),
  status: () => send({ type: 'google_status' }),
  connect: (key?: GoogleKey) => send(key ? { type: 'google_connect', key } : { type: 'google_connect' }),
  wait: () => send({ type: 'google_wait' }),
  cancel: () => send({ type: 'google_cancel' }),
  /** «Sí, es la mía», sobre la cuenta que se ha visto. */
  confirm: (account: string) => send({ type: 'google_confirm', account }),
  agenda: () => send({ type: 'google_agenda' }),
  disconnect: () => send({ type: 'google_disconnect' }),
};

// ── El recorrido ──

export const STEPS = [
  { id: 'intro', title: 'Antes de empezar' },
  { id: 'open', title: 'Abre Google' },
  { id: 'project', title: 'Elige el proyecto' },
  { id: 'kind', title: 'Crea tu llave' },
  { id: 'paste', title: 'Copia la llave aquí' },
  { id: 'enable', title: 'Enciende el calendario' },
  { id: 'allow', title: 'Da permiso' },
] as const;
export type StepId = (typeof STEPS)[number]['id'];

/** Cuánto falta, en palabras. */
export function remaining(step: StepId): string {
  const left = STEPS.length - 1 - STEPS.findIndex(({ id }) => id === step);
  return left === 0 ? 'Es el último' : left === 1 ? 'Queda 1 más' : `Quedan ${left} más`;
}

/** Donde Google enseña el número de un proyecto. */
export const PROJECT_URL = 'https://console.cloud.google.com/welcome';

/** El número del proyecto de Google al que pertenece una llave: lo que va antes del primer guion. */
export function projectNumber(clientId: string): string {
  return /^(\d{4,20})-/.exec(clientId.trim())?.[1] ?? '';
}

export function minutesLeft(seconds: number): string {
  if (seconds < 60) return 'Queda menos de un minuto.';
  const minutes = Math.round(seconds / 60);
  return minutes === 1 ? 'Queda 1 minuto.' : `Quedan ${minutes} minutos.`;
}

const ID_END = '.apps.googleusercontent.com';

/** Lo pegado, listo para enviar, o qué le falta a cada casilla. Si están cambiados, se ponen en su sitio. */
export function readKey(id: string, secret: string): { key: GoogleKey } | { id?: string; secret?: string } {
  let [client_id, client_secret] = [id.trim(), secret.trim()];
  if (client_secret.endsWith(ID_END) && client_id && !client_id.endsWith(ID_END)) [client_id, client_secret] = [client_secret, client_id];
  const wrong: { id?: string; secret?: string } = {};
  if (!client_id) wrong.id = 'Pega aquí el ID de cliente.';
  else if (!client_id.endsWith(ID_END) || !/^[\w-]+$/.test(client_id.slice(0, -ID_END.length))) {
    wrong.id = `No está entero: el ID de cliente termina en ${ID_END}.`;
  }
  if (!client_secret) wrong.secret = 'Pega aquí el secreto.';
  else if (client_secret.endsWith(ID_END)) wrong.secret = 'Eso es el ID de cliente. El secreto es el otro texto.';
  else if (!/^[!-~]{8,200}$/.test(client_secret)) wrong.secret = 'No está bien copiado: el secreto es un texto seguido, sin espacios.';
  return wrong.id || wrong.secret ? wrong : { key: { client_id, client_secret } };
}

// ── Lo que puede ir mal ──

/** Qué botón saca de cada problema. */
export type Way = 'retry' | 'key' | 'again' | 'none';
export interface Explained { title: string; text: string; way: Way; link?: { label: string; url: string }; /** Puede hacer falta una llave nueva. */ another?: boolean }

const RETRY: Way = 'retry';
const PROBLEMS: Record<string, Explained> = {
  cancelled: { title: 'Has cancelado en Google', text: 'No se ha conectado nada.', way: RETRY },
  timed_out: { title: 'No ha llegado el permiso', text: 'No se ha guardado nada. Tienes cinco minutos desde que se abre el navegador.', way: RETRY },
  wrong_account: { title: 'Esa llave es de otra cuenta', text: 'Entra en Google con la misma cuenta con la que creaste la llave. Si quieres conectar otra, crea una llave con ella.', way: RETRY, another: true },
  bad_key: { title: 'Google no reconoce esa llave', text: 'Revisa que has copiado los dos textos enteros y que es de tipo «Aplicación de escritorio».', way: 'key' },
  invalid_key: { title: 'A la llave le falta algo', text: 'Copia otra vez los dos textos, enteros.', way: 'key' },
  scope_missing: { title: 'Falta el permiso para el calendario', text: 'Google no nos lo ha dado. Vuelve a intentarlo y deja marcadas las casillas.', way: RETRY },
  blocked: { title: 'Tu organización no permite esta conexión', text: 'Tiene que autorizarla su administrador. También puedes usar una cuenta personal, con su propia llave.', way: 'key' },
  api_disabled: {
    title: 'Falta encender el calendario en Google',
    text: 'Tu llave está bien, pero su proyecto todavía no deja leer el calendario. En la página de Google, elige el mismo proyecto de la llave (si no lo cambiaste, «personal-mode-app») y sigue hasta «Habilitar». Si acabas de hacerlo, espera un par de minutos.',
    way: 'again', link: { label: 'Abrir la página de Google', url: CALENDAR_API_URL },
  },
  rate_limited: { title: 'Google nos pide esperar un momento', text: 'Vuelve a intentarlo dentro de un minuto.', way: RETRY },
  offline: { title: 'No hay conexión con Google', text: 'Comprueba internet y vuelve a intentarlo.', way: RETRY },
  unavailable: { title: 'Google no ha contestado bien', text: 'Suele pasar pronto. Vuelve a intentarlo dentro de un rato.', way: RETRY },
  local: { title: 'omaBOT no ha podido terminar', text: 'No se ha podido abrir la vuelta desde el navegador o guardar la conexión. Vuelve a intentarlo.', way: RETRY },
  daemon_offline: { title: 'Sin conexión con omaBOT', text: 'Cuando vuelva, inténtalo otra vez.', way: RETRY },
  unknown: { title: 'No se sabe si ha terminado', text: 'Se cortó la conexión con omaBOT a medias. Vuelve a mirar cómo ha quedado.', way: 'again' },
  unfinished: { title: 'Está tardando más de lo normal', text: 'omaBOT sigue en ello. Vuelve a mirar dentro de un momento cómo ha quedado.', way: 'again' },
  unsupported: { title: 'Este omaBOT todavía no puede conectar Google', text: 'La aplicación y su servicio son de versiones distintas, o se abrió desde otra carpeta. Cierra omaBOT y ábrelo desde el menú de aplicaciones. Si sigue igual, actualízalo.', way: 'none' },
};

/** Los del llavero, sin órdenes de terminal: esas están en la guía. */
const KEYRING: Record<string, string> = {
  locked: 'El llavero está bloqueado. Ábrelo desde «Contraseñas y claves», desbloquéalo y vuelve a intentarlo.',
  cancelled: 'Has cancelado la ventana del llavero. Vuelve a intentarlo y acéptala.',
  write_uncertain: 'No se sabe si el llavero ha llegado a guardar o borrar. Ábrelo desde «Contraseñas y claves», comprueba que está desbloqueado y vuelve a intentarlo. Si sigue igual, cierra la sesión y entra otra vez.',
  timeout: 'El llavero no ha contestado. Mira si hay una ventana pidiendo tu contraseña y vuelve a intentarlo.',
  no_provider: 'Este ordenador no tiene llavero, y sin él no hay un sitio seguro para el permiso. Instala «GNOME Keyring», cierra la sesión, entra otra vez y vuelve a intentarlo.',
  no_collection: 'El llavero de este ordenador no tiene ninguna colección principal. Créala en «Contraseñas y claves» y vuelve a intentarlo.',
  no_dbus: 'omaBOT no llega al llavero. Cierra la sesión, entra otra vez y vuelve a intentarlo.',
};

export function explain(problem: string, keyring?: string): Explained {
  if (problem === 'keyring') {
    return { title: 'No se ha podido usar el llavero', text: KEYRING[keyring ?? ''] ?? 'Comprueba que está desbloqueado y vuelve a intentarlo.', way: RETRY };
  }
  return PROBLEMS[problem] ?? PROBLEMS.unavailable;
}

/** Para pedir ayuda: dónde se paró y por qué. Ni cuenta, ni llave, ni eventos. */
export function diagnosis(where: string, problem: string, keyring?: string): string {
  const known = problem === 'keyring' || problem in PROBLEMS ? problem : 'otro';
  return `omaBOT · Conectar Google\nPaso: ${where}\nMotivo: ${known}${keyring && keyring in KEYRING ? ` (${keyring})` : ''}`;
}

// ── La agenda ──

export function whenLabel(event: AgendaEvent): string {
  if (event.all_day) return 'Todo el día';
  if (event.from && event.to) return event.from === event.to && event.start_ms === event.end_ms ? event.from : `${event.from} – ${event.to}`;
  if (event.from) return `${event.from} · sigue mañana`;
  return event.to ? `Hasta las ${event.to} · empezó antes` : 'Todo el día · empezó antes y sigue mañana';
}

/** `now`: en marcha. `next`: el primero que falta por empezar. */
export function momentOf(event: AgendaEvent, all: readonly AgendaEvent[], now: number): 'past' | 'now' | 'next' | 'later' {
  if (event.all_day) return 'later';
  if (event.end_ms <= now && event.start_ms < now) return 'past';
  if (event.start_ms <= now) return 'now';
  const next = all.find((other) => !other.all_day && !other.declined && other.start_ms > now);
  return next && next.start_ms === event.start_ms && !event.declined ? 'next' : 'later';
}

export function dayLabel(day: string): string {
  const date = new Date(`${day}T12:00:00Z`);
  if (Number.isNaN(date.getTime())) return '';
  return new Intl.DateTimeFormat('es', { weekday: 'long', day: 'numeric', month: 'long', timeZone: 'UTC' }).format(date);
}

export function guestsLabel(guests: number): string {
  return guests === 1 ? 'con 1 persona más' : `con ${guests} personas más`;
}
