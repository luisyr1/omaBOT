// Diseñar un agente conversando con otro (#1771): quién es, cómo se añade al equipo y cómo se cuenta lo que
// había leído. Su nombre sale siempre de su plantilla o del equipo, nunca de aquí. Sin interfaz.

import { cleanName } from './bot-name.ts';
import { CAP_BOT_DESIGN, CAP_COORDINATION, type Bot, type BotSpec, type BotTemplate } from './types.ts';

/** Capacidad del protocolo: un omabotd anterior no la anuncia y la opción no aparece. */
export const BOT_DESIGNS = 'bot_designs';
const TEMPLATE = 'dr-cascaron';

export const designerTemplate = (templates: readonly BotTemplate[]) => templates.find(({ id }) => id === TEMPLATE);
export const canDesign = (bot: Pick<Bot, 'capabilities'>) => !!bot.capabilities?.includes(CAP_BOT_DESIGN);

/** ¿Puede ya crear agentes y cambiar los del equipo por su cuenta? Dejarle proponer no se lo quita. */
export const managesTeam = (bot: Pick<Bot, 'capabilities'> | undefined) => !!bot?.capabilities?.includes(CAP_COORDINATION);

/** Qué cambia al dejarle proponer. Solo promete que no puede crearlos si es verdad. */
export const designNote = (bot: Pick<Bot, 'capabilities'> | undefined) => (managesTeam(bot)
  ? 'Podrá prepararte la ficha de un agente. Ya podía crear agentes por su cuenta y eso no cambia: esto solo añade proponerte fichas.'
  : 'Podrá prepararte la ficha de un agente. No podrá crearlo ni darle permisos: eso lo haces tú.');

/** El del equipo; si hay varios, uno que ya pueda proponer. */
export function designerBot(bots: readonly Bot[]): Bot | undefined {
  const all = bots.filter((bot) => bot.template === TEMPLATE);
  return all.find(canDesign) ?? all[0];
}

/** El alta desde su plantilla: solo puede proponer. No saluda, para no gastar una consulta que nadie ha pedido. */
export function designerSpec(template: BotTemplate, bots: readonly Pick<Bot, 'name'>[]): BotSpec {
  const taken = new Set(bots.map(({ name }) => cleanName(name).toLowerCase()));
  let name = template.name;
  for (let n = 2; taken.has(name.toLowerCase()); n += 1) name = `${template.name} ${n}`;
  return {
    name, template: template.id, is_front: false, engine: 'default', soul: template.soul, instructions: template.instructions,
    mascot: { ...template.mascot }, capabilities: [CAP_BOT_DESIGN], skip_welcome: true,
  };
}

/** Lo que ya tenía, más poder proponer. Sin alma ni instrucciones: no se tocan. */
export function allowDesign(bot: Bot): BotSpec {
  return {
    name: bot.name, template: bot.template, is_front: !!bot.is_front, engine: bot.engine, model: bot.model, workdir: bot.workdir,
    keep_mascot: true, mascot: bot.mascot ? { ...bot.mascot } : undefined, capabilities: [...(bot.capabilities ?? []), CAP_BOT_DESIGN],
  };
}

/** Lo que se deja escrito en su chat, sin enviar. */
export function firstWords(phrase: string): string {
  const wish = phrase.trim();
  return wish ? `Quiero un agente nuevo: ${wish}` : 'Quiero crear un agente nuevo.';
}

const OUTSIDE: Record<string, string> = {
  project: 'textos de un proyecto que puede escribir cualquiera',
  web: 'páginas de internet',
  service: 'contenido de un servicio de fuera',
  private: 'datos privados tuyos',
};

/** «páginas de internet y datos privados tuyos». Lo que no se conoce también se cuenta. */
export function outsideText(kinds: readonly string[]): string {
  const names = [...new Set(kinds.map((kind) => (Object.hasOwn(OUTSIDE, kind) ? OUTSIDE[kind] : 'contenido de fuera')))];
  return names.length > 1 ? `${names.slice(0, -1).join(', ')} y ${names.at(-1)}` : names[0] ?? '';
}

/** ¿Es el agente que se acaba de pedir? Si no, ya se creó antes con otros datos. */
export function asAsked(bot: Bot, spec: BotSpec): boolean {
  const caps = (list: readonly string[] = []) => [...list].sort().join();
  return bot.name === spec.name && caps(bot.capabilities) === caps(spec.capabilities) && bot.engine === (spec.engine ?? 'default')
    && (bot.soul ?? '').trim() === (spec.soul ?? '').trim() && (bot.instructions ?? '').trim() === (spec.instructions ?? '').trim();
}
