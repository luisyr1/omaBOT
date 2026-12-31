import type { Bot, BotSpec, BotTemplate } from './types';

export const FIRST_TEAM_TEMPLATE_IDS = ['assistant', 'writer', 'researcher'] as const;
export const OPTIONAL_TEAM_TEMPLATE_IDS = ['developer', 'dr-cascaron'] as const;

export function firstTeamTemplates(templates: readonly BotTemplate[]) {
  return FIRST_TEAM_TEMPLATE_IDS.flatMap((id) => templates.filter((template) => template.id === id));
}

export function optionalTeamTemplates(templates: readonly BotTemplate[]) {
  return OPTIONAL_TEAM_TEMPLATE_IDS.flatMap((id) => templates.filter((template) => template.id === id));
}

export function canLeaveTeamSetup(busy: boolean) {
  return !busy;
}

/** Resuelve «default» con el motor efectivo del daemon, no con el del coordinador. */
export function effectiveBotEngine(engine: string, daemonDefaultEngine: string): string {
  return engine === 'default' ? daemonDefaultEngine : engine;
}

/** Aplica a la ficha el motor que queda seleccionado al guardar. */
export function withSelectedEngine(spec: Omit<BotSpec, 'engine'>, engine: string): BotSpec {
  return { ...spec, engine };
}

/** El evento puede llegar antes o después del acuse del alta. */
export function mergeCreatedBot(bots: readonly Bot[], bot: Bot, source: 'event' | 'reply'): Bot[] {
  if (!bots.some((item) => item.id === bot.id)) return [...bots, bot];
  return source === 'reply' ? bots.map((item) => item.id === bot.id ? bot : item) : [...bots];
}

export type BotListEvent =
  | { type: 'bot_created'; bot: Bot }
  | { type: 'bot_updated'; bot: Bot }
  | { type: 'bot_deleted'; bot_id: string };

/** Lleva los eventos a la lista propia de la guía. Esa lista solo se sustituye con una lectura
 * estable de la guía, así que una recarga global antigua no repone bajas ni deshace cambios. */
export function applyBotEvent(bots: readonly Bot[], event: BotListEvent): Bot[] {
  if (event.type === 'bot_created') return mergeCreatedBot(bots, event.bot, 'event');
  if (event.type === 'bot_updated') return bots.map((bot) => bot.id === event.bot.id ? event.bot : bot);
  return bots.filter(({ id }) => id !== event.bot_id);
}

export function teamMatches(template: BotTemplate, bots: readonly Bot[]) {
  return bots.flatMap((bot) => {
    const sameTemplate = bot.template === template.id;
    const sameName = bot.name === template.name;
    return sameTemplate || sameName ? [{ bot, sameTemplate, sameName }] : [];
  });
}

/** Solo identifica como recuperación un bot nuevo con la configuración completa solicitada. */
export function findCreatedBot(beforeIds: ReadonlySet<string>, bots: readonly Bot[], spec: BotSpec): Bot | undefined {
  const matches = bots.filter((bot) => !beforeIds.has(bot.id)
    && bot.name === spec.name
    && bot.template === spec.template
    && bot.engine === spec.engine
    && (bot.soul ?? '') === (spec.soul ?? '')
    && (bot.instructions ?? '') === (spec.instructions ?? '')
    && sameWorkdir(bot.workdir ?? '', spec.workdir ?? '')
    && (bot.model ?? '') === (spec.model ?? '')
    && (bot.effort ?? '') === (spec.effort ?? '')
    && (bot.personal_config ?? false) === (spec.personal_config ?? false)
    && (bot.is_front ?? false) === spec.is_front
    && sameCapabilities(bot.capabilities ?? [], spec.capabilities)
    && sameMascot(bot.mascot, spec.mascot));
  return matches.length === 1 ? matches[0] : undefined;
}

/** Alta enviada cuya respuesta no llegó: el daemon pudo guardarla o no. */
export interface UnconfirmedCreation {
  beforeIds: ReadonlySet<string>;
  spec: BotSpec;
}

/**
 * Qué hacer al reintentar un alta sin confirmar, con la lista recién leída del daemon: `create` si
 * no se guardó, `recovered` si ya existe tal como se pide ahora y `changed` si existe, pero el
 * formulario ha cambiado desde entonces.
 */
export function retryCreation(
  pending: UnconfirmedCreation, bots: readonly Bot[], spec: BotSpec,
): { kind: 'create' } | { kind: 'recovered' | 'changed'; bot: Bot } {
  const bot = findCreatedBot(pending.beforeIds, bots, pending.spec);
  if (!bot) return { kind: 'create' };
  return { kind: findCreatedBot(pending.beforeIds, [bot], spec) ? 'recovered' : 'changed', bot };
}

/** Una lectura solo es aplicable si ni la lista compartida ni la conexión cambiaron. */
export function canApplyBotSnapshot(
  before: readonly Bot[], current: readonly Bot[],
  connectionBefore: number, connectionNow: number, active: boolean,
) {
  return active && before === current && connectionBefore === connectionNow;
}

/** Proyecta solo las altas confirmadas localmente mientras el store global se pone al día. */
export function overlayConfirmedBots(snapshot: readonly Bot[], confirmed: readonly Bot[]): Bot[] {
  const confirmedById = new Map(confirmed.map((bot) => [bot.id, bot]));
  const snapshotIds = new Set(snapshot.map(({ id }) => id));
  return [
    ...snapshot.map((bot) => confirmedById.get(bot.id) ?? bot),
    ...confirmed.filter(({ id }) => !snapshotIds.has(id)),
  ];
}

export interface ConfirmedBot {
  bot: Bot;
  /** Revisión de la lista al confirmar el alta. */
  revision: number;
}

/** Una lectura estable posterior decide si la ficha confirmada sigue existiendo. */
export function reconcileConfirmedBots(
  snapshot: readonly Bot[], confirmed: readonly ConfirmedBot[], requestRevision: number,
): { confirmed: ConfirmedBot[]; removedIds: string[] } {
  const kept: ConfirmedBot[] = [];
  const removedIds: string[] = [];
  for (const entry of confirmed) {
    if (requestRevision < entry.revision) {
      kept.push(entry);
      continue;
    }
    const current = snapshot.find(({ id }) => id === entry.bot.id);
    if (current) kept.push({ bot: current, revision: requestRevision });
    else removedIds.push(entry.bot.id);
  }
  return { confirmed: kept, removedIds };
}

function sameCapabilities(left: readonly string[], right: readonly string[]) {
  const sortedLeft = [...left].sort();
  const sortedRight = [...right].sort();
  return sortedLeft.length === sortedRight.length && sortedLeft.every((capability, index) => capability === sortedRight[index]);
}

/** El daemon guarda `~/x` como ruta absoluta; la app no conoce el directorio personal. */
function sameWorkdir(saved: string, requested: string) {
  if (requested === '~') return saved.startsWith('/');
  return requested.startsWith('~/') ? saved.startsWith('/') && saved.endsWith(requested.slice(1)) : saved === requested;
}

/** El daemon rellena el accesorio que no se envía con `none`. */
function sameMascot(left: Bot['mascot'], right: BotSpec['mascot']) {
  if (!left || !right) return !left && !right;
  return (left.shape ?? left.kind) === (right.shape ?? right.kind)
    && (left.style ?? left.material) === (right.style ?? right.material)
    && left.color === right.color
    && (left.accessory || 'none') === (right.accessory || 'none')
    && (left.eyes ?? '') === (right.eyes ?? '')
    && (left.gaze ?? '') === (right.gaze ?? '');
}

/** Propuesta inicial del catálogo: se crea con un clic y luego se edita en el editor habitual. */
export function proposedTeammate(template: BotTemplate, engine: string): BotSpec {
  return {
    name: template.name,
    template: template.id,
    is_front: false,
    engine,
    soul: template.soul,
    instructions: template.instructions,
    mascot: template.mascot,
    capabilities: [...template.capabilities],
  };
}
