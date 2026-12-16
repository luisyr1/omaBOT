// Reglas de revisión listas para el bot revisor (#412). El daemon las sirve con
// `list_templates` (de `prompts/review-rules/`) y aquí se meten en el AGENTS.md del revisor
// entre dos marcas, para poder quitarlas o actualizarlas sin tocar lo demás:
//
//   <!-- omabot-review-rules: seguridad v1 -->
//   ## Reglas de revisión: Seguridad
//   …
//   <!-- /omabot-review-rules: seguridad -->
//
// Las marcas son las de `review_rules_open`/`review_rules_close` del protocolo. Lo que hay
// entre ellas es texto normal de AGENTS.md: la persona lo puede retocar.

import type { ReviewRuleSet } from './types';

export const openMark = (id: string, version: number) => `<!-- omabot-review-rules: ${id} v${version} -->`;
export const closeMark = (id: string) => `<!-- /omabot-review-rules: ${id} -->`;

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** El bloque de `id` en `text`: dónde empieza y acaba (con las marcas) y su versión. */
function block(text: string, id: string): { start: number; end: number; version: number } | null {
  const open = new RegExp(`<!-- omabot-review-rules: ${escape(id)} v(\\d+) -->`).exec(text);
  if (!open) return null;
  const close = text.indexOf(closeMark(id), open.index);
  if (close < 0) return null;
  return { start: open.index, end: close + closeMark(id).length, version: Number(open[1]) };
}

/** Versión del conjunto `id` que lleva `text`, o `null` si no lo lleva. */
export function ruleSetVersion(text: string, id: string): number | null {
  return block(text, id)?.version ?? null;
}

/** El bloque con marcas que se mete en AGENTS.md. */
export function ruleSetBlock(set: ReviewRuleSet): string {
  return `${openMark(set.id, set.version)}\n${set.text.trim()}\n${closeMark(set.id)}`;
}

/** Quita el conjunto `id` (con sus marcas) y deja una sola línea en blanco donde estaba. */
export function removeRuleSet(text: string, id: string): string {
  const b = block(text, id);
  if (!b) return text;
  const before = text.slice(0, b.start).replace(/\s+$/, '');
  const after = text.slice(b.end).replace(/^\s+/, '');
  if (!before) return after;
  if (!after) return `${before}\n`;
  return `${before}\n\n${after}`;
}

/**
 * Mete el conjunto al final de `text` o, si ya estaba (en cualquier versión), lo sustituye en
 * su sitio por la versión de `set`.
 */
export function addRuleSet(text: string, set: ReviewRuleSet): string {
  const b = block(text, set.id);
  if (b) return text.slice(0, b.start) + ruleSetBlock(set) + text.slice(b.end);
  const base = text.replace(/\s+$/, '');
  return base ? `${base}\n\n${ruleSetBlock(set)}\n` : `${ruleSetBlock(set)}\n`;
}
