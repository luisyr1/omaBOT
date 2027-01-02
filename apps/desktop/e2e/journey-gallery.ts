/**
 * Recorrido del primer encargo (#760) con la `App.svelte` real y un puente Tauri simulado: equipo
 * recién preparado (Coordi y Redactor), chat sin repositorio, encargo de Coordi a Redactor,
 * seguimiento en Tareas y resultado. Datos ficticios; sin daemon, red ni cuota.
 *
 * El daemon real deja una tarea sin repositorio en «en curso» cuando el bot entrega su informe
 * (`merged` exige PR): la galería reproduce ese comportamiento, no lo inventa.
 */
import './journey-clock';
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '../src/startup.css';
import { mount } from 'svelte';
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import App from '../src/App.svelte';
import { store } from '../src/lib/store.svelte';
import type { Dispatch, Message, Task, TimelineEntry } from '../src/lib/types';
import { version as appVersion } from '../package.json';

const query = new URLSearchParams(location.search);
/** `guide` (solo Coordi), `alta` (guía en el paso del equipo, solo Coordi), `team` (equipo ya creado), `chat` o `tasks`. */
const start = query.get('start') ?? 'team';
const fresh = start === 'guide' || start === 'alta';
/** `motores=ninguno`: el catálogo de motores llega vacío (no se encontró ningún motor). */
const noEngines = query.get('motores') === 'ninguno';
/**
 * `motores=sesion`: Claude Code está instalado y falta iniciar sesión hasta `__journey.login()`,
 * como si la persona ejecutara la orden en una terminal sin reiniciar omaBOT.
 */
let needsLogin = query.get('motores') === 'sesion';
/**
 * `motores=ollama`: solo Ollama, disponible pero sin ningún modelo descargado hasta
 * `__journey.pullModel()`, como si la persona ejecutara `ollama pull` en una terminal.
 */
const ollamaOnly = query.get('motores') === 'ollama';
let ollamaModels: { id: string; display_name: string }[] = [];
/**
 * `motores=clave`: OpenAI pide una clave de API y Claude Code está listo. Cada guardado de clave
 * consume el siguiente estado de llavero de `__journey.failKey(...)` y falla con él, como el daemon
 * cuando no puede escribir en el llavero; sin fallos pendientes, se guarda y OpenAI queda lista.
 */
const keyEngines = query.get('motores') === 'clave';
const keyFailures: string[] = [];
const keySaves: { engine: string; attempt: string }[] = [];
let openaiKey = false;
/**
 * `reabrir=1`: el daemon ficticio guarda el alta en `sessionStorage`, que sobrevive a recargar la
 * página. Recargar es reabrir la app: el daemon conserva a Redactor y la app solo su perfil local.
 */
const SAVED = 'omabot.journey.daemon';
const persist = query.get('reabrir') === '1';
const restored: { engine: string } | null = persist ? JSON.parse(sessionStorage.getItem(SAVED) ?? 'null') : null;
// El turno empieza a las 01:00 del día de la galería, no del equipo.
const now = new Date().setHours(1, 0, 0, 0);
const mascot = (color: string, kind = 'gota') => ({ kind, material: 'mixto', eyes: 'pastillas', gaze: 'frente', color });
const coordi = {
  id: 'bot-coordi', name: 'Coordi', template: 'coordinator', is_front: true, engine: 'default', model: undefined as string | undefined,
  mascot_seed: 21, created_at_ms: now - 3_600_000, channel_id: 'canal-coordi',
  capabilities: ['coordination'], mascot: mascot('#7aa2f7'),
};
const redactor = {
  id: 'bot-redactor', name: 'Redactor', template: 'writer', is_front: false, engine: 'default',
  mascot_seed: 30, created_at_ms: now - 600_000, channel_id: 'canal-redactor',
  capabilities: ['memory'], mascot: mascot('#9ece6a', 'nube'),
};
if (restored) {
  coordi.engine = 'claude';
  redactor.engine = restored.engine;
}
const bots = fresh && !restored ? [coordi] : [coordi, redactor];
// General incluye al equipo entero, también después del alta.
const general = { id: coordi.channel_id, name: 'general', created_at_ms: coordi.created_at_ms, members: [] };
const direct = { id: redactor.channel_id, name: 'redactor', created_at_ms: redactor.created_at_ms, bot_id: redactor.id, members: [redactor.id] };
const channels = fresh && !restored ? [general] : [general, direct];
const channelFor = (botId: string) => bots.find(({ id }) => id === botId)?.channel_id;
const states = new Map<string, string>(bots.map(({ id }) => [id, 'idle']));
const messages = new Map<string, Message[]>(channels.map(({ id }) => [id, []]));
// Otras tareas abiertas del equipo (pendiente, asignada y en revisión): su recuento no debe
// cambiar cuando termina el encargo seguido.
let tasks: Task[] = fresh ? [] : [
  { id: 'tarea-agenda', title: 'Preparar la agenda del jueves', state: 'pending', created_at_ms: now - 1_800_000, updated_at_ms: now - 1_800_000 },
  { id: 'tarea-actas', title: 'Ordenar las actas', state: 'assigned', assigned_bot_id: coordi.id, created_at_ms: now - 1_700_000, updated_at_ms: now - 1_700_000 },
  { id: 'tarea-web', title: 'Revisar el texto de la portada', state: 'in_review', assigned_bot_id: redactor.id, pr_number: 12, created_at_ms: now - 1_600_000, updated_at_ms: now - 1_600_000 },
];
/** Fin fijo del encargo: hoy a las 01:06 en hora local, para comprobar el formato de 24 h. */
const ENDED_AT = now + 6 * 60_000;
let dispatches: Dispatch[] = [];
const sent: { channel: string; text: string; attachments: string[] }[] = [];
const requests: string[] = [];
let clock = now;
const tick = () => (clock += 1_000);

const TASK_ID = 'tarea-resumen';
const DISPATCH_ID = 'intento-resumen';
const REPORT = 'He dejado el resumen en tres puntos: acuerdos, responsables y próxima reunión el jueves.';

function emptyReply() {
  return {
    tasks: [], items: [], unread: [], snoozes: [], plugins: [], questions: [], templates: [], groups: [],
    review_rules: [], proposals: [], grants: [], suggestions: [], queue: [], briefs: [], messages: [],
    active_replies: [], skills: [], routines: [], entries: [], reactions: [], dispatches: [],
  };
}

/** Con la conexión cortada, los cambios se guardan pero sus eventos no llegan a la app. */
let offline = false;
/** `bot_timeline` falla mientras esté a `true` (para ver el error y «Reintentar»). */
let timelineFails = false;

async function event(payload: Record<string, unknown>) {
  if (offline) return;
  await emit('omabot:event', payload);
}

/**
 * Línea de tiempo de cada bot, como `bot_timeline` del daemon: cada entrada lleva su bot y, los
 * mensajes, su canal. Coordi tiene además una entrada en otro canal que General no debe enseñar.
 */
const timeline: TimelineEntry[] = [{
  id: 1, kind: 'message', ts_ms: now - 900_000, bot_id: coordi.id, turn_id: 'turno-otro', message_id: 'mensaje-otro',
  channel_id: 'canal-otro', author: { kind: 'bot', bot_id: coordi.id }, text: 'Nota de otro canal que General no enseña',
}];
let entryId = timeline.length;
type WithoutId<T> = T extends unknown ? Omit<T, 'id'> : never;
async function record(entry: WithoutId<TimelineEntry>) {
  const full = { ...entry, id: ++entryId } as TimelineEntry;
  timeline.push(full);
  await event({ type: 'timeline_entry', entry: full });
}

/** Corta la conexión: los cambios se guardan, pero sus eventos ya no llegan a la app. */
async function cut() {
  offline = true;
  await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
}

/** Vuelve la conexión: la app tiene que leer lo que cambió durante el corte. */
async function reconnect() {
  offline = false;
  down = false;
  await emit('omabot:connection', { state: 'connected', socket: 'simulado' });
  // Con `echoOnReconnect`, el evento del mensaje guardado durante el corte llega a la vez que la
  // app relee el historial: los dos traen el mismo `client_id`.
  if (echoOnReconnect) {
    echoOnReconnect = false;
    for (const message of messages.get(coordi.channel_id) ?? []) {
      if (message.author.kind === 'human') void event({ type: 'message_created', message });
    }
  }
  for (const turn of afterReconnect.splice(0)) turn();
}

let echoOnReconnect = false;
/** Con `holdSends`, cada `send_message` espera a `releaseSends()` antes de llegar al daemon. */
let holdSends = false;
const heldSends: (() => void)[] = [];
function releaseSends() {
  holdSends = false;
  for (const go of heldSends.splice(0)) go();
}

/**
 * Con `cutOnSend`, el siguiente `send_message` corta la conexión antes del acuse: `perdido`, sin
 * guardar el mensaje; `recibido`, guardado (con su `client_id`) pero sin acuse ni eventos. El turno
 * de Coordi empieza al reconectar, como un motor que tarda más que la reconexión. `cerrado`: guardado
 * y, con la conexión aún cortada, Coordi delega y Redactor entrega; al reconectar no llega ningún evento.
 */
type SendCut = 'perdido' | 'recibido' | 'cerrado';
let cutOnSend: SendCut | null = null;
const afterReconnect: (() => void)[] = [];
/** Cada `send_message` que llega al daemon ficticio, también los repetidos. */
const attempts: { channel: string; clientId?: string }[] = [];

/**
 * Con `failTurn(...)`, Coordi contesta él mismo (sin delegar) y cada turno suyo consume el siguiente
 * fallo pendiente, como el daemon (#360): evento `error` y aviso «El turno de Coordi terminó sin
 * respuesta: …» con el id del turno y `in_reply_to` al mensaje. `motor`: falla antes de escribir;
 * `parcial`: tras un trozo de respuesta; `corte`: tras ese trozo cae el socket y el turno falla
 * durante el corte, así que solo lo trae el historial al reconectar. Sin fallos pendientes, responde.
 * `retry_turn` lanza un turno nuevo sobre el mismo mensaje.
 */
type TurnFailure = 'motor' | 'parcial' | 'corte';
const TURN_ERROR = 'Claude Code no respondió a tiempo';
const ANSWER = 'Aquí tienes la reunión de ayer en tres puntos: acuerdos, responsables y próxima reunión el jueves.';
let directReplies = false;
const turnFailures: TurnFailure[] = [];
/** Aviso de turno sin respuesta → mensaje al que no respondió. */
const failedTurns = new Map<string, Message>();
/** Cada `retry_turn` que llega al daemon ficticio, también los repetidos. */
const retries: string[] = [];
let turnSeq = 0;
/** Con `holdRetries`, cada `retry_turn` espera a `releaseRetries()` antes de llegar al daemon. */
let holdRetries = false;
const heldRetries: (() => void)[] = [];

/** Turno de Coordi que responde a `prompt`: contesta o falla según `failTurn`. */
async function coordiTurn(prompt: Message, turnId: string) {
  const channel = prompt.channel_id;
  const failure = turnFailures.shift();
  await setState(coordi.id, 'thinking');
  if (!failure) {
    messages.get(channel)?.push({
      id: turnId, channel_id: channel, author: { kind: 'bot', bot_id: coordi.id }, text: ANSWER, in_reply_to: prompt.id, created_at_ms: tick(),
    });
    await event({ type: 'message_delta', message_id: turnId, channel_id: channel, bot_id: coordi.id, delta: ANSWER });
    await event({ type: 'message_done', message_id: turnId, channel_id: channel, bot_id: coordi.id, text: ANSWER });
    await setState(coordi.id, 'idle');
    return;
  }
  if (failure !== 'motor') {
    await event({ type: 'message_delta', message_id: turnId, channel_id: channel, bot_id: coordi.id, delta: 'Empiezo a resumir la reunión' });
  }
  if (failure === 'corte') await drop();
  await event({ type: 'error', message: TURN_ERROR, bot_id: coordi.id, message_id: turnId });
  const notice: Message = {
    id: turnId, channel_id: channel, author: { kind: 'system' }, text: `El turno de Coordi terminó sin respuesta: ${TURN_ERROR}`,
    in_reply_to: prompt.id, created_at_ms: tick(),
  };
  messages.get(channel)?.push(notice);
  failedTurns.set(turnId, prompt);
  await event({ type: 'message_created', message: notice });
  await setState(coordi.id, 'error');
}

/** `retry_turn` del daemon: solo para avisos de turno sin respuesta; el turno nuevo va aparte. */
async function retryTurn(id: string) {
  retries.push(id);
  if (holdRetries) await new Promise<void>((go) => heldRetries.push(go));
  const prompt = failedTurns.get(id);
  if (!prompt) throw new Error('ese mensaje no es el aviso de un turno sin respuesta');
  const turnId = `turno-coordi-${++turnSeq}`;
  setTimeout(() => void coordiTurn(prompt, turnId), 50);
  return { bot_id: coordi.id, channel_id: prompt.channel_id, reply_id: turnId };
}

/** El socket cae: toda petición falla y ningún evento llega hasta `reconnect()`. */
async function drop() {
  down = true;
  offline = true;
  await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
}

/**
 * Con `down`, el socket está caído: toda petición falla y la conexión se lee cortada. Lo activa
 * `create_bot` con `cutOnCreate`: el daemon guarda el alta, pero la respuesta y sus eventos se
 * pierden con el corte. `reconnect()` lo deshace.
 */
let down = false;
let cutOnCreate = false;
/** Como `cutOnCreate`, pero el alta se pierde: el daemon no llega a guardarla (solo `alta=ajustes`). */
let loseCreate = false;

/** Corta la conexión, termina el encargo sin que la app lo oiga y reconecta. */
async function finishOffline() {
  await cut();
  await finish();
  await reconnect();
}

async function setState(botId: string, state: string) {
  states.set(botId, state);
  await event({ type: 'bot_state_changed', bot_id: botId, state });
}

/** Cambio de estado de un turno en la línea de tiempo del bot (inicio o fin). */
async function turnState(botId: string, turn: string, state: 'thinking' | 'working' | 'idle') {
  await record({ kind: 'state', ts_ms: tick(), bot_id: botId, turn_id: turn, state });
}

async function post(channel: string, author: Message['author'], text: string, turn?: string, clientId?: string) {
  const message: Message = {
    id: `mensaje-${tick()}`, channel_id: channel, author, text, created_at_ms: clock, ...(clientId ? { client_id: clientId } : {}),
  };
  messages.get(channel)?.push(message);
  await event({ type: 'message_created', message });
  const owner = bots.find(({ channel_id }) => channel_id === channel)?.id;
  if (owner) {
    await record({ kind: 'message', ts_ms: clock, bot_id: owner, turn_id: turn ?? `turno-${message.id}`, message_id: message.id, channel_id: channel, author, text });
  }
  return message;
}

async function putTask(task: Task, type: 'task_created' | 'task_updated') {
  tasks = [task, ...tasks.filter(({ id }) => id !== task.id)];
  await event({ type, task });
}

async function putDispatch(dispatch: Dispatch) {
  dispatches = [...dispatches.filter(({ id }) => id !== dispatch.id), dispatch];
  await event({ type: 'dispatch_updated', dispatch });
}

/** Lo que haría Coordi al recibir la petición: crear la tarea y encargársela a Redactor. */
async function delegate(text: string) {
  await setState(coordi.id, 'thinking');
  await turnState(coordi.id, 'turno-encargo', 'thinking');
  const task: Task = {
    id: TASK_ID, title: 'Resumir la reunión de ayer', description: text, state: 'in_progress',
    assigned_bot_id: redactor.id, created_by_bot_id: coordi.id, created_at_ms: tick(), updated_at_ms: clock,
  };
  await putTask(task, 'task_created');
  await putDispatch({
    id: DISPATCH_ID, task_id: TASK_ID, bot_id: redactor.id, dispatched_by: coordi.id, attempt: 1,
    kind: 'work', state: 'running', started_at_ms: tick(),
  });
  await setState(redactor.id, 'working');
  // Redactor trabaja en su propio canal: General no debe enseñarlo como actividad de Coordi.
  await record({
    kind: 'message', ts_ms: tick(), bot_id: redactor.id, turn_id: 'turno-redactor', message_id: 'mensaje-redactor',
    channel_id: 'canal-redactor', author: { kind: 'bot', bot_id: redactor.id }, text: 'Empiezo con el resumen de la reunión.',
  });
  await turnState(redactor.id, 'turno-redactor', 'working');
  await record({ kind: 'tool', ts_ms: tick(), bot_id: redactor.id, turn_id: 'turno-redactor', tool: 'leer_notas', source: 'engine' });
  await post('canal-coordi', { kind: 'bot', bot_id: coordi.id },
    'Se lo encargo a **Redactor**. Puedes seguirlo en Tareas; te aviso aquí cuando lo entregue.', 'turno-encargo');
  await setState(coordi.id, 'idle');
  await turnState(coordi.id, 'turno-encargo', 'idle');
}

/** Petición real pendiente de la persona en «Te necesita» (una pregunta de Redactor). */
const QUESTION = {
  id: 'pregunta-asistentes', bot_id: redactor.id, state: 'pending', question: '¿Incluyo la lista de asistentes?',
  options: ['Sí', 'No'], on_expiry: 'No', created_at_ms: now,
};
let asking = false;
async function ask(pending: boolean) {
  asking = pending;
  await event({ type: pending ? 'question_asked' : 'question_answered', question: { ...QUESTION, state: pending ? 'pending' : 'answered' } });
  await event({ type: 'attention_changed' });
}

/** Otra petición, de Coordi y sin relación con el encargo: contestar la de Redactor no la quita. */
const OTHER = {
  id: 'pregunta-sala', bot_id: coordi.id, state: 'pending', question: '¿Reservo la sala pequeña para el jueves?',
  options: ['Sí', 'No'], on_expiry: 'No', created_at_ms: now,
};
let otherPending = false;
async function askOther() {
  otherPending = true;
  await event({ type: 'question_asked', question: OTHER });
  await event({ type: 'attention_changed' });
}

/**
 * Petición de secreto de Coordi (`secret_request`), en el chat y en «Te necesita». De cada entrega
 * solo se apunta si llegó el valor ficticio esperado, nunca el valor. `failDelivery(...)` encadena
 * fallos: `eco`, un error que cita el valor, como no debería hacer ningún daemon; `perdido`, el
 * socket cae antes de guardarlo; `recibido`, cae después, sin acuse ni eventos.
 */
type SecretFailure = 'eco' | 'perdido' | 'recibido';
const SECRET_VALUE = 'valor-ficticio-de-prueba';
const vaultAsk = (n: number) => ({
  id: `secreto-notas-${n}`, bot_id: coordi.id, state: 'pending', on_expiry: 'No', created_at_ms: now,
  question: 'Necesito NOTAS_TOKEN para leer tus notas.', secret: { name: 'NOTAS_TOKEN', purpose: 'leer tus notas' },
});
let asked = null as ReturnType<typeof vaultAsk> | null;
let askedSeq = 0;
const secretFailures: SecretFailure[] = [];
const secretDeliveries: boolean[] = [];
function failDelivery(...modes: SecretFailure[]) {
  secretFailures.push(...modes);
}
async function askSecret() {
  asked = vaultAsk(++askedSeq);
  await event({ type: 'question_asked', question: asked });
  await event({ type: 'attention_changed' });
}
async function settleSecret(answer: string) {
  const answered = { ...asked, state: 'answered', answer };
  asked = null;
  setTimeout(() => void (async () => {
    await event({ type: 'question_answered', question: answered });
    await event({ type: 'attention_changed' });
  })(), 30);
  return { question: answered };
}
async function provideSecret(id: string, value: string) {
  await responsesHeld?.promise;
  const failure = secretFailures.shift();
  if (failure === 'eco') throw new Error(`no se pudo escribir «${value}»`);
  if (failure === 'perdido') await drop();
  if (failure === 'perdido') throw new Error('Conexión cortada');
  if (asked?.id !== id) throw new Error('esa petición de secreto ya no está pendiente');
  secretDeliveries.push(value === SECRET_VALUE);
  if (failure === 'recibido') {
    asked = null;
    await drop();
    throw new Error('Conexión cortada');
  }
  return settleSecret('guardado como $NOTAS_TOKEN');
}
/** Con `holdResponses(true)`, las respuestas y los secretos esperan a soltarlos antes del daemon. */
let responsesHeld: { promise: Promise<void>; release: () => void } | null = null;
function holdResponses(on: boolean) {
  if (on && !responsesHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    responsesHeld = { promise, release };
  } else if (!on && responsesHeld) {
    responsesHeld.release();
    responsesHeld = null;
  }
}

/** Redactor pregunta con la conexión cortada: ningún evento llega; al reconectar, la lectura manda. */
async function askOffline() {
  offline = true;
  await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
  asking = true;
  offline = false;
  await emit('omabot:connection', { state: 'connected', socket: 'simulado' });
}

/** `attention` falla mientras esté a `true`; con `held`, la lectura espera hasta soltarla. */
let attentionFails = false;
let held: { promise: Promise<void>; release: () => void } | null = null;
let attentionWaiting = 0;
function holdAttention(on: boolean) {
  if (on && !held) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    held = { promise, release };
  } else if (!on && held) {
    held.release();
    held = null;
  }
}
/**
 * Peticiones de permiso del motor, como las crea el puente de Claude Code: opciones «Permitir» y
 * «Denegar» (la segura), urgencia alta, `approval {action: "tool:…", scope}` y su explicación. Las
 * de Redactor nacen en el turno de su encargo; la de Coordi no tiene relación con él. Escribir
 * admite «para esta sesión»; borrar, no.
 */
const permission = (id: string, bot: typeof coordi, tool: string, scope: string, summary: string,
  effect: string, risk: string, grantable: boolean, task?: string) => ({
  id, bot_id: bot.id, state: 'pending', urgency: 'high', question: `${tool}: ${scope}`,
  options: ['Permitir', 'Denegar'], on_expiry: 'Denegar', created_at_ms: now, grantable,
  // El Hub normaliza acción y alcance a minúsculas (`normalize_approval`); la explicación conserva
  // la petición original.
  approval: { action: `tool:${tool}`.toLowerCase(), scope: scope.toLowerCase() },
  explain: {
    tool, request: scope, summary, effect, risk, touches: effect === 'project' ? [scope] : undefined,
    task_title: task, why: `Claude Code no tiene permitido ${tool.startsWith('Web') ? 'abrir webs' : 'cambiar ficheros'} sin preguntar.`,
    groupable: true,
  },
});
const writeRequest = (id: string, bot = redactor) => {
  const p = permission(id, bot, 'Write', 'notas/resumen-reunion.md', 'Escribe el fichero notas/resumen-reunion.md',
    'project', 'low', true, bot === redactor ? 'Resumir la reunión de ayer' : undefined);
  return { ...p, explain: { ...p.explain, turn_id: 'turno-redactor' } };
};
const PERMISSIONS = {
  write: writeRequest('permiso-escribir'),
  copy: writeRequest('copia'),
  stale: writeRequest('caducada'),
  retry: writeRequest('pendiente-1'),
  last: writeRequest('pendiente-2'),
  firstClick: writeRequest('primer-clic'),
  session: writeRequest('sesion'),
  remaining: writeRequest('restante'),
  // Incluso con el mismo identificador de turno, otra tarjeta por ser de otro bot.
  separate: writeRequest('otra', coordi),
  remove: permission('permiso-borrar', redactor, 'Bash', 'rm notas/borrador.md', 'Borra el fichero notas/borrador.md',
    'project', 'medium', false, 'Resumir la reunión de ayer'),
  web: permission('permiso-web', coordi, 'WebFetch', 'calendario.example', 'Abre calendario.example', 'internet', 'low', true),
  // Para la carrera de «Recargar el detalle»: una que se contesta, otra cuyo detalle se recarga
  // (con mayúsculas en la petición, que el Hub guarda en minúsculas) y otra que llega mientras tanto.
  search: permission('permiso-buscar', coordi, 'WebSearch', 'salas libres', 'Busca salas libres', 'internet', 'low', true),
  acta: permission('permiso-acta', coordi, 'Write', 'notas/Acta.MD', 'Escribe el fichero notas/Acta.MD', 'project', 'low', true),
  agenda: permission('permiso-agenda', coordi, 'WebFetch', 'agenda.example', 'Abre agenda.example', 'internet', 'low', true),
  // Para la carrera de la recarga general al reconectar: una que se contesta y otra que llega.
  hora: permission('permiso-hora', coordi, 'WebFetch', 'hora.example', 'Abre hora.example', 'internet', 'low', true),
  tiempo: permission('permiso-tiempo', coordi, 'WebFetch', 'tiempo.example', 'Abre tiempo.example', 'internet', 'low', true),
};
type PermissionName = keyof typeof PERMISSIONS;
type Permission = (typeof PERMISSIONS)[PermissionName];
/** Pendientes, en el orden en que llegaron. */
let permissionsPending: string[] = [];
const permissionById = (id: string) => Object.values(PERMISSIONS).find((p) => p.id === id);
/** Concesiones «para esta sesión», como `list_grants`. */
let grants: Record<string, unknown>[] = [];

/** Llega una petición de permiso; con `cut`, durante un corte (su evento no llega a la app). */
async function requestPermission(name: PermissionName, cut = false) {
  const p = PERMISSIONS[name];
  if (cut) {
    offline = true;
    await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
  }
  permissionsPending = [...permissionsPending.filter((id) => id !== p.id), p.id];
  await event({ type: 'question_asked', question: p });
  await event({ type: 'attention_changed' });
  if (cut) {
    offline = false;
    await emit('omabot:connection', { state: 'connected', socket: 'simulado' });
  }
}

const permissionItem = (p: Permission) => ({
  key: `question:${p.id}`, kind: 'approval', source: 'engine', title: p.explain.summary, bot_id: p.bot_id, ref_id: p.id,
  channel_id: channelFor(p.bot_id),
  // Como el daemon: solo las del turno del encargo de Redactor quedan vinculadas a él.
  task_id: p.bot_id === redactor.id ? TASK_ID : undefined,
  urgency: 'high', options: p.options, grantable: p.grantable,
  created_at_ms: Math.max(Date.now() - 60_000, clock),
});

/** Respuestas que el daemon ficticio ha aceptado, en orden: no debe haber duplicadas. */
const answers: { id: string; answer: string; grant?: boolean }[] = [];
/** `answer_question` falla mientras esté a `true` (la petición sigue pendiente). */
let answerFails = false;
/** `list_questions` falla mientras esté a `true`. */
let questionsFail = false;
/** Con `questionsHeld`, `list_questions` responde con la lista del momento de la llamada al soltarla. */
let questionsHeld: { promise: Promise<void>; release: () => void } | null = null;
let questionsWaiting = 0;
/** Con `briefsHeld`, `list_briefs` (parte del lote de la recarga al reconectar) espera a soltarla. */
let briefsHeld: { promise: Promise<void>; release: () => void } | null = null;
let briefsWaiting = 0;
function holdBriefs(on: boolean) {
  if (on && !briefsHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    briefsHeld = { promise, release };
  } else if (!on && briefsHeld) {
    briefsHeld.release();
    briefsHeld = null;
  }
}
function holdQuestions(on: boolean) {
  if (on && !questionsHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    questionsHeld = { promise, release };
  } else if (!on && questionsHeld) {
    questionsHeld.release();
    questionsHeld = null;
  }
}

const asItem = (q: typeof QUESTION) => ({
  key: `question:${q.id}`, kind: 'question', title: q.question, detail: q.question, bot_id: q.bot_id, ref_id: q.id,
  channel_id: channelFor(q.bot_id),
  // Como el daemon: solo la de Redactor nace en el turno de su encargo y queda vinculada a él;
  // la de Coordi no tiene vínculo y no se atribuye a ningún encargo.
  task_id: q === QUESTION ? TASK_ID : undefined,
  // «hace» se mide con el reloj de la app, no con los saltos de cada evento.
  // Nunca antes del intento (reloj ficticio): una pregunta anterior no es de este intento.
  urgency: 'normal', options: q.options, created_at_ms: Math.max(Date.now() - 60_000, clock),
});
async function attention() {
  if (held) {
    attentionWaiting += 1;
    await held.promise;
    attentionWaiting -= 1;
  }
  if (attentionFails) throw new Error('Fallo simulado al leer «Te necesita»');
  // La de Coordi, más antigua, va primero: «Responder ahora» tiene que elegir la de Redactor.
  // Como el daemon, las aprobaciones van antes que las preguntas.
  const permissions = permissionsPending.flatMap((id) => {
    const p = permissionById(id);
    return p ? [permissionItem(p)] : [];
  });
  // Como el daemon, las tareas fallidas van después de las preguntas.
  const vaultItems = asked ? [{
    key: `question:${asked.id}`, kind: 'question', source: 'secret_request', title: asked.question, bot_id: asked.bot_id,
    ref_id: asked.id, channel_id: channelFor(asked.bot_id), urgency: 'normal', created_at_ms: Math.max(Date.now() - 60_000, clock),
  }] : [];
  const items = [...permissions, ...vaultItems,...(otherPending ? [asItem(OTHER)] : []), ...(asking ? [asItem(QUESTION)] : []),
    ...(taskFailed ? [failedItem()] : []), ...prItems()];
  return { ...emptyReply(), count: items.length, items };
}

/**
 * «PR listo»: dos tareas con «Espera tu aprobación». La de Redactor cambia de cabecera con
 * `pushPr(...)`; la otra solo está para comprobar que la bandeja no salta a ella. Como el daemon, la
 * clave del aviso lleva la cabecera y `approve_merge` se niega si la aprobada ya no es la del PR.
 */
const PR_TASK = 'tarea-saludo';
const prSha = (short: string) => short.padEnd(40, '0');
const prs = new Map<string, { number: number; title: string; head: string; noticed: string; ready: boolean; at: number }>();
/** Cabecera de cada `approve_merge` que llega al daemon ficticio, también los negados. */
const mergeRequests: string[] = [];
const merged: string[] = [];
let mergeTimesOut = false;
let mergeHeld: { promise: Promise<void>; release: () => void } | null = null;
function holdMerge(on: boolean) {
  if (on && !mergeHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    mergeHeld = { promise, release };
  } else if (!on && mergeHeld) {
    mergeHeld.release();
    mergeHeld = null;
  }
}
const putPrTask = (id: string, state: Task['state']) => {
  const pr = prs.get(id)!;
  return putTask({
    id, title: pr.title, state, assigned_bot_id: redactor.id, repo: 'equipo/web', pr_number: pr.number, head_sha: pr.head,
    created_at_ms: now, updated_at_ms: tick(),
  }, 'task_updated');
};
async function readyPr() {
  prs.set(PR_TASK, { number: 42, title: 'Añadir el saludo a la portada', head: prSha('a1b2c3d'), noticed: prSha('a1b2c3d'), ready: true, at: 1 });
  await putPrTask(PR_TASK, 'awaiting_merge');
  await event({ type: 'attention_changed' });
}
async function otherPr() {
  prs.set('tarea-pie', { number: 43, title: 'Corregir el pie de página', head: prSha('9f8e7d6'), noticed: prSha('9f8e7d6'), ready: true, at: prs.get(PR_TASK)!.at + 1 });
  await putPrTask('tarea-pie', 'awaiting_merge');
  await event({ type: 'attention_changed' });
}
/**
 * Commit nuevo en el PR de Redactor. `listo`: todo llega y la versión nueva está lista. `sin-bandeja`:
 * solo `merge_changed`, la bandeja aún trae la anterior. `callado`: ningún evento, lo descubre quien
 * apruebe. `sin-listo`: su CI está en curso y sale de «Te necesita».
 */
async function pushPr(short: string, mode: 'listo' | 'sin-bandeja' | 'callado' | 'sin-listo' = 'listo') {
  const pr = prs.get(PR_TASK)!;
  pr.head = prSha(short);
  pr.ready = mode !== 'sin-listo';
  if (mode === 'callado') return;
  if (mode === 'sin-bandeja') return event({ type: 'merge_changed', task_id: PR_TASK });
  await noticePr();
}
/** La sincronización del daemon alcanza a la forja: aviso de la cabecera actual, al final. */
async function noticePr() {
  const pr = prs.get(PR_TASK)!;
  pr.noticed = pr.head;
  pr.at = Math.max(...[...prs.values()].map(({ at }) => at)) + 1;
  await putPrTask(PR_TASK, pr.ready ? 'awaiting_merge' : 'pr_open');
  await event({ type: 'merge_changed', task_id: PR_TASK });
  await event({ type: 'attention_changed' });
}
const prSummary = (head: string) => `Saluda por su nombre a quien entra (versión ${head.slice(0, 7)}).`;
const prItems = () => [...prs].filter(([, pr]) => pr.ready).sort(([, a], [, b]) => a.at - b.at).map(([id, pr]) => ({
  key: `pr_ready:${id}:${pr.noticed}`, kind: 'pr_ready', source: 'merge_request', title: `PR #${pr.number} listo para fusionar: ${pr.title}`,
  detail: prSummary(pr.noticed), bot_id: redactor.id, channel_id: redactor.channel_id, task_id: id, ref_id: id, urgency: 'normal',
  repo: 'equipo/web', pr_number: pr.number, head_sha: pr.noticed, created_at_ms: Date.now() - 60_000,
}));
function mergeReadiness(id: string) {
  const pr = prs.get(id);
  if (!pr) throw new Error('la tarea no tiene PR');
  return { readiness: {
    task_id: id, repo: 'equipo/web', pr_number: pr.number, pr_url: `https://forja.example/equipo/web/pulls/${pr.number}`,
    pr_title: pr.title, head: 'bot/saludo', base: 'main', head_sha: pr.head, draft: false, merged: false, open: true,
    ci: pr.ready ? 'success' : 'pending', conflicts: false, conflicts_known: true, changes_requested: false, ready: pr.ready,
    blockers: pr.ready ? [] : ['la CI de la cabecera está en curso'],
    jobs: { total: 3, success: pr.ready ? 3 : 1, pending: pr.ready ? 0 : 2, failure: 0, skipped_names: [], skipped_names_truncated: false },
    review_count: 0, behind: false, limitations: 0,
    request: { task_id: id, pr_number: pr.number, head_sha: pr.head, state: 'open', summary: prSummary(pr.head), created_at_ms: now, updated_at_ms: now },
  } };
}
async function approveMerge(id: string, sha: string) {
  mergeRequests.push(sha);
  await mergeHeld?.promise;
  const pr = prs.get(id);
  if (!pr) throw new Error('la tarea no tiene PR');
  if (pr.head !== sha) {
    await noticePr();
    throw new Error(`la cabecera del PR #${pr.number} ha cambiado: aprobaste ${sha.slice(0, 7)} y ahora es ${pr.head.slice(0, 7)}. Revisa los cambios nuevos y vuelve a aprobar`);
  }
  if (mergeTimesOut) throw new Error('la forja no respondió a tiempo al merge: mira el PR antes de volver a intentarlo');
  merged.push(sha);
  await putPrTask(id, 'merged');
  prs.delete(id);
  await event({ type: 'attention_changed' });
  return { approval: { id: 'aprobacion', task_id: id, repo: 'equipo/web', pr_number: pr.number, head_sha: sha, approved_by: 'app', outcome: 'merged', created_at_ms: clock } };
}

/** Contestar como el daemon: una vez; la segunda vez, la pregunta ya no está pendiente. */
async function answerQuestion(id: string, answer: string, grant?: unknown) {
  await responsesHeld?.promise;
  if (answerFails) throw new Error('Fallo simulado al enviar la respuesta');
  if (asked?.id === id) {
    if (answer !== 'No') throw new Error('una petición de secreto solo admite «No»');
    answers.push({ id, answer });
    return settleSecret(answer);
  }
  const permit = permissionById(id);
  if (permit) return answerPermission(permit, answer, grant != null);
  const question = id === QUESTION.id && asking ? QUESTION : id === OTHER.id && otherPending ? OTHER : null;
  if (!question) throw new Error('La pregunta ya no está pendiente');
  answers.push({ id, answer });
  if (question === QUESTION) asking = false;
  else otherPending = false;
  const answered = { ...question, state: 'answered', answer };
  setTimeout(() => void (async () => {
    await event({ type: 'question_answered', question: answered });
    await event({ type: 'attention_changed' });
    // Con la respuesta, Redactor sigue con el encargo en su canal.
    if (question === QUESTION) {
      await record({
        kind: 'message', ts_ms: tick(), bot_id: redactor.id, turn_id: 'turno-redactor', message_id: 'mensaje-redactor-sigue',
        channel_id: 'canal-redactor', author: { kind: 'bot', bot_id: redactor.id }, text: `Sigo con el resumen (respuesta: ${answer}).`,
      });
    }
  })(), 30);
  return { question: answered };
}

/**
 * Decidir un permiso como el daemon: una sola vez por petición. «Para esta sesión» solo con
 * `grantable` y una respuesta afirmativa; crea la concesión de ese bot, acción y alcance.
 */
async function answerPermission(p: Permission, answer: string, grant: boolean) {
  if (!permissionsPending.includes(p.id)) throw new Error('La petición ya no está pendiente');
  if (grant && (!p.grantable || answer === p.on_expiry)) throw new Error('Esta petición no admite «para esta sesión»');
  answers.push({ id: p.id, answer, ...(grant ? { grant: true } : {}) });
  permissionsPending = permissionsPending.filter((id) => id !== p.id);
  const answered = { ...p, state: 'answered', answer };
  if (grant) {
    grants = [...grants, {
      id: `concesion-${p.id}`, bot_id: p.bot_id, approval: p.approval, answer, question_id: p.id, question: p.question,
      created_at_ms: clock, uses: 0,
    }];
  }
  setTimeout(() => void (async () => {
    await event({ type: 'question_answered', question: answered });
    if (grant) await event({ type: 'grants_changed', grants });
    await event({ type: 'attention_changed' });
    if (p.bot_id === redactor.id) {
      await record({
        kind: 'message', ts_ms: tick(), bot_id: redactor.id, turn_id: 'turno-redactor', message_id: `mensaje-${p.id}`,
        channel_id: 'canal-redactor', author: { kind: 'bot', bot_id: redactor.id },
        text: answer === p.on_expiry ? 'Sin permiso: sigo sin hacerlo.' : 'Con permiso: sigo con el resumen.',
      });
    }
  })(), 30);
  return { question: answered };
}

/** Redactor entrega su informe y Coordi lo comunica en el chat. */
async function finish() {
  const task = tasks.find(({ id }) => id === TASK_ID);
  if (!task) throw new Error('No hay encargo que terminar');
  const done: Dispatch = {
    ...dispatches.find(({ id }) => id === DISPATCH_ID)!, state: 'done', summary: REPORT, ended_at_ms: ENDED_AT,
  };
  tick();
  await putDispatch(done);
  await setState(redactor.id, 'idle');
  // El daemon no cambia el estado de una tarea sin PR al recibir el informe.
  await putTask({ ...task, updated_at_ms: clock, note: { text: 'Resumen entregado.', bot_id: redactor.id, at_ms: clock } }, 'task_updated');
  await turnState(redactor.id, 'turno-redactor', 'idle');
  await turnState(coordi.id, 'turno-aviso', 'thinking');
  await post('canal-coordi', { kind: 'bot', bot_id: coordi.id }, `Redactor ha terminado. ${REPORT}`, 'turno-aviso');
  await turnState(coordi.id, 'turno-aviso', 'idle');
}

/** Actualización de fondo tras la entrega: nota nueva en la tarea, el intento y la bandeja otra vez. */
async function touch(note: string) {
  const task = tasks.find(({ id }) => id === TASK_ID);
  if (!task) throw new Error('No hay encargo que actualizar');
  tick();
  await putTask({ ...task, updated_at_ms: clock, note: { text: note, bot_id: redactor.id, at_ms: clock } }, 'task_updated');
  const work = dispatches.find(({ id }) => id === DISPATCH_ID);
  if (work) await putDispatch({ ...work });
  await event({ type: 'attention_changed' });
}

/** Otra tarea («Revisar el texto de la portada») entrega su informe en vivo, sin que nadie la abra. */
async function finishOther() {
  tick();
  await putDispatch({
    id: 'intento-portada', task_id: 'tarea-web', bot_id: redactor.id, dispatched_by: coordi.id, attempt: 1, kind: 'work',
    state: 'done', summary: 'He revisado la portada: dos erratas corregidas.', started_at_ms: clock, ended_at_ms: clock,
  });
}

/** Informe de Redactor al fallar el intento (lo escribe el bot: es un dato). */
const FAILURE = 'No encuentro las notas de la reunión de ayer: la carpeta «notas» está vacía. Sin ellas no puedo resumirla.';
let taskFailed = false;
/** Como el daemon: el bot y el canal del aviso son los de la tarea en ese momento. */
const failedItem = () => {
  const bot = tasks.find(({ id }) => id === TASK_ID)?.assigned_bot_id ?? redactor.id;
  return {
    key: `task_failed:${TASK_ID}:1:1`, kind: 'task_failed', title: 'Tarea fallida: Resumir la reunión de ayer', bot_id: bot,
    channel_id: bots.find(({ id }) => id === bot)?.channel_id, task_id: TASK_ID, ref_id: TASK_ID, urgency: 'normal',
    created_at_ms: Math.max(Date.now() - 60_000, clock),
  };
};
/** `list_dispatches` falla mientras esté a `true`; con `dispatchesHeld`, espera hasta soltarla. */
let dispatchesFail = false;
let dispatchesHeld: { promise: Promise<void>; release: () => void } | null = null;
let dispatchesWaiting = 0;
function holdDispatches(on: boolean) {
  if (on && !dispatchesHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    dispatchesHeld = { promise, release };
  } else if (!on && dispatchesHeld) {
    dispatchesHeld.release();
    dispatchesHeld = null;
  }
}
const FAILURE_2 = 'Tampoco tengo acceso a las notas de ayer.';
/**
 * Durante un corte, Coordi reasigna la tarea fallida a sí mismo y su intento 2 también falla: al
 * reconectar, el aviso es de Coordi y el informe de Redactor (intento 1) ya no es el vigente.
 */
async function reassignFail() {
  const task = tasks.find(({ id }) => id === TASK_ID);
  if (!task) throw new Error('No hay encargo que reasignar');
  offline = true;
  await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
  tick();
  await putDispatch({
    id: `${DISPATCH_ID}-2`, task_id: TASK_ID, bot_id: coordi.id, dispatched_by: coordi.id, attempt: 2, kind: 'work',
    state: 'failed', summary: FAILURE_2, started_at_ms: clock, ended_at_ms: clock,
  });
  await putTask({ ...task, assigned_bot_id: coordi.id, state: 'failed', updated_at_ms: clock }, 'task_updated');
  offline = false;
  await emit('omabot:connection', { state: 'connected', socket: 'simulado' });
}

/**
 * Redactor informa de que no puede y la tarea pasa a fallida, como con el cortacircuitos del
 * daemon: sin PR no se puede «Retomar» y nadie la reintenta solo; lo decide Coordi con la persona.
 * Con `cut`, durante un corte: al reconectar, solo la lectura lo trae.
 */
async function fail(cut = false) {
  const task = tasks.find(({ id }) => id === TASK_ID);
  if (!task) throw new Error('No hay encargo que pueda fallar');
  if (cut) {
    offline = true;
    await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
  }
  tick();
  await putDispatch({ ...dispatches.find(({ id }) => id === DISPATCH_ID)!, state: 'failed', summary: FAILURE, ended_at_ms: ENDED_AT });
  await setState(redactor.id, 'idle');
  await turnState(redactor.id, 'turno-redactor', 'idle');
  taskFailed = true;
  await putTask({ ...task, state: 'failed', updated_at_ms: clock }, 'task_updated');
  await event({ type: 'attention_changed' });
  if (cut) {
    offline = false;
    await emit('omabot:connection', { state: 'connected', socket: 'simulado' });
  }
}

const claudeReady = () => ({ id: 'claude', display_name: 'Claude Code', kind: 'cli', available: true,
  status: { state: 'ready' }, models: [], has_api_key: false, needs_api_key: false });
const openaiEngine = () => ({ id: 'openai', display_name: 'OpenAI', kind: 'api', available: true,
  status: { state: openaiKey ? 'ready' : 'needs_api_key' }, models: [], needs_api_key: true,
  default_base_url: 'https://api.openai.example/v1', ...(openaiKey ? { has_api_key: true } : { has_api_key: false }) });

/** `set_engine_config` del daemon: falla con el siguiente estado de llavero pendiente o guarda. */
async function saveKey(req: Record<string, unknown>) {
  requests.push(String(req.type));
  if (req.type !== 'set_engine_config' || req.engine_id !== 'openai' || typeof req.api_key !== 'string' || !req.api_key) {
    throw { kind: 'daemon', code: 'bad_request' };
  }
  keySaves.push({ engine: String(req.engine_id), attempt: String(req.attempt_id) });
  // El llavero tarda en contestar, como el daemon real: la app llega a pintar el guardado en curso.
  await new Promise((resolve) => setTimeout(resolve, 150));
  const keyring = keyFailures.shift();
  if (keyring) throw { kind: 'daemon', code: 'internal', keyring_status: keyring };
  openaiKey = true;
  return { engine: openaiEngine() };
}

/**
 * `alta=ajustes`: «Nuevo agente» de Ajustes da de alta cualquier bot, como el daemon. Cada petición
 * se apunta en `creations`; con `holdCreate(true)` espera a soltarla y `failCreate(...)` encadena
 * rechazos, con el texto que el puente pasa a la app.
 */
const settingsCreate = query.get('alta') === 'ajustes';
const creations: Record<string, unknown>[] = [];
const createFailures: string[] = [];
/** Con `holdChannel()`, el alta siguiente se guarda sin chat directo hasta `releaseChannel()`. */
let holdChannel = false;
let heldChannel: typeof direct | null = null;
function releaseChannel() {
  holdChannel = false;
  if (heldChannel) channels.push(heldChannel);
  heldChannel = null;
}
let createHeld: { promise: Promise<void>; release: () => void } | null = null;
function holdCreate(on: boolean) {
  if (on && !createHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    createHeld = { promise, release };
  } else if (!on && createHeld) {
    createHeld.release();
    createHeld = null;
  }
}
async function createFromSettings(sent: Record<string, unknown>) {
  // Al daemon le llega JSON, no los objetos reactivos del formulario.
  const req = JSON.parse(JSON.stringify(sent)) as Record<string, unknown>;
  creations.push(req);
  await createHeld?.promise;
  const failure = createFailures.shift();
  if (failure) throw failure;
  if (loseCreate) {
    // El socket cae antes de que el daemon reciba el alta.
    loseCreate = false;
    await drop();
    throw new Error('Conexión cortada');
  }
  const n = bots.length + 1;
  const look = req.mascot as typeof redactor.mascot;
  const bot = {
    ...redactor, id: `bot-nuevo-${n}`, name: String(req.name), template: String(req.template ?? ''), engine: String(req.engine ?? 'default'),
    channel_id: `canal-nuevo-${n}`, created_at_ms: tick(), capabilities: req.capabilities as string[],
    // Como el daemon: forma y estilo aparte de sus equivalentes antiguos, accesorio por defecto,
    // `~/` expandido y sin los campos vacíos.
    mascot: { ...look, kind: 'pompon', material: 'gummy', shape: look.kind, style: look.material, accessory: 'none' },
    ...(req.workdir ? { workdir: String(req.workdir).replace(/^~(?=\/)/, '/inicio-ficticio') } : {}),
    ...(req.soul ? { soul: String(req.soul) } : {}),
    ...(req.instructions ? { instructions: String(req.instructions) } : {}),
  };
  const channel = { ...direct, id: bot.channel_id, name: bot.name.toLowerCase(), created_at_ms: clock, bot_id: bot.id, members: [bot.id] };
  bots.push(bot);
  states.set(bot.id, 'idle');
  messages.set(channel.id, []);
  if (cutOnCreate) {
    // Guardado en el daemon, pero el socket cae antes de responder: ni acuse ni eventos.
    cutOnCreate = false;
    channels.push(channel);
    await drop();
    throw new Error('Conexión cortada');
  }
  if (holdChannel) heldChannel = channel;
  else {
    channels.push(channel);
    await event({ type: 'channel_created', channel });
  }
  await event({ type: 'bot_created', bot });
  return { bot };
}

/**
 * `delete_bot` del daemon para los bots que no son el principal. Cada petición se apunta en
 * `removals`, espera si `holdRemove(true)` y consume el siguiente fallo de `failRemove(...)`:
 * `perdida`, el socket cae antes de retirarlo; `guardada`, cae después, sin acuse ni eventos;
 * `sin-acuse`, se retira sin corte, pero ni el acuse ni los eventos llegan; otro texto, un rechazo.
 */
const removals: string[] = [];
const removeFailures: string[] = [];
let removeHeld: { promise: Promise<void>; release: () => void } | null = null;
function holdRemove(on: boolean) {
  if (on && !removeHeld) {
    let release = () => {};
    const promise = new Promise<void>((resolve) => (release = resolve));
    removeHeld = { promise, release };
  } else if (!on && removeHeld) {
    removeHeld.release();
    removeHeld = null;
  }
}
async function removeBot(id: string) {
  removals.push(id);
  await removeHeld?.promise;
  const failure = removeFailures.shift();
  if (failure === 'perdida') {
    await drop();
    throw new Error('Conexión cortada');
  }
  if (failure && failure !== 'guardada' && failure !== 'sin-acuse') throw failure;
  const i = bots.findIndex((b) => b.id === id);
  if (i < 0) throw `no existe el bot ${id}`;
  if (bots[i].is_front) throw `${bots[i].name} es el bot principal: designa otro (new_front) antes de retirarlo`;
  const [bot] = bots.splice(i, 1);
  states.delete(id);
  const channel = channels.findIndex((c) => c.id === bot.channel_id);
  if (channel >= 0) channels.splice(channel, 1);
  if (failure === 'guardada') await drop();
  if (failure) throw new Error('Conexión cortada');
  await event({ type: 'bot_deleted', bot_id: id });
  return emptyReply();
}

async function reply(req: Record<string, unknown>) {
  requests.push(String(req.type));
  if (req.type === 'delete_bot') return removeBot(String(req.id));
  if (req.type === 'get_bot_files') {
    return { bot: bots.find((bot) => bot.id === req.bot_id), files: ['SOUL.md', 'AGENTS.md'].map((name) => ({ name, content: '', exists: true, max_bytes: 16_384, path: `/inicio-ficticio/${name}` })) };
  }
  if (req.type === 'update_bot' && req.id === coordi.id) {
    coordi.name = String(req.name);
    coordi.engine = String(req.engine);
    coordi.model = typeof req.model === 'string' ? req.model : undefined;
    if (req.mascot) coordi.mascot = req.mascot as typeof coordi.mascot;
    await event({ type: 'bot_updated', bot: { ...coordi } });
    return { bot: { ...coordi } };
  }
  if (req.type === 'create_bot' && settingsCreate) return createFromSettings(req);
  if (req.type === 'create_bot') {
    if (req.template !== redactor.template || req.name !== redactor.name || bots.includes(redactor)) {
      throw new Error('Alta inesperada en la galería');
    }
    redactor.engine = String(req.engine);
    bots.push(redactor);
    channels.push(direct);
    states.set(redactor.id, 'idle');
    messages.set(direct.id, []);
    if (persist) sessionStorage.setItem(SAVED, JSON.stringify({ engine: redactor.engine }));
    if (cutOnCreate) {
      // Guardado en el daemon, pero el socket cae antes de responder: ni acuse ni eventos.
      cutOnCreate = false;
      down = true;
      offline = true;
      await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' });
      throw new Error('Conexión cortada');
    }
    await event({ type: 'channel_created', channel: direct });
    await event({ type: 'bot_created', bot: redactor });
    return { bot: redactor };
  }
  if (req.type === 'list_engines') {
    if (ollamaOnly) {
      return {
        engines: [{ id: 'ollama', display_name: 'Ollama', kind: 'api', available: true, status: { state: 'ready' },
          models: structuredClone(ollamaModels), has_api_key: false, needs_api_key: false }],
        default_engine: 'ollama', checked_at_ms: now,
      };
    }
    if (keyEngines) return { engines: [openaiEngine(), claudeReady()], default_engine: 'claude', checked_at_ms: now };
    return {
      engines: noEngines ? [] : [{ id: 'claude', display_name: 'Claude Code', kind: 'cli', available: true,
        status: { state: needsLogin ? 'needs_login' : 'ready' }, models: [], has_api_key: false, needs_api_key: false }],
      default_engine: 'claude', checked_at_ms: now,
    };
  }
  if (req.type === 'retry_turn') return retryTurn(String(req.message_id));
  if (req.type === 'list_tasks') return { ...emptyReply(), tasks };
  if (req.type === 'attention') return attention();
  if (req.type === 'list_questions') {
    // Falla al reconectar mientras `questionsFail`: la bandeja llega, pero sin el detalle.
    if (questionsFail) throw new Error('Fallo simulado al leer las preguntas');
    const questions = [
      ...permissionsPending.flatMap((id) => permissionById(id) ?? []), ...(asking ? [QUESTION] : []), ...(otherPending ? [OTHER] : []),
      ...(asked ? [asked] : []),
    ];
    // Retenida: la foto se toma ahora y llega al soltarla, ya vieja.
    if (questionsHeld) {
      questionsWaiting += 1;
      await questionsHeld.promise;
      questionsWaiting -= 1;
    }
    return { ...emptyReply(), questions };
  }
  if (req.type === 'list_grants') return { ...emptyReply(), grants };
  if (req.type === 'list_briefs' && briefsHeld) {
    // Retiene el lote de la recarga general al reconectar después de leer las preguntas.
    briefsWaiting += 1;
    await briefsHeld.promise;
    briefsWaiting -= 1;
  }
  if (req.type === 'answer_question') return answerQuestion(String(req.id), String(req.answer), req.grant);
  if (req.type === 'merge_readiness' && prs.size) return mergeReadiness(String(req.task_id));
  if (req.type === 'approve_merge') return approveMerge(String(req.task_id), String(req.head_sha));
  if (req.type === 'provide_secret') return provideSecret(String(req.question_id), String(req.value));
  if (req.type === 'answer_questions') {
    if (req.skip_stale !== true || req.grant != null) throw new Error('Respuesta de grupo inesperada');
    const ids = req.ids as string[];
    // En el primer lote caduca una y dos fallan sin resolverse. Solo se devuelven las confirmadas.
    const partial = ids.includes(PERMISSIONS.stale.id);
    const questions = [];
    for (const id of ids) {
      if (id === PERMISSIONS.stale.id) {
        permissionsPending = permissionsPending.filter((pending) => pending !== id);
      } else if (!partial || ![PERMISSIONS.retry.id, PERMISSIONS.last.id].includes(id)) {
        questions.push((await answerQuestion(id, String(req.answer))).question);
      }
    }
    return { questions };
  }
  if (req.type === 'list_dispatches' && dispatchesHeld) {
    dispatchesWaiting += 1;
    await dispatchesHeld.promise;
    dispatchesWaiting -= 1;
  }
  if (req.type === 'list_dispatches' && dispatchesFail) throw new Error('Fallo simulado al leer los intentos');
  if (req.type === 'list_dispatches') return { ...emptyReply(), dispatches: dispatches.filter(({ task_id }) => task_id === req.task_id) };
  if (req.type === 'list_messages') return { ...emptyReply(), messages: messages.get(String(req.channel)) ?? messages.get(channels.find(({ name }) => name === req.channel)?.id ?? '') ?? [] };
  if (req.type === 'list_templates') {
    return { ...emptyReply(), ...(settingsCreate ? { groups: [{ id: 'assistant', name: 'Asistentes' }] } : {}), templates: [
      { id: 'assistant', name: 'Asistente', blurb: 'Encargos generales.', group: 'assistant', soul: '', instructions: '', capabilities: ['memory'], mascot: mascot('#7dcfff') },
      { id: 'writer', name: 'Redactor', blurb: 'Escribe y revisa textos.', group: 'assistant', soul: '', instructions: '', capabilities: ['memory'], mascot: mascot('#9ece6a', 'nube') },
      { id: 'researcher', name: 'Investigador', blurb: 'Busca y resume.', group: 'assistant', soul: '', instructions: '', capabilities: ['memory'], mascot: mascot('#bb9af7') },
    ] };
  }
  if (req.type === 'get_permission_mode') return { global: 'auto', effective: 'auto' };
  if (req.type === 'bot_timeline') {
    if (timelineFails) throw new Error('Fallo simulado al leer la actividad');
    const mine = timeline.filter(({ bot_id }) => bot_id === req.bot_id);
    return { entries: mine.slice(-Number(req.limit ?? 100)) };
  }
  return emptyReply();
}

mockWindows('main');
mockIPC(async (command, args) => {
  if (command === 'visibility') return true;
  if (command === 'connection') return { state: down ? 'disconnected' : 'connected', socket: 'simulado' };
  if (down) throw new Error('Sin conexión con el daemon');
  // Como el servicio que no ofrece el modo Autónomo: sin esta respuesta el chat enseña «Sin confirmar».
  if (command === 'bot_autonomy') throw 'unsupported';
  if (command === 'status') {
    return { type: 'status', daemon_version: appVersion, protocol_version: 1, uptime_ms: 60_000, bots: bots.length, channels: channels.length, default_engine: 'claude',
      onboarding_bot_id: fresh && coordi.engine === 'default' ? coordi.id : undefined };
  }
  if (command === 'list_bots') return structuredClone(bots);
  if (command === 'list_channels') return structuredClone(channels);
  if (command === 'bot_states') return bots.map(({ id }) => ({ bot_id: id, state: states.get(id) ?? 'idle' }));
  if (command === 'list_messages') {
    const name = String((args as { channel?: string })?.channel ?? '');
    return messages.get(channels.find((c) => c.name === name || c.id === name)?.id ?? '') ?? [];
  }
  if (command === 'send_message') {
    const { channel, text, attachments, clientId } = args as { channel: string; text: string; attachments: string[]; clientId?: string };
    const id = channels.find((c) => c.id === channel || c.name === channel)?.id ?? channel;
    attempts.push({ channel: id, clientId });
    if (holdSends) await new Promise<void>((go) => heldSends.push(go));
    // Como `accept_message_once`: el mismo `client_id` en el mismo canal no crea otro mensaje.
    const known = clientId ? messages.get(id)?.find((m) => m.client_id === clientId) : undefined;
    if (known) return { channel_id: id, message_id: known.id, bot_id: coordi.id, reply_id: `turno-${known.id}`, delivery: 'queued' };
    const cut = cutOnSend;
    cutOnSend = null;
    if (cut) await drop();
    if (cut === 'perdido') throw new Error('Conexión cortada');
    sent.push({ channel: id, text, attachments });
    // Como el daemon en la misma máquina: el mensaje, la tarea y el intento llevan la hora de la app,
    // posterior a la del envío pendiente.
    if (cut === 'cerrado') clock = Math.max(clock, Date.now());
    const message = await post(id, { kind: 'human' }, text, undefined, clientId);
    if (directReplies && !cut && id === coordi.channel_id) {
      // Coordi está libre: el turno empieza ya y la app pinta su hueco con el acuse.
      const turnId = `turno-coordi-${++turnSeq}`;
      setTimeout(() => void coordiTurn(message, turnId), 50);
      return { channel_id: id, message_id: message.id, bot_id: coordi.id, reply_id: turnId, delivery: 'started' };
    }
    if (cut === 'cerrado') {
      await delegate(text);
      await finish();
      throw new Error('Conexión cortada');
    }
    // El turno de Coordi llega después del acuse, como en el daemon.
    const turn = () => { if (id === 'canal-coordi') setTimeout(() => void delegate(text), 50); };
    if (cut === 'recibido') {
      afterReconnect.push(turn);
      throw new Error('Conexión cortada');
    }
    turn();
    return { channel_id: id, message_id: message.id, bot_id: coordi.id, reply_id: `turno-${clock}`, delivery: 'queued' };
  }
  if (command === 'request') return reply((args as { req: Record<string, unknown> }).req);
  if (command === 'request_structured' && keyEngines) return saveKey((args as { req: Record<string, unknown> }).req);
  return undefined;
}, { shouldMockEvents: true });

Object.assign(window, {
  __journey: {
    get team() { return store.bots.map(({ name, engine }) => ({ name, engine })); },
    get sent() { return sent; },
    react: (state: 'idle' | 'celebrating' | 'sleeping') => setState(coordi.id, state),
    get requests() { return requests; },
    finish,
    touch,
    finishOther,
    /** Abre una tarea sin pedir foco, como un enlace a la tarea. */
    openTask: (taskId: string) => store.openTasks({ taskId }),
    finishOffline,
    cut,
    reconnect,
    fail,
    reassignFail,
    failDispatches: (fails: boolean) => { dispatchesFail = fails; },
    holdDispatches,
    get dispatchesWaiting() { return dispatchesWaiting; },
    failTimeline: (fails: boolean) => { timelineFails = fails; },
    ask,
    askOther,
    askSecret,
    failDelivery,
    /** Una entrada por secreto guardado: si era el valor ficticio esperado. */
    get secretDeliveries() { return secretDeliveries; },
    holdResponses,
    readyPr,
    otherPr,
    pushPr,
    noticePr,
    holdMerge,
    timeoutMerge: (on: boolean) => { mergeTimesOut = on; },
    get mergeRequests() { return mergeRequests; },
    get merged() { return merged; },
    askOffline,
    get answers() { return answers; },
    requestPermission,
    get grants() { return grants; },
    failAttention: (fails: boolean) => { attentionFails = fails; },
    holdAttention,
    get attentionWaiting() { return attentionWaiting; },
    failAnswer: (fails: boolean) => { answerFails = fails; },
    failQuestions: (fails: boolean) => { questionsFail = fails; },
    holdQuestions,
    get questionsWaiting() { return questionsWaiting; },
    holdBriefs,
    get briefsWaiting() { return briefsWaiting; },
    /** Lo que haría el daemon al cambiar la bandeja: la app vuelve a leerla. */
    attentionChanged: () => event({ type: 'attention_changed' }),
    connection: (state: 'connected' | 'disconnected') => emit('omabot:connection', { state, socket: 'simulado' }),
    view: () => store.view,
    /** La persona inicia sesión fuera de omaBOT: la siguiente lectura del catálogo lo ve listo. */
    login: () => { needsLogin = false; },
    /** La persona descarga un modelo de Ollama fuera de omaBOT: la siguiente lectura lo ve. */
    pullModel: () => { ollamaModels = [{ id: 'qwen3:8b', display_name: 'Qwen 3 8B' }]; },
    get coordiModel() { return coordi.model ?? null; },
    /** Los siguientes guardados de clave fallan, uno por estado de llavero (`locked`, `timeout`…). */
    failKey: (...statuses: string[]) => { keyFailures.push(...statuses); },
    /** Guardados de clave pedidos al daemon (motor e intento; nunca la clave). */
    get keySaves() { return keySaves; },
    /** El siguiente `create_bot` guarda el alta y corta la conexión antes de responder. */
    cutOnCreate: () => { cutOnCreate = true; },
    /** El siguiente `create_bot` de Ajustes se pierde con el corte, sin guardarse. */
    loseCreate: () => { loseCreate = true; },
    /** Agentes guardados en el daemon ficticio, los conozca ya la app o no. */
    get saved() { return bots.map(({ name }) => name); },
    /** Altas pedidas desde Ajustes (`alta=ajustes`), también las rechazadas. */
    get creations() { return creations; },
    holdCreate,
    /** Retiradas pedidas (id de cada bot), también las fallidas. */
    get removals() { return removals; },
    failRemove: (...modes: string[]) => { removeFailures.push(...modes); },
    holdRemove,
    holdChannel: () => { holdChannel = true; },
    releaseChannel,
    failCreate: (...messages: string[]) => { createFailures.push(...messages); },
    /** El siguiente `send_message` corta la conexión antes del acuse (`perdido`, `recibido` o `cerrado`). */
    cutOnSend: (mode: SendCut) => { cutOnSend = mode; },
    get attempts() { return attempts; },
    get down() { return down; },
    /** Al reconectar, repite el evento del mensaje guardado durante el corte. */
    echoOnReconnect: () => { echoOnReconnect = true; },
    holdSends: () => { holdSends = true; },
    releaseSends,
    get sendsWaiting() { return heldSends.length; },
    /** Coordi contesta él mismo y sus siguientes turnos fallan, uno por modo (`motor`, `parcial`, `corte`). */
    failTurn: (...modes: TurnFailure[]) => { directReplies = true; turnFailures.push(...modes); },
    get retries() { return retries; },
    holdRetries: () => { holdRetries = true; },
    releaseRetries: () => { holdRetries = false; for (const go of heldRetries.splice(0)) go(); },
    get retriesWaiting() { return heldRetries.length; },
  },
});

localStorage.removeItem('omabot.seenResults');
store.seenResults = [];
if (restored) {
  // App reabierta: decide con el perfil que guardó (progreso de la guía) y lo que lee del daemon.
} else if (start === 'alta') {
  // IA ya elegida en la guía: queda preparar el equipo, todavía sin Redactor.
  coordi.engine = 'claude';
  localStorage.setItem(`omabot.onboarding.${coordi.id}`, JSON.stringify({ engine: 'claude', access: 'claude', progress: 'team' }));
  store.view = { kind: 'team-onboarding' };
} else if (fresh) {
  // La app decide qué mostrar al arrancar con Coordi sin configurar.
  localStorage.removeItem(`omabot.onboarding.${coordi.id}`);
} else {
  localStorage.setItem(`omabot.onboarding.${coordi.id}`, JSON.stringify({ engine: 'claude', access: 'claude', progress: start === 'team' ? 'team' : 'complete' }));
  store.view = start === 'team' ? { kind: 'team-onboarding' } : start === 'tasks' ? { kind: 'tasks' } : { kind: 'chat' };
}
const target = document.querySelector<HTMLElement>('#app');
if (!target) throw new Error('Falta el contenedor de la galería');
mount(App, { target });
document.documentElement.dataset.galleryReady = 'true';
