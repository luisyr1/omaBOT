import { fold } from './palette.ts';

const wordsOf = (query: string) => fold(query).trim().split(/\s+/).filter(Boolean);

/** Parte `text` en trozos, marcando los que coinciden con alguna palabra de la búsqueda. */
export function highlight(text: string, query: string): { text: string; hit: boolean }[] {
  const words = wordsOf(query);
  // Se compara letra a letra: quitar tildes no debe descolocar los trozos.
  const chars = [...text];
  const folded = chars.map((char) => fold(char));
  const hits = new Array<boolean>(chars.length).fill(false);
  for (const word of words) {
    for (let start = 0; start < chars.length; start++) {
      let seen = '';
      let end = start;
      while (end < chars.length && seen.length < word.length) seen += folded[end++];
      if (seen === word) hits.fill(true, start, end);
    }
  }
  const parts: { text: string; hit: boolean }[] = [];
  chars.forEach((char, i) => {
    const last = parts.at(-1);
    if (last?.hit === hits[i]) last.text += char;
    else parts.push({ text: char, hit: hits[i] });
  });
  return parts;
}

/** Controles que explican el resultado cuando la coincidencia no está en lo que se ve de la fila. */
export function hiddenMatches(query: string, keywords: string, shown: string): string[] {
  const visible = fold(shown);
  const missing = wordsOf(query).filter((word) => !visible.includes(word));
  if (!missing.length) return [];
  return [...new Set(keywords.split(',').map((item) => item.trim()))]
    .filter((item) => missing.some((word) => fold(item).includes(word)))
    .slice(0, 3);
}
