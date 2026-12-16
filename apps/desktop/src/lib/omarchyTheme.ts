import { blend, contrast, luminance } from './mascotPalette.ts';

export type OmarchyTheme = { tokens: Record<string, string>; scheme: 'dark' | 'light' };
const HEX = /^#[0-9a-f]{6}$/i;
const FONT = /^[\p{L}\p{N} ._-]{1,80}$/u;

export function omarchyTheme(value: unknown): OmarchyTheme | null {
  if (!value || typeof value !== 'object' || !('colors' in value)) return null;
  const raw = value.colors;
  if (!raw || typeof raw !== 'object') return null;
  const colors = raw as Record<string, unknown>;
  const hex = (key: string) => {
    const color = colors[key];
    return typeof color === 'string' && HEX.test(color) ? color : undefined;
  };
  const rawBg = hex('background');
  const rawFg = hex('foreground');
  const accent = hex('accent');
  if (!rawBg || !rawFg || !accent || contrast(rawBg, rawFg) < 4.5) return null;
  const dark = luminance(rawBg) < luminance(rawFg);
  const extremeInk = dark ? '#ffffff' : '#000000';
  const extremeBg = dark ? '#000000' : '#ffffff';
  // El extremo por canal cubre los lavados del chat, los diffs y las marcas,
  // incluso al componer dos de ellos. El límite es más fuerte que validarlos
  // solo contra el color base. Alejamos los fondos marginales de ese extremo.
  const wash = (base: string) => blend(extremeInk, base, 0.35);
  const surface = (color: string) => {
    for (let step = 0; step < 20; step++) {
      const base = blend(extremeBg, color, step / 20);
      if (contrast(extremeInk, wash(base)) >= 4.55) return base;
    }
    return extremeBg;
  };
  const bg = surface(rawBg);
  const backgrounds = [bg, surface(hex('dark_background') ?? rawBg), surface(hex('lighter_background') ?? rawBg)];
  const readable = (color: string) => backgrounds.every((base) =>
    contrast(color, base) >= 4.5 && contrast(color, wash(base)) >= 4.5
    && (luminance(color) > luminance(wash(base))) === dark);
  const fg = readable(rawFg) ? rawFg : extremeInk;
  const text = (color: string) => readable(color) ? color : fg;
  const accentInk = dark ? '#000000' : '#ffffff';
  const signal = (key: string) => {
    const color = hex(key) ?? accent;
    return readable(color) && contrast(color, accentInk) >= 4.5
      ? color
      : extremeInk;
  };
  const panel = (key: string, tint: string) => {
    const chosen = hex(key) ?? blend(tint, bg, 0.08);
    return [fg, signal('accent'), signal('red'), signal('yellow'), signal('green')]
      .every((ink) => contrast(chosen, ink) >= 4.5 && contrast(wash(chosen), ink) >= 4.5
        && (luminance(ink) > luminance(wash(chosen))) === dark) ? chosen : bg;
  };
  const font = 'font' in value && typeof value.font === 'string' && FONT.test(value.font)
    ? `"${value.font}", system-ui, sans-serif`
    : undefined;
  const tokens: Record<string, string> = {
    bg, 'bg-dark': backgrounds[1], surface: backgrounds[2],
    text: fg, 'text-strong': fg, muted: text(hex('muted') ?? fg), soft: fg,
    blue: signal('accent'), cyan: signal('cyan'), green: signal('green'),
    yellow: signal('yellow'), red: signal('red'), purple: signal('magenta'),
    orange: signal('orange'), teal: signal('cyan'),
    selection: panel('selection', accent), user: panel('user', accent),
    'on-user': fg, 'on-accent': accentInk,
    line: blend(fg, bg, 0.25), 'control-line': fg,
    'error-bg': panel('error_bg', signal('red')), 'error-line': signal('red'), 'error-text': fg,
  };
  if (font) tokens.sans = font;
  return { tokens, scheme: dark ? 'dark' : 'light' };
}
