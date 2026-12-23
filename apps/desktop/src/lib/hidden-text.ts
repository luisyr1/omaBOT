// Lo que no se ve en un texto, a la vista: caracteres invisibles, de dirección o que imitan a otros. Los
// marca igual que el daemon (`injection/unicode.rs`), como `⟦U+202E⟧`, y `hiddenParts` los separa para
// resaltarlos. Lo legítimo se respeta: los emoji compuestos y las uniones del árabe o las índicas.

import { hiddenParts } from './inbox.ts';

const emojiish = (c: number) => (c >= 0x1f000 && c <= 0x1faff) || (c >= 0x2600 && c <= 0x27bf) || (c >= 0x2300 && c <= 0x23ff)
  || (c >= 0x2b00 && c <= 0x2bff) || (c >= 0x2190 && c <= 0x21ff) || (c >= 0x25a0 && c <= 0x25ff)
  || [0x2934, 0x2935, 0x3030, 0x303d, 0x3297, 0x3299, 0xa9, 0xae, 0x203c, 0x2049, 0x2122, 0x2139, 0x24c2, 0x20e3].includes(c);
const joins = (c: number) => (c >= 0x600 && c <= 0x6ff) || (c >= 0x750 && c <= 0x77f) || (c >= 0x900 && c <= 0xdff) || (c >= 0xfb50 && c <= 0xfdff);

function invisible(c: number, before: number, after: number): boolean {
  if (c < 0x20) return c !== 9 && c !== 10 && c !== 13;
  if (c < 0x7f) return false;
  if (c <= 0x9f || c === 0xa0 || c === 0xad || c === 0x34f || c === 0x61c || c === 0x115f || c === 0x1160 || c === 0x180e) return true;
  if (c === 0x200d) return !((emojiish(before) || before === 0xfe0f) && emojiish(after)) && !(joins(before) && joins(after));
  if (c === 0x200c) return !(joins(before) && joins(after));
  if ((c >= 0x2000 && c <= 0x200f) || (c >= 0x2028 && c <= 0x202f) || (c >= 0x205f && c <= 0x206f)) return true;
  if (c === 0xfe0e || c === 0xfe0f) return !emojiish(before) && !(before >= 0x30 && before <= 0x39) && before !== 0x23 && before !== 0x2a;
  return (c >= 0xfe00 && c <= 0xfe0d) || (c >= 0xe0100 && c <= 0xe01ef) || (c >= 0xe0000 && c <= 0xe007f)
    || c === 0x2800 || c === 0x3000 || c === 0x3164 || c === 0xfeff || c === 0xffa0 || (c >= 0xd800 && c <= 0xdfff);
}

const code = (c: number) => `⟦U+${c.toString(16).toUpperCase().padStart(4, '0')}⟧`;

/** `text` con lo oculto escrito como código. Un texto limpio vuelve igual. */
export function revealHidden(text: string): string {
  if (/^[\x20-\x7e\t\r\n]*$/.test(text)) return text;
  const chars = [...text];
  const points = chars.map((char) => char.codePointAt(0)!);
  let out = '';
  for (let i = 0; i < chars.length; i++) {
    // Una bandera (🏴 con sus etiquetas y su cierre) es una sola imagen.
    if (points[i] === 0x1f3f4 && points[i + 1] >= 0xe0000 && points[i + 1] <= 0xe007f) {
      let end = i + 1;
      while (points[end + 1] >= 0xe0000 && points[end + 1] <= 0xe007f) end += 1;
      if (points[end] === 0xe007f) { out += chars.slice(i, end + 1).join(''); i = end; continue; }
    }
    out += invisible(points[i], points[i - 1] ?? 0, points[i + 1] ?? 0) ? code(points[i]) : chars[i];
  }
  // Letras cirílicas o griegas dentro de una palabra latina: se leen igual y no lo son.
  return out.replace(/[\p{L}\p{M}]+/gu, (word) => /\p{Script=Latin}/u.test(word) && /[Ͱ-Ͽἀ-῿Ѐ-ԯ]/.test(word)
    ? word.replace(/[Ͱ-Ͽἀ-῿Ѐ-ԯ]/g, (char) => char + code(char.codePointAt(0)!)) : word);
}

// Letras cirílicas y griegas (y algún signo) que se dibujan como una latina.
const TWINS = new Map([
  ...[...'аеорсухіјѕһԁԛԝӏАВЕКМНОРСТУХІЈЅԌԚԜӀ'].map((char, i) => [char, 'aeopcyxijshdqwlABEKMHOPCTYXIJSGQWI'[i]] as const),
  ...[...'ονΑΒΕΖΗΙΚΜΝΟΡΤΥΧ'].map((char, i) => [char, 'ovABEZHIKMNOPTYX'[i]] as const),
  ['‐', '-'], ['‑', '-'],
]);
const drawn = (text: string) => [...text.normalize('NFD')].map((char) => TWINS.get(char) ?? char).join('').normalize('NFC');
const FOREIGN = /[\p{Script=Cyrillic}\p{Script=Greek}]/u;
/** Tiene letras de otro alfabeto que no se confunden con las latinas: está escrito en él de verdad. */
const reallyForeign = (text: string) => [...text.normalize('NFD')].some((char) => FOREIGN.test(char) && !TWINS.has(char));

/** Palabras que se cambian por otras iguales a la vista y distintas por dentro. */
export function lookalikeNotes(removed: string, inserted: string): string[] {
  if (!removed || !inserted || /^[\x00-\x7f]*$/.test(removed + inserted)) return [];
  const pieces = (text: string) => new Set(text.match(/[\p{L}\p{N}\p{M}]+|[^\s\p{L}\p{N}\p{M}]/gu));
  const [old, fresh] = [pieces(removed), pieces(inserted)];
  const gone = new Map([...old].filter((word) => !fresh.has(word)).map((word) => [drawn(word), word]));
  const imitation = /\p{Script=Latin}/u.test(removed) && !FOREIGN.test(removed) && !reallyForeign(inserted);
  const notes: string[] = [];
  for (const word of fresh) {
    const twin = old.has(word) ? undefined : gone.get(drawn(word));
    if (hasHidden(word)) continue;
    if (twin === undefined) {
      // En un texto en letras latinas, una palabra nueva hecha solo de imitaciones no se escribe por casualidad.
      if (imitation && !old.has(word) && [...word].length > 1 && FOREIGN.test(word)) notes.push(`«${word}» está escrita con letras de otro alfabeto que imitan a las latinas`);
      continue;
    }
    const foreign = FOREIGN.test(word) || FOREIGN.test(twin);
    // «y» y «у» son palabras de verdad en español y en ruso: en una traducción no hay engaño.
    if (foreign && [...word].length === 1 && reallyForeign(FOREIGN.test(word) ? inserted : removed)) continue;
    notes.push(foreign ? `«${word}» se ve igual que «${twin}», pero no es la misma palabra: hay letras de otro alfabeto que imitan a las latinas`
      : `«${word}» se ve igual que «${twin}», pero está escrito con otros caracteres`);
  }
  return notes;
}

/** Una dirección para leerla: si su dominio lleva letras que no son del español ni del catalán, también como lo usa el navegador (`xn--…`). */
export function revealAddress(url: string): string {
  const shown = revealHidden(url);
  try {
    const { hostname } = new URL(url);
    const raw = decodeURIComponent(/^[a-z]+:\/\/([^/?#]*)/i.exec(url)?.[1] ?? '').normalize('NFC');
    const other = /[^\x00-\x7fáàéèíïóòúüñç·]/i.test(raw);
    return other && hostname.includes('xn--') ? `${shown} (dominio: ${hostname})` : shown;
  } catch { return shown; }
}

/** Trozos de `text` para pintar, con lo oculto aparte. */
export const visibleParts = (text: string) => hiddenParts(revealHidden(text));
export const hasHidden = (text: string) => revealHidden(text) !== text;
