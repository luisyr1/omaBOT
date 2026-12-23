// El nombre del bot principal en la bienvenida (#1601): ideas, límites y avisos. Los límites son
// los del daemon (`validate_spec` en crates/omabotd/src/hub.rs), que tiene la última palabra.

import type { Bot, Status } from './types';

/** Con este nombre siembra el daemon al bot principal hasta que la persona le pone otro. */
export const SEEDED_NAME = 'Coordi';
export const MAX_NAME = 40;
/** Cómo se le llama mientras no tiene nombre. */
export const UNNAMED = 'tu asistente';

/** Palabras corrientes: ni nombres de persona, ni marcas, ni productos. */
export const NAME_IDEAS = [
  'Bruma', 'Tilo', 'Musgo', 'Trébol', 'Candil', 'Mirlo', 'Orilla', 'Tomillo', 'Ovillo', 'Vencejo',
  'Alerce', 'Lumbre', 'Nácar', 'Trazo', 'Azahar', 'Compás', 'Pizca', 'Sendero', 'Retama', 'Abeto',
  'Vaivén', 'Índigo', 'Farolillo', 'Jilguero', 'Cobalto', 'Remanso', 'Hojarasca', 'Pespunte', 'Colibrí', 'Bellota',
] as const;

/** Las cuatro formas de dirigirse a todo el canal (`MENTION_EVERYONE` del protocolo). */
const EVERYONE = ['todos', 'todas', 'everyone', 'all'];
const lower = (text: string) => text.normalize('NFC').toLowerCase();

/** Lo que se guarda: sin `@` delante ni espacios de más. */
export function cleanName(text: string): string {
  return text.normalize('NFC').replace(/\s+/g, ' ').trim().replace(/^[@\s]+/, '');
}

/** Por qué no vale, en una frase, o vacío si vale. */
export function nameProblem(text: string, others: readonly Pick<Bot, 'name'>[] = []): string {
  const name = cleanName(text);
  if (!name) return 'Escribe un nombre, elige una idea o pulsa «Sorpréndeme».';
  // Como el daemon: cuenta caracteres, no unidades de UTF-16 (un emoji no vale por dos).
  const length = [...name].length;
  if (length > MAX_NAME) return `Ese nombre tiene ${length} caracteres y caben ${MAX_NAME}. Prueba con uno más corto.`;
  if (!/[\p{L}\p{N}\p{Extended_Pictographic}\p{Regional_Indicator}]/u.test(name)) return 'Pon al menos una letra, un número o un emoji.';
  if (EVERYONE.includes(lower(name))) return `«@${name}» ya sirve para llamar a todo el equipo. Elige otro nombre.`;
  // El daemon admite «bruma» junto a «Bruma», pero al mencionarlos serían el mismo.
  const twin = others.find((bot) => lower(bot.name) === lower(name));
  if (twin) return `Ya hay un bot que se llama ${twin.name}. Elige otro nombre.`;
  return '';
}

/** `count` ideas distintas al azar, sin repetir las de `skip`. */
export function nameIdeas(count: number, skip: readonly string[] = [], random: () => number = Math.random): string[] {
  const used = new Set(skip.map(lower));
  const pool: string[] = NAME_IDEAS.filter((idea) => !used.has(lower(idea)));
  return Array.from({ length: Math.min(count, pool.length) }, () => pool.splice(Math.floor(random() * pool.length), 1)[0]);
}

/** ¿Sigue con el nombre de serie en su primer arranque? Quien ya tenía un «Coordi» lo conserva. */
export function awaitsName(bot: Bot, status: Status | null | undefined): boolean {
  return bot.id === status?.onboarding_bot_id && bot.name === SEEDED_NAME;
}
