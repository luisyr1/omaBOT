// Catálogo local de complementos (#933): metadatos incluidos en la app, búsqueda y filtros.
// No llama a la red ni al daemon. Lo pendiente es solo descriptivo: no amplía `PluginKind`.
import { fold } from './palette.ts';
import {
  CAP_COORDINATION, CAP_DEV, CAP_REVIEW, pluginCap,
  type Bot, type GatewayKind, type GatewayStatus, type Plugin, type PluginKind,
} from './types.ts';

export const FORGES: Record<
  PluginKind,
  { title: string; blurb: string; urlPlaceholder: string; urlHint: string; tokenHint: string }
> = {
  github: {
    title: 'GitHub',
    blurb: 'Issues y pull requests en github.com o GitHub Enterprise.',
    urlPlaceholder: 'github.com',
    urlHint: 'Vacío para github.com. GitHub Enterprise: https://host/api/v3',
    tokenHint: 'Token de acceso personal (fine-grained) con permisos de issues y pull requests.',
  },
  gitea: {
    title: 'Gitea / Forgejo',
    blurb: 'Tus proyectos, incidencias y pull requests en Gitea o Forgejo.',
    urlPlaceholder: 'https://git.ejemplo.net',
    urlHint: 'URL de la instancia (también sirve con subruta).',
    tokenHint: 'Token de acceso de la cuenta con la que trabajarán los bots.',
  },
};

export const GATEWAYS: Record<GatewayKind, { label: string; mark: string; setup: string }> = {
  telegram: { label: 'Telegram', mark: 'TG', setup: 'Crea un bot con @BotFather.' },
  slack: { label: 'Slack', mark: 'SL', setup: 'Instala una app de Slack con Socket Mode.' },
  discord: { label: 'Discord', mark: 'DC', setup: 'Crea un bot en el portal de Discord.' },
};

export const CATEGORIES = {
  code: 'Código', messaging: 'Mensajería', office: 'Correo y agenda', marketing: 'Marketing',
} as const;
export const ROUTES = {
  personal: 'Token de acceso', bot: 'Token de bot y emparejamiento',
  account: 'Autorización de cuenta', local: 'Material local, sin cuenta',
} as const;
export const AVAILABILITIES = {
  configured: 'Configurado', available: 'Sin configurar', pending: 'Pendiente', unknown: 'Sin confirmar',
} as const;

export type Category = keyof typeof CATEGORIES;
export type Route = keyof typeof ROUTES;
export type Availability = keyof typeof AVAILABILITIES;

/** Material ficticio incluido en la app. Verlo no guarda nada ni usa la red. */
export interface Demo { request: string; material: string[]; result: string }

export type Target =
  | { type: 'forge'; kind: PluginKind }
  | { type: 'gateway'; kind: GatewayKind }
  | { type: 'google' }
  | { type: 'pending'; issue: number; demo: Demo };

export interface Complement {
  id: string;
  title: string;
  blurb: string;
  category: Category;
  route: Route;
  /** Tareas y sinónimos con los que una persona lo buscaría. */
  tasks: string;
  requirements: string;
  account: string;
  actions: string[];
  requested: string;
  dataOut: string;
  revoke: string;
  target: Target;
}

const forge = (kind: PluginKind): Complement => ({
  id: kind,
  title: FORGES[kind].title,
  blurb: FORGES[kind].blurb,
  category: 'code',
  route: 'personal',
  tasks: 'revisar un PR, pull request, revisión de código, abrir incidencias, issue, tarea, repositorio, programar, forja, git',
  requirements: kind === 'github'
    ? 'Una cuenta de GitHub, un token y acceso al repositorio.'
    : 'La URL de tu instancia, un token y acceso al repositorio.',
  account: 'La cuenta dueña del token.',
  actions: ['Crear, leer y asignar issues', 'Abrir y actualizar PR', 'Leer cambios y CI, y publicar revisiones'],
  requested: FORGES[kind].tokenHint,
  dataOut: `Lo que los bots escriban en issues, PR y revisiones, y el código de las ramas que publiquen. Va a ${
    kind === 'github' ? 'github.com o a tu GitHub Enterprise' : 'la instancia que indiques'}.`,
  revoke: 'Quita el permiso a un agente en su panel, o pulsa «Quitar» en la conexión: borra el token del llavero y retira el permiso a todos los agentes. Después, revoca el token en el servicio de proyectos.',
  target: { type: 'forge', kind },
});

const gateway = (kind: GatewayKind): Complement => {
  const { label, setup } = GATEWAYS[kind];
  return {
    id: kind,
    title: label,
    blurb: `Habla con tu equipo de bots desde ${label}.`,
    category: 'messaging',
    route: 'bot',
    tasks: 'hablar con el equipo desde el móvil, teléfono, chat, mensaje, avisos, notificaciones, parte diario, aprobar, pasarela, mensajería',
    requirements: `${setup} Luego, empareja tu chat con un código.`,
    account: `Un bot de ${label} creado por ti.`,
    actions: ['Escribir a los bots y leer sus respuestas', 'Contestar preguntas y parar el trabajo', 'Recibir avisos y el parte diario'],
    requested: `El token del bot${kind === 'slack' ? ' y el de aplicación' : ''}. Viene apagada y solo atiende a chats privados si no lo cambias.`,
    dataOut: `Los mensajes, avisos y ficheros que se envían al chat emparejado pasan por ${label}.`,
    revoke: `Desempareja un chat, o pulsa «Quitar ${label}» en Pasarelas: la apaga, borra el token del llavero y olvida los chats. Después, revoca el token en ${label}.`,
    target: { type: 'gateway', kind },
  };
};

const pending = (
  issue: number,
  demo: Demo,
  entry: Pick<Complement, 'id' | 'title' | 'blurb' | 'category' | 'route' | 'tasks'>,
): Complement => ({
  ...entry,
  requirements: 'Todavía no se puede configurar. El ejemplo no necesita nada.',
  account: 'Ninguna. omaBOT aún no puede conectarla.',
  actions: [],
  requested: 'Ninguno. Los permisos se decidirán cuando se implemente.',
  dataOut: 'Nada. El ejemplo usa material ficticio incluido en la app.',
  revoke: 'No hay acceso que quitar. El ejemplo se descarta sin dejar nada guardado.',
  target: { type: 'pending', issue, demo },
});

const MAIL_TASKS = 'correo, correo electrónico, email, e-mail, mail, buzón, bandeja de entrada, responder mensajes, redactar, borrador, preparar una reunión, mañana';
const MAIL_DEMO: Demo = {
  request: '«Dime qué correo corre más prisa y prepara una respuesta».',
  material: [
    'Vega Ficticia: «¿Nos vemos el jueves para cerrar el presupuesto?»',
    'Boletín Inventado: «Novedades de la semana»',
  ],
  result: 'Primero, el de Vega. Borrador: «Hola, Vega: el jueves me viene bien. ¿A las 10:00?»',
};

export const COMPLEMENTS: readonly Complement[] = [
  forge('github'),
  forge('gitea'),
  gateway('telegram'),
  gateway('slack'),
  gateway('discord'),
  {
    id: 'google-calendar',
    title: 'Google Calendar',
    blurb: 'Ver tu agenda de hoy en omaBOT, solo para leerla.',
    category: 'office',
    route: 'account',
    tasks: 'preparar una reunión, agenda, cita, evento, horario, calendario, Google, mañana, hoy',
    requirements: 'Una cuenta de Google y unos diez minutos para crear tu propia llave, con ayuda paso a paso. Es gratis.',
    account: 'La que tú elijas. De momento, una.',
    actions: ['Ver los eventos de hoy en esta pantalla'],
    requested: 'Leer tus calendarios y sus eventos, y saber qué cuenta es. Nada para crear, cambiar ni borrar.',
    dataOut: 'Nada: tu agenda llega de Google a esta pantalla. No se guarda ni se envía a ningún bot ni a ninguna IA.',
    revoke: 'Pulsa «Desconectar»: borra el permiso y la llave de este ordenador y retira el acceso en Google.',
    target: { type: 'google' },
  },
  pending(910, MAIL_DEMO, {
    id: 'gmail', title: 'Gmail', blurb: 'Priorizar el correo y preparar respuestas con una cuenta de Google.',
    category: 'office', route: 'account', tasks: `${MAIL_TASKS}, Google`,
  }),
  pending(911, MAIL_DEMO, {
    id: 'outlook', title: 'Outlook', blurb: 'Priorizar el correo y preparar respuestas con una cuenta de Microsoft.',
    category: 'office', route: 'account', tasks: `${MAIL_TASKS}, Microsoft`,
  }),
  pending(141, {
    request: '«Busca un hueco de una hora para la reunión con Vega».',
    material: ['Jueves, 9:00 a 10:00: Repaso inventado', 'Jueves, 12:00 a 13:00: Comida de ejemplo'],
    result: 'Jueves de 10:00 a 11:00, sin cruces con la agenda de ejemplo.',
  }, {
    id: 'calendar', title: 'Calendario (CalDAV)', blurb: 'Consultar la agenda y encontrar huecos.',
    category: 'office', route: 'account', tasks: 'preparar una reunión, agenda, cita, evento, hueco, disponibilidad, horario, convocatoria, mañana',
  }),
  pending(915, {
    request: '«Prepara tres piezas para el lanzamiento de Café Imaginario».',
    material: ['Marca ficticia: Café Imaginario', 'Tono: cercano', 'Objetivo: dar a conocer la mezcla de otoño'],
    result: 'Tres textos de ejemplo: «Otoño en taza», «Tu pausa de las once» y «Vuelve el tostado lento».',
  }, {
    id: 'campaigns', title: 'Campañas y redes', blurb: 'Preparar piezas de una campaña a partir de la ficha de marca.',
    category: 'marketing', route: 'local', tasks: 'campaña, redes sociales, publicación, post, anuncio, marca, lanzamiento, contenido, publicidad, marketing',
  }),
];

export interface Filters { query: string; category: Category | ''; availability: Availability | ''; route: Route | '' }
export const NO_FILTERS: Filters = { query: '', category: '', availability: '', route: '' };

// Palabras que no dicen qué complemento hace falta. Si no hay otras, sí se buscan.
const FILLER = new Set(fold(
  'a al con de del desde el en la las lo los mi mis para por que un una unos unas y '
  + 'quiero necesito puedo hacer usar ver leer abrir enviar mandar escribir crear preparar gestionar conectar revisar',
).split(' '));

const words = (text: string) => fold(text).split(/[^\p{L}\p{N}]+/u).filter(Boolean);

/** Todas las palabras útiles tienen que empezar alguna del complemento, sin tildes ni plural. */
export function matchesTask(query: string, entry: Pick<Complement, 'title' | 'blurb' | 'tasks'>): boolean {
  const asked = words(query);
  const useful = asked.filter((word) => !FILLER.has(word));
  const searchable = words(`${entry.title} ${entry.blurb} ${entry.tasks}`);
  return (useful.length ? useful : asked).every((word) => {
    // «PR» es una sigla, no el principio de «preparar».
    if (word === 'pr' || word === 'prs') return searchable.includes('pr');
    const stem = word.length > 4 ? word.replace(/(es|s)$/, '') : word;
    return searchable.some((candidate) => candidate.startsWith(stem));
  });
}

export function findComplements(filters: Filters, availabilityOf: (entry: Complement) => Availability): Complement[] {
  return COMPLEMENTS.filter((entry) =>
    (!filters.category || entry.category === filters.category)
    && (!filters.route || entry.route === filters.route)
    && (!filters.availability || availabilityOf(entry) === filters.availability)
    && matchesTask(filters.query, entry));
}

/** Lo que sabe la app. `undefined`: todavía sin leer, o sin conexión con omabotd. */
export interface Known {
  plugins?: readonly Plugin[];
  gateways: Partial<Record<string, GatewayStatus>>;
  gatewaysLoaded: boolean;
  bots: readonly Bot[];
  /** La cuenta de Google. Sin valor: no se ha podido leer o aquí no se puede conectar. */
  google?: 'none' | 'connected' | 'reconnect';
}

export interface Connection {
  id: string;
  name: string;
  state: string;
  /** Configurada y sin nada conocido que la pare. No significa que se haya probado ahora. */
  usable: boolean;
  /** Permisos efectivos en omaBOT: quién puede hacer qué hoy. */
  effective: string[];
}

export interface Situation { availability: Availability; connections: Connection[] }

const FORGE_GROUPS: readonly [string, string][] = [
  [CAP_COORDINATION, 'crear, asignar y planificar issues, y consultar PR'],
  [CAP_DEV, 'leer issues, abrir y actualizar el PR de su tarea y consultar la CI'],
  [CAP_REVIEW, 'leer los cambios de un PR y publicar revisiones'],
];

function forgeConnection(plugin: Plugin, bots: readonly Bot[], nameOf: (bot: Bot) => string): Connection {
  const ready = plugin.secrets.includes('token');
  const state = !plugin.enabled ? 'Desactivada'
    : !ready ? 'Falta el token'
      : plugin.identity ? `Cuenta comprobada: @${plugin.identity}` : 'Token guardado, conexión sin comprobar';
  const allowed = bots.filter((bot) => bot.capabilities?.includes(pluginCap(plugin.id)));
  let effective: string[];
  if (!plugin.enabled) effective = ['Ninguno mientras esté desactivada.'];
  else if (!allowed.length) effective = ['Ninguno: ningún agente tiene permiso para usarla.'];
  else {
    effective = allowed.map((bot) => {
      const can = FORGE_GROUPS.filter(([cap]) => bot.capabilities?.includes(cap)).map(([, text]) => text);
      return `${nameOf(bot)}: ${can.join('; ') || 'tiene la conexión, pero ninguna herramienta que la use'}.`;
    });
    if (!ready) effective.push('Sin el token común, estas acciones fallarán. Un agente con token propio solo lo usa en los PR.');
  }
  return { id: plugin.id, name: plugin.display_name, state, usable: plugin.enabled && ready, effective };
}

const GATEWAY_STATES: Record<GatewayStatus['state'], string> = {
  off: 'Apagada', connecting: 'Conectando…', connected: 'Conectada', error: 'Parada por un error',
};

function gatewayConnection(status: GatewayStatus, bots: readonly Bot[], nameOf: (bot: Bot) => string): Connection {
  return {
    id: status.kind,
    name: status.account ?? GATEWAYS[status.kind].label,
    state: GATEWAY_STATES[status.state],
    usable: status.enabled && status.state === 'connected',
    effective: !status.enabled ? ['Ninguno mientras esté apagada.']
      : !status.chats.length ? ['Ninguno: no hay chats emparejados.']
        : status.chats.map((chat) => {
          const bot = bots.find((b) => chat.bot_id ? b.id === chat.bot_id : b.is_front);
          return `${chat.name || chat.chat_id}: habla con ${bot ? nameOf(bot) : 'un bot sin identificar'} y puede cambiar a otro.`;
        }),
  };
}

export function situationOf(entry: Complement, known: Known, nameOf: (bot: Bot) => string): Situation {
  const { target } = entry;
  if (target.type === 'pending') return { availability: 'pending', connections: [] };
  if (target.type === 'google') {
    if (!known.google) return { availability: 'unknown', connections: [] };
    if (known.google === 'none') return { availability: 'available', connections: [] };
    const usable = known.google === 'connected';
    return {
      availability: 'configured',
      connections: [{
        id: 'google', name: 'Tu cuenta de Google', state: usable ? 'Conectada' : 'Hay que volver a conectar', usable,
        effective: ['Solo tú, en esta pantalla. Ningún agente puede verla ni usarla.'],
      }],
    };
  }
  if (target.type === 'forge') {
    if (!known.plugins) return { availability: 'unknown', connections: [] };
    const connections = known.plugins.filter((p) => p.kind === target.kind)
      .map((p) => forgeConnection(p, known.bots, nameOf));
    return { availability: connections.length ? 'configured' : 'available', connections };
  }
  if (!known.gatewaysLoaded) return { availability: 'unknown', connections: [] };
  const status = known.gateways[target.kind];
  return status?.configured
    ? { availability: 'configured', connections: [gatewayConnection(status, known.bots, nameOf)] }
    : { availability: 'available', connections: [] };
}
