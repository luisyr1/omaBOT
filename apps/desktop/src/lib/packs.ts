// Paquetes locales de ejemplo (#927): componen plantillas del catálogo, una skill y las fichas
// del buscador de complementos (#933). Probar no usa la red ni el daemon. Instalar pasa por la
// vista previa e importación de plantillas compartidas, siempre sin conceder capacidades.
import { COMPLEMENTS, matchesTask, type Category, type Complement } from './complements.ts';
import morning from './packs/morning.json' with { type: 'json' };
import campaign from './packs/campaign.json' with { type: 'json' };

/** Lo que manda el paquete al daemon: formato v1 de plantillas compartidas. */
export interface PackDocument {
  version: number;
  team?: string;
  bots: { name: string; template?: string; engine: string; capabilities?: string[]; routines?: unknown[]; skills?: string[] }[];
  skills?: { name: string; description: string; body: string }[];
}

/** Un ensayo con datos simulados, de un bot del paquete. */
export interface Trial { bot: string; request: string; material: string[]; result: string }

export interface Pack {
  id: string;
  title: string;
  blurb: string;
  category: Category;
  /** Tareas y sinónimos para el buscador de #933. */
  tasks: string;
  document: PackDocument;
  trials: Trial[];
  /** Fichas del buscador relacionadas: conectar datos reales es un paso aparte. */
  complements: string[];
  /** Lo que haría falta para actuar fuera del equipo. Instalar no lo activa. */
  external: string[];
}

const MAIL_TRIAL = {
  request: '«Dime qué corre más prisa esta mañana y prepara una respuesta».',
  material: [
    'Correo de Vega Ficticia: «¿Cerramos el presupuesto antes del jueves a las 12:00?»',
    'Correo de Boletín Inventado: «Novedades de la semana»',
    'Agenda de ejemplo: jueves de 9:00 a 10:00, Repaso inventado',
  ],
  result: 'Lo urgente es Vega: el plazo vence el jueves a las 12:00. Borrador: «Hola, Vega: ¿te va bien el jueves a las 10:00 para cerrarlo?». El boletín puede esperar.',
};

export const PACKS: readonly Pack[] = [
  {
    id: 'morning',
    title: 'Preparar mi mañana',
    blurb: 'Un asistente que ordena el correo y la agenda y deja borradores, sin enviar nada.',
    category: 'office',
    tasks: 'preparar mi mañana, mañana, empezar el día, correo, email, agenda, reunión, plazo, prioridades, oficina',
    document: morning,
    trials: [{ bot: 'Correo y agenda', ...MAIL_TRIAL }],
    complements: ['gmail', 'outlook', 'calendar', 'google-calendar'],
    external: ['Leer tu correo real y tu agenda: Gmail, Outlook o un calendario CalDAV, cuando estén disponibles.'],
  },
  {
    id: 'campaign',
    title: 'Lanzar una campaña',
    blurb: 'Tres asistentes para piezas, contactos y métricas de la misma campaña.',
    category: 'marketing',
    tasks: 'lanzar una campaña, campaña, lanzamiento, redes sociales, contactos, CRM, métricas, SEO, marketing',
    document: campaign,
    trials: [
      {
        bot: 'Campañas y redes',
        request: '«Prepara tres piezas para el lanzamiento de Café Imaginario».',
        material: ['Marca ficticia: Café Imaginario', 'Tono: cercano', 'Objetivo: dar a conocer la mezcla de otoño'],
        result: 'Tres textos de muestra: «Otoño en taza», «Tu pausa de las once» y «Vuelve el tostado lento».',
      },
      {
        bot: 'Contactos y CRM',
        request: '«Depura la lista de contactos antes del envío».',
        material: ['Ana Ejemplo · consiente', 'Ana Ejemplo · consiente (repetida)', 'Leo Supuesto · sin consentimiento'],
        result: 'Queda un contacto: Ana Ejemplo. Se quitan una fila repetida y una sin consentimiento.',
      },
      {
        bot: 'Métricas y SEO',
        request: '«¿Qué tal ha ido la campaña de Café Imaginario?»',
        material: ['Pieza 1: 1200 visitas, 30 clics', 'Pieza 2: 800 visitas, 40 clics', 'Pieza 3: 500 visitas, 5 clics'],
        result: 'La pieza 2 convierte mejor (5 %). La 3 se queda en el 1 %: cambiaría su titular.',
      },
    ],
    complements: ['campaigns'],
    external: [
      'Publicar en redes o enviar a contactos reales: ningún complemento lo hace todavía.',
      'Leer métricas reales: necesitaría una conexión de analítica, aún no disponible.',
    ],
  },
];

export const packRaw = (pack: Pack) => JSON.stringify(pack.document);

export function findPacks(query: string): Pack[] {
  return PACKS.filter((pack) => !query.trim() || matchesTask(query, pack));
}

export function relatedComplements(pack: Pack): Complement[] {
  return pack.complements.flatMap((id) => COMPLEMENTS.filter((entry) => entry.id === id));
}

/**
 * Motivos para no ofrecer la instalación. Los paquetes de ejemplo no proponen capacidades
 * ni rutinas: si aparece alguna, conocida o no, el paquete se ha manipulado.
 */
export function vetPack(document: PackDocument): string[] {
  const problems: string[] = [];
  if (document.version !== 1) problems.push('Versión de paquete desconocida.');
  if (!document.team || document.team === 'general') problems.push('El paquete debe crear su propio canal.');
  for (const bot of document.bots) {
    for (const cap of bot.capabilities ?? []) problems.push(`${bot.name} pide la capacidad «${cap}», que un paquete de ejemplo no puede traer.`);
    if (bot.routines?.length) problems.push(`${bot.name} trae rutinas, que un paquete de ejemplo no puede traer.`);
  }
  return problems;
}

export interface PackDiff {
  /** Bots que se crearían. */
  added: string[];
  /** Bots con el mismo nombre: no se tocan. El nombre no prueba que vengan del paquete. */
  existing: string[];
  channelExists: boolean;
}

/**
 * Compara con lo que hay, por nombre y sin distinguir mayúsculas, como el daemon. Solo detecta
 * colisiones: no hay dato de procedencia, así que nunca afirma que el paquete esté instalado.
 */
export function packDiff(
  pack: Pack,
  bots: readonly { name: string }[],
  channels: readonly { name: string }[],
): PackDiff {
  const names = new Set(bots.map((bot) => bot.name.toLowerCase()));
  const added: string[] = [];
  const existing: string[] = [];
  for (const bot of pack.document.bots) (names.has(bot.name.toLowerCase()) ? existing : added).push(bot.name);
  const channelExists = channels.some((channel) => channel.name === pack.document.team);
  return { added, existing, channelExists };
}
