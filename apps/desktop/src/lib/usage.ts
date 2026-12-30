// Uso, cuotas y coste (#38): textos y cuentas de la vista «Uso» y del medidor de contexto,
// sin interfaz. omaBOT nunca inventa precios: sin coste informado por el motor, «—».

import type { BudgetStatus, TurnOrigin, TurnsByOrigin, UsageRecord, UsageTotals } from './types';

/** «830», «12 k», «1,2 M» (como la CLI). */
export function fmtTokens(n: number): string {
  if (n < 1000) return String(n);
  const [v, unit] = n < 1_000_000 ? [n / 1000, 'k'] : [n / 1_000_000, 'M'];
  const s = v < 10 ? v.toFixed(1) : v.toFixed(0);
  return `${s.replace(/\.0$/, '').replace('.', ',')} ${unit}`;
}

/** «0,42 $» (millonésimas de dólar). */
export function fmtUsd(micros: number): string {
  const usd = micros / 1_000_000;
  const s = usd > 0 && usd < 0.01 ? usd.toFixed(4) : usd.toFixed(2);
  return `${s.replace('.', ',')} $`;
}

/** Coste de un total: «0,42 $», «0,42 $ + 3 sin precio» o «—». */
export function costText(t: Pick<UsageTotals, 'cost_micros' | 'unpriced'>): string {
  if (t.cost_micros == null) return '—';
  return t.unpriced ? `${fmtUsd(t.cost_micros)} + ${t.unpriced} sin precio` : fmtUsd(t.cost_micros);
}

/** Tokens que cuentan para un límite: entrada (sin caché) y salida. */
export function tokens(t: Pick<UsageTotals, 'input_tokens' | 'output_tokens'>): number {
  return t.input_tokens + t.output_tokens;
}

export type Health = 'ok' | 'ahead' | 'warn' | 'over';

/**
 * Cómo va un límite: agotado, cerca (≥ 80 %), por delante del ritmo (gasta más deprisa de lo
 * que pasa la ventana: al ritmo actual se acaba antes del reinicio) o bien.
 */
export function budgetHealth(b: Pick<BudgetStatus, 'used_fraction' | 'elapsed_fraction'>): Health {
  if (b.used_fraction >= 1) return 'over';
  if (b.used_fraction >= 0.8) return 'warn';
  if (b.used_fraction > b.elapsed_fraction + 0.05) return 'ahead';
  return 'ok';
}

export const HEALTH_LABEL: Record<Health, string> = {
  ok: 'a buen ritmo',
  ahead: 'por delante del ritmo',
  warn: 'cerca del límite',
  over: 'agotado',
};

/** Medidor de contexto: ocupado, ventana y fracción si se sabe la ventana. */
export interface ContextMeter {
  used: number;
  window: number | null;
  fraction: number | null;
  model: string | null;
}

export function contextMeter(u: UsageRecord | null | undefined): ContextMeter | null {
  if (!u || u.context_tokens == null) return null;
  const window = u.context_window ?? null;
  return {
    used: u.context_tokens,
    window,
    fraction: window ? Math.min(1, u.context_tokens / window) : null,
    model: u.model ?? null,
  };
}

/** Lo que dura la caché del prompt de Anthropic sin usarla (5 min; cada acierto la renueva). */
export const PROMPT_CACHE_TTL_MS = 5 * 60 * 1000;

/** Hasta cuándo vale la caché del prompt tras el turno `u` (#368), si el motor la usa y lo
 * dice (Claude Code: tokens leídos o escritos en caché). `null` si no se sabe. Es una
 * estimación: el proveedor puede vaciarla antes. */
export function cacheExpiry(u: UsageRecord | null | undefined): number | null {
  if (!u || u.engine !== 'claude') return null;
  if (u.cache_read_tokens + u.cache_write_tokens <= 0) return null;
  return u.ts_ms + PROMPT_CACHE_TTL_MS;
}

/** «4:59», «0:07» de `now` a `until`; `null` si ya ha pasado. */
export function countdown(until: number, now: number): string | null {
  const s = Math.ceil((until - now) / 1000);
  if (s <= 0) return null;
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** «en 2 h 5 min», «en 40 min» hasta `ms` desde `now`. */
export function untilText(ms: number, now: number): string {
  const min = Math.max(0, Math.ceil((ms - now) / 60000));
  const h = Math.floor(min / 60);
  const m = min % 60;
  if (h >= 48) return `en ${Math.round(h / 24)} días`;
  if (!h) return `en ${m} min`;
  return m ? `en ${h} h ${m} min` : `en ${h} h`;
}

/** Por qué hubo un turno que la persona no pidió. */
const AUTOMATIC: Partial<Record<TurnOrigin, string>> = {
  system: 'avisos de omaBOT',
  event: 'novedades del servicio de proyectos',
  bot: 'encargos de otros agentes',
  routine: 'rutinas',
  round: 'rondas',
  api: 'la API local',
  resume: 'trabajo retomado tras una pausa',
};

export interface AskedTurns {
  person: number;
  automatic: number;
  /** Motivos de los automáticos, de más a menos. */
  reasons: { label: string; turns: number }[];
}

/** Cuántos turnos pidió la persona y cuántos salieron solos, y por qué (de un bot, si se dice). */
export function askedTurns(origins: TurnsByOrigin[] | undefined, bot?: string): AskedTurns | null {
  const own = (origins ?? []).filter((o) => !bot || o.bot_id === bot);
  if (!own.length) return null;
  const by = new Map<TurnOrigin, number>();
  for (const o of own) by.set(o.origin, (by.get(o.origin) ?? 0) + o.turns);
  const person = by.get('person') ?? 0;
  by.delete('person');
  const reasons = [...by]
    .map(([origin, turns]) => ({ label: AUTOMATIC[origin] ?? 'otros motivos', turns }))
    .sort((a, b) => b.turns - a.turns);
  return { person, automatic: reasons.reduce((n, r) => n + r.turns, 0), reasons };
}

/** «3 pedidos por ti · 14 automáticos (9 por avisos de omaBOT, 5 por rutinas)». */
export function askedText(a: AskedTurns): string {
  const why = a.reasons.map((r) => `${r.turns} por ${r.label}`).join(', ');
  return `${a.person} ${a.person === 1 ? 'pedido' : 'pedidos'} por ti · ${a.automatic} ${
    a.automatic === 1 ? 'automático' : 'automáticos'}${why ? ` (${why})` : ''}`;
}
