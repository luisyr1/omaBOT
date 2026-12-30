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

/** Servidor de una regla `mcp__servidor__herramienta` que no es de omaBOT, o null. */
const mcpServerOf = (tool: string) => {
  const [prefix, server] = tool.toLowerCase().split('__');
  return prefix === 'mcp' && server && server !== 'omabot' ? server : null;
};

/** Herramienta exacta de un servidor MCP (sin asteriscos ni alcance) que nombra la regla, o null. */
function exactMcpTool(text: string): string | null {
  const rule = parsePermissionRule(text);
  if (typeof rule === 'string' || !mcpServerOf(rule.tool) || rule.scope || rule.tool.includes('*')) return null;
  return /^mcp__.+?__.+$/.test(rule.tool) ? rule.tool : null;
}

/** Lo que se lee antes de permitir una herramienta que no aclara qué hace (#1768). */
export const undeclaredWarning =
  'Permitirla también si el servidor no aclara si solo consulta: podría cambiar datos, y el bot la usará sin preguntarte cada vez.';

/** Nota que deja constancia de esa aceptación. La misma que `PermissionRule::undeclared_note`. */
export const undeclaredNote = (tool: string) =>
  `Aceptada con aviso: ${tool} no aclara si solo consulta y podría cambiar datos.`;

/** ¿Está aceptada así esta regla? Null si no se le puede ofrecer. La nota lleva el nombre: si se
 * cambia la herramienta, deja de valer. */
export function undeclaredAccepted(engine: string, effect: string, text: string, note?: string): boolean | null {
  const tool = engine === 'codex' && effect === 'allow' ? exactMcpTool(text) : null;
  return tool ? note === undeclaredNote(tool) : null;
}

/** La nota de la regla tras marcar o desmarcar la casilla. */
export function noteAfterChoice(text: string, accepted: boolean): string | undefined {
  const tool = exactMcpTool(text);
  return accepted && tool ? undeclaredNote(tool) : undefined;
}

/** Qué hace de verdad, con el motor `codex`, un permiso sobre una herramienta de un servidor MCP
 * (#1768): Codex no puede preguntar mientras trabaja. Null si la regla no es de ese tipo. */
export function codexMcpHint(engine: string, effect: string, text: string): string | null {
  if (engine !== 'codex') return null;
  const rule = parsePermissionRule(text);
  if (typeof rule === 'string' || !mcpServerOf(rule.tool)) return null;
  if (effect !== 'allow') {
    return 'Con Codex esta regla no se aplica a las herramientas que declaran que solo consultan: Codex las usa sin preguntar. Las demás quedan bloqueadas, porque no puede preguntarte mientras trabaja.';
  }
  return exactMcpTool(text)
    ? 'Vale desde tu próximo mensaje, y solo cuando se lo pides tú. Si el servidor declara que la herramienta puede cambiar cosas, usa el motor «Codex (app-server)».'
    : 'Con Codex no tiene efecto: escribe el nombre exacto de la herramienta (mcp__servidor__herramienta), sin asteriscos ni paréntesis.';
}

/** ¿Se permiten herramientas de más de un servidor MCP? Lo leído en uno puede acabar en otro. */
export function severalMcpServers(rules: { effect: string; text: string }[]): boolean {
  const servers = new Set<string>();
  for (const r of rules) {
    const rule = r.effect === 'allow' ? parsePermissionRule(r.text) : '';
    const server = typeof rule === 'string' ? null : mcpServerOf(rule.tool);
    if (server) servers.add(server);
  }
  return servers.size > 1;
}
