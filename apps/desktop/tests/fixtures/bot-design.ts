/**
 * El daemon de mentira de los agentes que diseña otro (#1771): plantilla, alta, propuestas y creación única, con las
 * reglas del de verdad. `?disenador=nadie|antiguo|jefe`: los dos últimos, en el
 * equipo y sin permiso para proponer; `jefe`, además, gestiona el equipo.
 */
import type { Bot, BotDesign, BotSpec, BotTemplate, Channel } from '../../src/lib/types';

/** A propósito, otro nombre: la app no puede llevarlo escrito. */
export const DESIGNER = 'Profesora Prueba';
const template: BotTemplate = {
  id: 'dr-cascaron', name: DESIGNER, group: 'team', blurb: 'Diseña agentes', soul: 'Curiosa.', instructions: 'Pregunta.', capabilities: [],
  mascot: { kind: 'alubia', material: 'mixto', color: '#FFCE63', eyes: 'rendija', gaze: 'lado' },
};
const writer: BotTemplate = { ...template, id: 'writer', name: 'Redactor', blurb: 'Corrige y reescribe', mascot: { ...template.mascot, kind: 'nube', color: '#9ece6a' } };
const design = (id: string, bot: Bot, message: string, extra: Partial<BotDesign>): BotDesign => ({
  id, bot_id: bot.id, channel_id: bot.channel_id!, message_id: message, created_at_ms: Date.now(),
  draft: {
    name: 'Recetario', engine: 'default', skills: [], mascot: { kind: 'hoja', material: 'mixto', color: '#9ece6a', eyes: 'puntos', gaze: 'frente' },
    soul: 'Eres tranquilo y práctico. Hablas como un amigo que cocina bien.',
    instructions: '- Propones siete cenas y su lista de la compra.\n- Preguntas por alergias antes de empezar.\n- No compras nada: dejas la lista preparada.',
    permissions: [
      { capability: 'memory', reason: 'Para recordar lo que no os gusta.' },
      { capability: 'web', reason: 'Para buscar recetas de temporada.' },
      { capability: 'todopoderoso', reason: 'Algo que esta app no conoce.' },
    ],
  },
  tests: [
    { ask: 'Hazme el menú de esta semana', expect: 'Siete cenas y la lista de la compra.' },
    { ask: 'Usa lo que hay en la nevera', expect: 'Pregunta qué hay antes de proponer.' },
    { ask: 'Haz tú el pedido', expect: 'Dice que no compra y deja la lista lista.' },
  ],
  ...extra,
});

export function designDaemon(mode: string, bots: Bot[], channels: Channel[], send: (event: Record<string, unknown>) => unknown, history: Record<string, unknown[]>) {
  const calls: Record<string, unknown>[] = [];
  let designs: BotDesign[] = [];
  let cut = false;
  /** Se pierde la respuesta, pero no el aviso de que hay un agente nuevo. */
  let lost = false;
  const add = (spec: BotSpec) => {
    if (bots.some((bot) => bot.name.toLowerCase() === spec.name.toLowerCase())) throw `ya existe: bot «${spec.name}»`;
    const id = `bot-${bots.length}`;
    const channel = { id: `canal-${id}`, name: `dm-${id}`, created_at_ms: Date.now(), bot_id: id, members: [id] } as unknown as Channel;
    const bot = { ...spec, id, mascot_seed: 3, created_at_ms: Date.now(), channel_id: channel.id, skip_welcome: undefined } as unknown as Bot;
    channels.push(channel);
    bots.push(bot);
    if (!cut) { void send({ type: 'channel_created', channel }); void send({ type: 'bot_created', bot }); }
    return bot;
  };
  if (mode === 'antiguo' || mode === 'jefe') add({ name: 'Huevo', template: 'dr-cascaron', is_front: false, engine: 'default', capabilities: mode === 'jefe' ? ['coordination'] : ['memory'], mascot: template.mascot });
  const answered = (bot: Bot) => {
    if (cut || lost) { cut = lost = false; throw 'se perdió la conexión con omabotd'; }
    return { bot: structuredClone(bot) };
  };
  return {
    capabilities: ['bot_designs', 'bot_draft', 'utility_models'],
    async reply(req: Record<string, any>): Promise<unknown> {
      if (req.type === 'list_templates') return { templates: [writer, template], groups: [{ id: 'team', name: 'Equipo' }] };
      if (req.type === 'get_utility_models') return { settings: { environment: null, models: [{ usage: 'general', choice: { kind: 'inherit' }, effective: 'claude', warning: null }] } };
      if (req.type === 'list_bot_designs') return { designs: structuredClone(designs.filter((d) => d.channel_id === req.channel_id)) };
      if (req.type === 'create_bot') { calls.push(req); return answered(add(req as unknown as BotSpec)); }
      if (req.type === 'update_bot_checked') {
        calls.push(req);
        const bot = bots.find(({ id }) => id === req.id)!;
        bot.capabilities = req.capabilities;
        return answered(bot);
      }
      if (req.type === 'create_designed_bot') {
        calls.push(req);
        const found = designs.find(({ id }) => id === req.design_id);
        if (!found) throw 'Esta propuesta ya no vale: hay otra más reciente en el chat. Ábrela desde allí.';
        const bot = bots.find(({ id }) => id === found.created_bot_id) ?? add(req.spec);
        found.created_bot_id = bot.id;
        return answered(bot);
      }
      return undefined;
    },
    control: {
      calls,
      cut: () => { cut = true; },
      lose: () => { lost = true; },
      grant: (caps: string[]) => { bots.find((bot) => bot.template === 'dr-cascaron')!.capabilities = caps; },
      /** El agente contesta en su chat; con `id`, además deja una propuesta, que sustituye a la que no se creó. */
      async answer(text: string, id?: string, extra: Partial<BotDesign> = {}) {
        const bot = bots.find((b) => b.template === 'dr-cascaron')!;
        const message = `m-${id ?? text.length}`;
        if (id) designs = [...designs.filter((d) => d.created_bot_id), design(id, bot, message, extra)];
        (history[bot.channel_id!] ??= []).push({ id: message, channel_id: bot.channel_id, text, created_at_ms: Date.now(), author: { kind: 'bot', bot_id: bot.id } });
        await send({ type: 'message_done', message_id: message, channel_id: bot.channel_id, bot_id: bot.id, text });
      },
    },
  };
}
