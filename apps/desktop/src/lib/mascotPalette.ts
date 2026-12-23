// Paleta de las mascotas (#544): los 16 colores, en un solo sitio.
//
// Propuesta pendiente de comparar con el lienzo de diseño de la persona. Todos pasan 3:1
// sobre los fondos de las tres pieles (#545) y dejan leer los ojos oscuros del estilo
// sólido (ver tests/mascotPalette.test.ts). El daemon guarda cualquier `#rrggbb`: la app lo
// pinta con el color de la paleta más cercano (`nearestColor`).

export type MascotColorId =
  | 'blanco'
  | 'marron'
  | 'rojo'
  | 'naranja'
  | 'ambar'
  | 'amarillo'
  | 'lima'
  | 'verde'
  | 'turquesa'
  | 'cian'
  | 'azul'
  | 'indigo'
  | 'violeta'
  | 'fucsia'
  | 'rosa'
  | 'gris';

export interface MascotColor {
  id: MascotColorId;
  name: string;
  hex: string;
}

export const MASCOT_COLORS: readonly MascotColor[] = [
  { id: 'blanco', name: 'Blanco', hex: '#e9e7f2' },
  { id: 'marron', name: 'Marrón', hex: '#c99a74' },
  { id: 'rojo', name: 'Rojo', hex: '#f7768e' },
  { id: 'naranja', name: 'Naranja', hex: '#ff9e64' },
  { id: 'ambar', name: 'Ámbar', hex: '#e0af68' },
  { id: 'amarillo', name: 'Amarillo', hex: '#f1d86b' },
  { id: 'lima', name: 'Lima', hex: '#c6e36c' },
  { id: 'verde', name: 'Verde', hex: '#9ece6a' },
  { id: 'turquesa', name: 'Turquesa', hex: '#5fd4b6' },
  { id: 'cian', name: 'Cian', hex: '#7dcfff' },
  { id: 'azul', name: 'Azul', hex: '#7aa2f7' },
  { id: 'indigo', name: 'Índigo', hex: '#9d9cf9' },
  { id: 'violeta', name: 'Violeta', hex: '#bb9af7' },
  { id: 'fucsia', name: 'Fucsia', hex: '#ee80d6' },
  { id: 'rosa', name: 'Rosa', hex: '#f5a9c8' },
  { id: 'gris', name: 'Gris', hex: '#a4a8b8' },
];

/** Tinta de los ojos en el estilo sólido. */
export const EYE_INK = '#16161e';

/** Fondos de las tres pieles de #545 (base, panel y elevado). */
export const SKIN_BACKGROUNDS: Record<string, readonly string[]> = {
  noche: ['#13141c', '#171822', '#1f2233'],
  grafito: ['#0b0b0d', '#111113', '#1a1a1d'],
  calido: ['#181714', '#1d1c18', '#24221e'],
};

function rgb(hex: string): [number, number, number] {
  const n = parseInt(hex.replace('#', ''), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** Luminancia relativa (WCAG 2). */
export function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Contraste WCAG entre dos colores (1 a 21). */
export function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/** El color que se ve al pintar `fg` con opacidad `alpha` sobre `bg`. */
export function blend(fg: string, bg: string, alpha: number): string {
  const under = rgb(bg);
  const mixed = rgb(fg).map((c, i) => Math.round(c * alpha + under[i] * (1 - alpha)));
  return '#' + mixed.map((c) => c.toString(16).padStart(2, '0')).join('');
}

const HEX =/^#[0-9a-f]{6}$/i;

/** El mismo tono con otra claridad (0 a 1) y, si se pide, más saturado. */
function withLightness(hex: string, lightness: number, boost = 1): string {
  const [r, g, b] = rgb(hex).map((c) => c / 255);
  const [hi, lo] = [Math.max(r, g, b), Math.min(r, g, b)];
  const d = hi - lo;
  const l = (hi + lo) / 2;
  const s = Math.min(1, (d ? d / (1 - Math.abs(2 * l - 1)) : 0) * boost);
  const h = !d ? 0 : hi === r ? ((g - b) / d + 6) % 6 : hi === g ? (b - r) / d + 2 : (r - g) / d + 4;
  const a = s * Math.min(lightness, 1 - lightness);
  const channel = (n: number) => {
    const k = (n + h * 2) % 12;
    const v = lightness - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return Math.round(v * 255).toString(16).padStart(2, '0');
  };
  return `#${channel(0)}${channel(8)}${channel(4)}`;
}

/** Luminancia de cada color de la paleta entre la del más oscuro (0) y la del más claro (1). */
function brightness(hex: string): number {
  const all = MASCOT_COLORS.map((c) => luminance(c.hex));
  return (luminance(hex) - Math.min(...all)) / (Math.max(...all) - Math.min(...all));
}

/**
 * El color de un bot sobre un tema de Omarchy: siempre el suyo, porque por él se le reconoce, y
 * solo más oscuro o más claro lo justo para llegar a 3:1 sobre los fondos del tema. Solo cambia
 * la vista: los identificadores y colores guardados, no.
 */
export function mascotThemeColor(color: MascotColor, tokens?: Record<string, string>): string {
  if (!tokens) return color.hex;
  const backgrounds = [tokens.bg, tokens['bg-dark'], tokens.surface, tokens.user].filter((c) => HEX.test(c ?? ''));
  const least = (hex: string) => Math.min(...backgrounds.map((bg) => contrast(hex, bg)));
  const light = luminance(tokens.bg) > luminance(tokens.text);
  // En claro, el blanco pasa a ser la tinta: oscurecido a medias sería otro gris.
  if (light && color.id === 'blanco') return withLightness(color.hex, 0.24);
  // En claro se conserva el orden: los que ya eran más oscuros quedan más oscuros.
  const wanted = light ? 3.1 + 0.9 * (1 - brightness(color.hex)) : 3;
  if (least(color.hex) >= wanted) return color.hex;
  // Al oscurecer, los pastel pierden viveza: se les da un poco. El rosa, menos, o sería otro rojo.
  const boost = !light || color.id === 'gris' ? 1 : color.id === 'rosa' ? 0.72 : 1.1;
  let best = color.hex;
  for (let step = 1; step <= 100; step++) {
    const l = light ? 0.9 - step * 0.009 : 0.5 + step * 0.005;
    const next = withLightness(color.hex, l, boost);
    if (least(next) > least(best)) best = next;
    if (least(next) >= wanted) return next;
  }
  return best;
}

/** Conserva los ojos y el borde legibles sobre el relleno compuesto de la mascota. */
export function mascotThemeOpacity(color: string, opacity: number, backgrounds: string[]): number {
  for (let step = 10; step > 0; step--) {
    const candidate = opacity * step / 10;
    if (backgrounds.every((bg) => contrast(color, blend(color, bg, candidate)) >= 3)) {
      return candidate;
    }
  }
  return 0;
}

/** El color de la paleta más cercano a `hex` (distancia en RGB); azul si no es válido. */
export function nearestColor(hex: string): MascotColor {
  const fallback = MASCOT_COLORS[10];
  if (!HEX.test(hex)) return fallback;
  const [r, g, b] = rgb(hex);
  let best = fallback;
  let bestD = Infinity;
  for (const c of MASCOT_COLORS) {
    const [cr, cg, cb] = rgb(c.hex);
    const d = (r - cr) ** 2 + (g - cg) ** 2 + (b - cb) ** 2;
    if (d < bestD) {
      best = c;
      bestD = d;
    }
  }
  return best;
}
