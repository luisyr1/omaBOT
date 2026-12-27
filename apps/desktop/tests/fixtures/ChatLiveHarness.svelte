<script lang="ts">
  // Conversación de prueba con datos ficticios: el chat y la tienda son los reales; la API responde
  // aquí. `window.__chat` prepara escenas y manda los mismos eventos que omabotd.
  import Chat from '../../src/lib/Chat.svelte';
  import { api } from '../../src/lib/api';
  import { store, type UiMessage } from '../../src/lib/store.svelte';
  import type { Bot, DaemonEvent, Dispatch, Question } from '../../src/lib/types';

  const mascot = (kind: string, color: string, eyes: string) => ({ kind, color, eyes, material: 'solido' }) as Bot['mascot'];
  const coord = { id: 'coordi', name: 'Coordi', engine: 'fake', is_front: true, mascot_seed: 1, created_at_ms: 0,
    capabilities: ['coordination'] } as Bot;
  const writer = { ...coord, id: 'redactor', name: 'Redactor', is_front: false, mascot_seed: 6, capabilities: [],
    channel_id: 'dm-redactor', mascot: mascot('nube', '#9ece6a', 'puntos') } as Bot;
  const reviewer = { ...writer, id: 'lupa', name: 'Lupa', mascot_seed: 9, channel_id: 'dm-lupa',
    mascot: mascot('hexagono', '#ff9e64', 'uno') } as Bot;

  const MIN = 60_000;
  const at = (minutesAgo: number) => Date.now() - minutesAgo * MIN;
  let seq = 0;
  const say = (bot_id: string | null, text: string, ago: number, extra: Partial<UiMessage> = {}): UiMessage => ({
    id: `m-${++seq}`, channel_id: 'general', bot_id, text, created_at_ms: at(ago), streaming: false, attachments: [],
    ...(bot_id ? { completedReply: true } : {}), ...extra,
  });

  const RICH = `He preparado el **resumen del trimestre**. Lo importante cabe en tres ideas:

1. Las ventas suben un 12 % respecto al trimestre anterior.
2. El coste de envío baja, sobre todo en la zona norte.
3. Queda pendiente cerrar el acuerdo con el nuevo proveedor.

| Zona | Ventas | Cambio |
| --- | --- | --- |
| Norte | 48.200 € | +18 % |
| Centro | 31.050 € | +9 % |
| Sur | 22.700 € | +4 % |

> Los datos del sur son provisionales hasta el viernes.

## Cómo se calculó

- Sumé las facturas de cada zona.
- Quité las devoluciones.
  - También las parciales.

\`\`\`js
// Total por zona, sin devoluciones
const total = facturas
  .filter((f) => !f.devuelta)
  .reduce((suma, f) => suma + f.importe, 0);
\`\`\`

El fichero queda en \`informes/trimestre.md\`.`;

  function reset() {
    store.bots = [coord, writer, reviewer];
    store.channels = [
      { id: 'general', name: 'general', created_at_ms: 0 },
      { id: 'dm-redactor', name: 'dm-redactor', bot_id: 'redactor', created_at_ms: 0 },
      { id: 'dm-lupa', name: 'dm-lupa', bot_id: 'lupa', created_at_ms: 0 },
      { id: 'edicion', name: 'edición', members: ['coordi', 'redactor', 'lupa'], reply_mode: 'all', created_at_ms: 0 },
    ];
    store.connection = { state: 'connected', socket: 'prueba', capabilities: ['orient_turn', 'send_queued_now'] };
    store.status = { bots: 3 } as typeof store.status;
    store.teamLoad = 'ready';
    store.view = { kind: 'chat' };
    store.current = 'general';
    store.messages = {};
    store.chatDispatches = [];
    store.questions = [];
    store.queues = {};
    store.drafts = {};
    store.outbox = [];
    store.states = {};
    store.tasks = [
      { id: 't1', title: 'Resumir las ventas del trimestre', state: 'in_progress', created_at_ms: 0, updated_at_ms: 0 },
      { id: 't2', title: 'Repasar el informe antes de enviarlo', state: 'in_progress', created_at_ms: 0, updated_at_ms: 0 },
    ];
  }

  const dispatch = (id: string, bot_id: string, ago: number, extra: Partial<Dispatch> = {}): Dispatch => ({
    id, task_id: 't1', dispatched_by: 'coordi', bot_id, attempt: 1, state: 'running', started_at_ms: at(ago), ...extra,
  });

  const base = { bot_id: 'coordi', channel_id: 'general', urgency: 'normal', state: 'pending', created_at_ms: Date.now() } as const;
  const QUESTIONS: Record<string, Question> = {
    permiso: { ...base, id: 'q-permiso', question: 'Permiso', options: ['Permitir', 'Denegar'], on_expiry: 'Denegar',
      expires_at_ms: Date.now() + 50 * MIN, grantable: true, approval: { action: 'tool:WebFetch', scope: 'calendario.example' }, origin: 'chat',
      explain: { tool: 'WebFetch', request: 'https://calendario.example/semana', summary: 'Abre una página de «calendario.example»',
        risk: 'low', effect: 'internet', task_title: 'Preparar la agenda de la semana',
        why: 'Es la primera vez que visita esa página.' } } as Question,
    riesgo: { ...base, bot_id: 'redactor', id: 'q-riesgo', question: 'Permiso', options: ['Permitir', 'Denegar'], on_expiry: 'Denegar',
      urgency: 'high', expires_at_ms: Date.now() + 90 * MIN, approval: { action: 'tool:Bash', scope: 'rm -r copias' }, origin: 'chat',
      explain: { tool: 'Bash', request: 'rm -r copias/2025', summary: 'Borra la carpeta «copias/2025» y todo lo que contiene',
        risk: 'high', effect: 'outside', task_title: 'Liberar espacio', warnings: ['Borra ficheros sin papelera.'],
        touches: ['copias/2025'], why: 'Borrar no se puede deshacer.' } } as Question,
    pregunta: { ...base, id: 'q-pregunta', question: '¿Envío el informe hoy o espero a los datos del viernes?',
      options: ['Hoy', 'Esperar al viernes'] } as Question,
    sino: { ...base, id: 'q-sino', question: '¿Seguimos con el mismo formato que el mes pasado?', options: ['Sí', 'No'] } as Question,
    formulario: { ...base, id: 'q-form', question: 'Formulario', form: { prompt: '¿Cómo quieres el informe?', steps: false, fields: [
      { id: 'tono', label: 'Tono', kind: 'choice', options: ['Cercano', 'Formal'], default: ['Cercano'] },
      { id: 'partes', label: 'Qué incluir', kind: 'multi', options: ['Gráficos', 'Tabla de ventas', 'Conclusiones'], default: ['Conclusiones'] },
      { id: 'titulo', label: 'Título', kind: 'text', optional: true }] } } as unknown as Question,
    secreto: { ...base, id: 'q-secreto', question: 'Necesito la clave del correo de pruebas.', secret: { name: 'CLAVE_CORREO' } } as Question,
  };

  const SCENES: Record<string, () => void> = {
    vacio() {},
    vacioDirecto() { store.current = 'dm-redactor'; },
    sinConexion() { store.connection = { ...store.connection, state: 'disconnected' }; },
    charla() {
      store.messages.general = [
        say(null, '¿Me preparas el resumen del trimestre? Que @Redactor saque los números.', 1560),
        say('coordi', 'Claro. Se lo paso a Redactor y te aviso cuando esté.', 1559),
        say('coordi', 'Mientras tanto, ¿quieres que añada la comparación con el año pasado?', 1558),
        say(null, 'Sí, por favor', 1557),
        say(null, 'Y ponlo en una tabla, que se lee mejor.', 1556),
        say('coordi', RICH, 32),
        say(null, '> Los datos del sur son provisionales hasta el viernes.\n\n¿Esperamos entonces?', 5, { in_reply_to: 'm-6' }),
        say('coordi', 'Yo esperaría: solo son dos días y evitamos corregirlo después.', 4),
      ];
      store.chatDispatches = [
        dispatch('d1', 'redactor', 1558.5, { state: 'done', ended_at_ms: at(40), summary: 'Informe con las ventas por zona y la tabla comparativa.', next: 'Revisarlo antes de enviarlo.' }),
        dispatch('d2', 'lupa', 3, { task_id: 't2', kind: 'review' }),
      ];
      store.states = { lupa: 'working' };
    },
    grupo() {
      store.current = 'edición';
      const g = { channel_id: 'edicion' };
      store.messages.edicion = [
        say(null, '@todos ¿cómo va el informe?', 20, g),
        say('redactor', 'El texto está terminado.', 19, g),
        say('redactor', 'Solo me falta el título.', 19, g),
        say('lupa', 'Yo lo repaso en cuanto tenga título. De momento no veo nada raro en los números.', 18, g),
        say('coordi', 'Perfecto. @Redactor, propón dos títulos y elegimos.', 17, g),
        say(null, 'Me gusta la idea.', 16, g),
      ];
    },
    parte() {
      const list = (...titles: string[]) => ({ total: titles.length, items: titles.map((title, i) => ({ title, task_id: `t${i + 1}` })) });
      store.messages.general = [say(null, 'Parte del día', 1, { id: 'parte', system: true })];
      store.briefs = { parte: { message_id: 'parte', created_at_ms: at(1), updated_at_ms: at(1), since_ms: at(1440), content: {
        needs_you: list('Aprobar la compra de material'), done: list('Resumir las ventas del trimestre', 'Ordenar las facturas'),
        failed: list('Enviar el boletín'), in_progress: list('Repasar el informe') } } } as unknown as typeof store.briefs;
    },
    largo() {
      store.messages.general = Array.from({ length: 200 }, (_, i) => say(i % 3 ? 'coordi' : null,
        i % 3 ? `Respuesta ${i}. Texto de ejemplo para comprobar que el historial largo se lee y se desplaza bien.` : `Mensaje ${i}`, 400 - i));
    },
    largoBreve() { SCENES.largo(); store.messages.general = store.messages.general.slice(-40); },
  };

  function apply(e: unknown) { store.apply(e as DaemonEvent); }

  store.loadLastUsage = async () => {};
  store.loadHistory = async () => {};
  store.loadAttention = async () => {};
  api.compactionThreshold = async () => { throw new Error('sin umbral'); };
  let failNext = false;
  api.answerQuestion = (async (id: string, answer: string) => {
    await new Promise((resolve) => setTimeout(resolve, 60));
    if (failNext) { failNext = false; throw new Error('fallo de prueba'); }
    return { question: { id, answer } };
  }) as unknown as typeof api.answerQuestion;
  api.listQuestions = async () => $state.snapshot(store.questions) as Question[];
  let pendingSend: { channel: string; text: string; clientId: string; resolve: (value: Awaited<ReturnType<typeof api.sendMessage>>) => void } | undefined;
  api.sendMessage = (channel, text, _attachments, _mode, opts) => new Promise((resolve) => {
    if (!opts?.clientId) throw new Error('Falta el identificador del envío');
    pendingSend = { channel, text, clientId: opts.clientId, resolve };
  });

  reset();
  Object.assign(window, {
    __chat: {
      scene(name: string) { reset(); SCENES[name](); },
      ask(name: string) { store.questions = [...store.questions, { ...QUESTIONS[name] }]; },
      failNextAnswer() { failNext = true; },
      confirmSend(id: string) {
        const send = pendingSend;
        if (!send) throw new Error('No hay envío pendiente');
        pendingSend = undefined;
        apply({ type: 'message_created', message: { id, channel_id: send.channel, client_id: send.clientId,
          text: send.text, created_at_ms: Date.now(), author: { kind: 'human' } } });
        send.resolve({ message_id: id, channel_id: send.channel, bot_id: 'coordi', reply_id: 'reply', delivery: 'queued' });
      },
      delta(id: string, delta: string, bot_id = 'coordi') { apply({ type: 'message_delta', channel_id: 'general', message_id: id, bot_id, delta }); },
      tool(id: string, tool: string, detail?: string) { apply({ type: 'tool_activity', message_id: id, bot_id: 'coordi', tool, detail }); },
      done(id: string, text: string) { apply({ type: 'message_done', channel_id: 'general', message_id: id, bot_id: 'coordi', text }); },
      message(bot_id: string | null, text: string) {
        apply({ type: 'message_created', message: { id: `m-${++seq}`, channel_id: 'general', text, created_at_ms: Date.now(),
          author: bot_id ? { kind: 'bot', bot_id } : { kind: 'human' } } });
      },
      /** Llega historia anterior por arriba, como tras reconectar. */
      prepend(n: number) {
        store.messages.general = [...Array.from({ length: n }, (_, i) => say('coordi', `Recuperado ${i}`, 900 - i)), ...store.messages.general];
      },
      state(id: string, value: string) { store.states[id] = value as 'idle'; },
      attach() {
        const pixel = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='80' height='60'%3E%3Crect width='80' height='60' fill='%2373a'/%3E%3Ccircle cx='55' cy='22' r='10' fill='%23fc6'/%3E%3C/svg%3E";
        store.drafts = { general: [
          { key: 1, name: 'captura del panel.png', size: 48_200, kind: 'image', preview: pixel, status: 'ready' },
          { key: 2, name: 'ventas.xlsx', size: 18_400, kind: 'file', status: 'uploading' },
          { key: 3, name: 'enorme.zip', size: 98_400_000, kind: 'file', status: 'error', error: 'Pesa demasiado' },
        ] };
      },
      queue() {
        store.queues = { coordi: [{ id: 'c1', bot_id: 'coordi', channel_id: 'general', text: 'Y luego prepara el correo para el equipo.', origin: 'human', editable: true, created_at_ms: 0 }] } as unknown as typeof store.queues;
      },
      outbox(status: 'sending' | 'unsent') {
        store.outbox = [{ client_id: 'c-1', channel_id: 'general', text: 'Un último detalle: añade la fecha.', mode: 'queue', attachments: [],
          created_at_ms: Date.now(), status, error: status === 'unsent' ? 'Sin conexión.' : undefined }];
      },
      skin(id: string) { document.documentElement.dataset.skin = id; },
    },
  });
</script>

<div style="height: 100vh; display: grid"><Chat /></div>
