// Lo que un cambio propuesto en una celda o en una diapositiva trae y no salta a la vista, dicho con palabras.
// Ahí el texto es texto sin formato: las notas de Markdown (`format-changes.ts`) solo valen para documentos.
import { lookalikeNotes, visibleParts } from './hidden-text.ts';

const hidden = (text: string) => visibleParts(text).filter((part) => part.hidden).map((part) => part.text);
const told = (verb: string, codes: string[]) =>
  `${verb} ${codes.length === 1 ? 'un carácter que no se ve' : `${codes.length} caracteres que no se ven`}: ${[...new Set(codes)].join(' ')}`;

export function plainNotes(before: string, after: string): string[] {
  if (before === after) return [];
  const notes = lookalikeNotes(before, after);
  const [had, has] = [hidden(before), hidden(after)];
  if (had.join() !== has.join()) {
    if (has.length) notes.push(told('Trae', has));
    if (had.length) notes.push(told('Había', had));
  }
  if (before.replace(/\s+/g, '') === after.replace(/\s+/g, '')) {
    notes.push(before.trim() || after.trim() ? 'Solo cambian espacios o saltos de línea.' : 'Son solo espacios.');
  }
  return notes;
}
