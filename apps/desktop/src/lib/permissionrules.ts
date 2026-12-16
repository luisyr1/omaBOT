import { CAP_COORDINATION, CAP_DEV, CAP_REVIEW, type Bot, type PermissionRule, type TurnOrigin } from './types.ts';

/** Nombres de los orígenes que se pueden escribir tras `@` (#342). */
const ORIGIN_NAMES: Record<string, TurnOrigin> = {
  person: 'person',
  persona: 'person',
  human: 'person',
  humano: 'person',
  bot: 'bot',
  bots: 'bot',
  routine: 'routine',
  rutina: 'routine',
  round: 'round',
  ronda: 'round',
  event: 'event',
  evento: 'event',
  forge: 'event',
  suceso: 'event',
  forja: 'event',
  webhook: 'event',
  api: 'api',
  resume: 'resume',
  reanudacion: 'resume',
  reanudación: 'resume',
  system: 'system',
  sistema: 'system',
  daemon: 'system',
};

/** `Tool(scope)`, o `Tool` sin alcance, con ` @origen,…` si solo vale en esos turnos. */
export const ruleText = (r: PermissionRule) =>
  (r.scope ? `${r.tool}(${r.scope})` : r.tool) + (r.origins?.length ? ` @${r.origins.join(',')}` : '');

/** Lee `Tool(scope) @origen,…`: herramienta hasta el primer `(`, alcance hasta el `)` final
 * y, detrás, los orígenes. */
export function parsePermissionRule(text: string): { tool: string; scope: string; origins: TurnOrigin[] } | string {
  let t = text.trim();
  if (!t) return 'está vacía';
  if (hasRuleList(t)) return 'contiene varias reglas: añade cada regla por separado';
  const origins: TurnOrigin[] = [];
  const at = t.lastIndexOf('@');
  if (at >= 0) {
    const head = t.slice(0, at).trim();
    const tail = t.slice(at + 1);
    if (!tail.includes(')') && (head.endsWith(')') || (head && !head.includes('(')))) {
      for (const name of tail.split(',').map((n) => n.trim().toLowerCase())) {
        const o = Object.hasOwn(ORIGIN_NAMES, name) ? ORIGIN_NAMES[name] : undefined;
        if (!o) return `tiene un origen que no existe («${name}»)`;
        if (!origins.includes(o)) origins.push(o);
      }
      t = head;
    }
  }
  const open = t.indexOf('(');
  if (open < 0) return validTool(t) ? { tool: t, scope: '', origins } : 'tiene una herramienta no válida';
  if (!t.endsWith(')')) return 'falta el «)» del final';
  const tool = t.slice(0, open).trim();
  if (!validTool(tool)) return 'tiene una herramienta no válida';
  return { tool, scope: t.slice(open + 1, -1).trim(), origins };
}

function validTool(text: string): boolean {
  return /^[a-zA-Z0-9_*.:\-]+$/.test(text);
}

function hasRuleList(text: string): boolean {
  let depth = 0;
  let quote = '';
  let escaped = false;
  let origins = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (escaped) { escaped = false; continue; }
    if (c === '\\' && quote !== "'") { escaped = true; continue; }
    if (quote) { if (c === quote) quote = ''; continue; }
    if (c === '(') depth++;
    else if (c === ')') depth = Math.max(0, depth - 1);
    else if (depth && (c === '"' || c === "'")) quote = c;
    else if (!depth && c === '@') origins = true;
    else if (!depth && c === ',') {
      const next = text.slice(i + 1).split(',', 1)[0].trim().toLowerCase();
      if (!origins || !Object.hasOwn(ORIGIN_NAMES, next)) return true;
    }
  }
  return false;
}

export const judgeLabel = 'Juez de permisos (experimental)';
export const judgeHelp = 'En modo Preguntar, solo puede aprobar lecturas de tres ficheros de metadatos públicos del sistema si coinciden con una regla «Auto-revisar». Si no puede aprobar, decides tú. No recibe el chat ni concede permisos duraderos.';

export function isDeveloper(bot: Pick<Bot, 'capabilities' | 'template'>): boolean {
  const caps = bot.capabilities ?? [];
  if (caps.includes(CAP_COORDINATION)) return false;
  if (caps.includes(CAP_DEV)) return true;
  return !caps.includes(CAP_REVIEW) && bot.template === 'developer';
}

export const developerRulesRequest = (botId: string) => ({
  type: 'apply_developer_permission_rules' as const, bot_id: botId,
});
