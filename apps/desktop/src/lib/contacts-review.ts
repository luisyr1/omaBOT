// Revisión de contactos CSV (#916). Las reglas son del daemon (`review_contacts_csv`, que usa
// omabot_proto::contacts_report): aquí solo se filtra y se
// presenta lo que devuelve. Lo que corrige la persona va en `contacts-corrections.ts`.

export type ContactClass = 'unique' | 'exact_duplicate' | 'uncertain_match';
export type ExclusionCause =
  | 'invalid_email' | 'unsubscribe_conflict' | 'unsubscribed'
  | 'permission_unknown' | 'permission_denied' | 'unsubscribe_unknown';

export interface ContactsCsvReviewRow {
  row: number;
  class: ContactClass;
  class_label: string;
  eligible: boolean;
  exclusion_cause: ExclusionCause | null;
  reason: string;
  position: number | null;
}

export interface ContactsCsvReview {
  rows: ContactsCsvReviewRow[];
  missing_columns: { column: string; effect: string }[];
  unique_contacts: number;
  exact_duplicates: number;
  uncertain_rows: number;
  excluded_rows: number;
  eligible_contacts: number;
  ranking: string;
  possible_matches: { first_row: number; second_row: number }[];
  possible_matches_truncated: boolean;
  eligible_csv: string;
}

/** Igual que `MAX_REVIEW_CSV_BYTES` del daemon: así se avisa antes de enviar. */
export const MAX_CONTACTS_CSV_BYTES = 256 * 1024;

export type RowFilter = 'all' | 'excluded' | 'uncertain' | 'duplicate' | 'eligible' | 'corrected';

export const ROW_FILTERS: { id: RowFilter; label: string }[] = [
  { id: 'all', label: 'Todas las filas' },
  { id: 'excluded', label: 'Excluidas' },
  { id: 'uncertain', label: 'Dudosas' },
  { id: 'duplicate', label: 'Duplicadas' },
  { id: 'eligible', label: 'Aptas' },
  { id: 'corrected', label: 'Corregidas por ti' },
];

type Filterable = Pick<ContactsCsvReviewRow, 'eligible' | 'class'> & { corrected?: boolean };
export function filterRows<T extends Filterable>(rows: T[], filter: RowFilter): T[] {
  switch (filter) {
    case 'excluded': return rows.filter((row) => !row.eligible);
    case 'uncertain': return rows.filter((row) => row.class === 'uncertain_match');
    case 'duplicate': return rows.filter((row) => row.class === 'exact_duplicate');
    case 'eligible': return rows.filter((row) => row.eligible);
    case 'corrected': return rows.filter((row) => row.corrected);
    default: return rows;
  }
}

/** Tamaño en bytes UTF-8, como lo mide el daemon. */
export function csvBytes(csv: string): number {
  return new TextEncoder().encode(csv).length;
}

/** Tamaño para la persona: en KiB con un decimal, sin redondear hacia abajo hasta el máximo. */
export function formatKiB(bytes: number): string {
  const kib = Math.ceil((bytes / 1024) * 10) / 10;
  return `${kib.toLocaleString('es-ES', { maximumFractionDigits: 1 })} KiB`;
}

/** Aviso si `bytes` supera el máximo, con el tamaño actual y el máximo; `null` si cabe. */
export function sizeProblem(bytes: number): string | null {
  if (bytes <= MAX_CONTACTS_CSV_BYTES) return null;
  return `El CSV ocupa ${formatKiB(bytes)} y el máximo es ${formatKiB(MAX_CONTACTS_CSV_BYTES)}. `
    + 'Divide el archivo en varios más pequeños, con la misma cabecera, y revísalos por separado.';
}

/** Motivo por el que no se puede revisar el texto, o `null` si se puede enviar. */
export function csvProblem(csv: string): string | null {
  if (!csv.trim()) return 'Carga un archivo CSV o pega su contenido.';
  return sizeProblem(csvBytes(csv));
}

/** Texto de un archivo CSV y con qué codificación se ha leído. */
export interface DecodedCsv {
  text: string;
  encoding: 'utf-8' | 'windows-1252';
  /** Aviso para la persona si no era UTF-8 válido. */
  warning: string | null;
}

/**
 * Lee los bytes como UTF-8 estricto; si no lo son, como Windows-1252 (lo que suele guardar
 * Excel en español) y lo avisa. La marca BOM se conserva: el daemon la reconoce y la mantiene
 * en el CSV de aptos.
 */
export function decodeCsv(bytes: Uint8Array): DecodedCsv {
  try {
    return { text: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes), encoding: 'utf-8', warning: null };
  } catch {
    // Una marca UTF-8 seguida de bytes que no lo son: leída tal cual, ensuciaría la cabecera.
    const marked = bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf;
    return {
      text: new TextDecoder('windows-1252').decode(marked ? bytes.subarray(3) : bytes),
      encoding: 'windows-1252',
      warning: 'El archivo no estaba en UTF-8: se ha leído como Windows-1252 (Excel en español). '
        + 'Comprueba que las tildes y eñes se ven bien en el cuadro de texto; el CSV de aptos se exporta en UTF-8.',
    };
  }
}

/** «1 fila», «2 filas». */
export function plural(count: number, singular: string, pluralForm: string): string {
  return `${count} ${count === 1 ? singular : pluralForm}`;
}

/** Nombre del archivo exportado: el del original con «-aptos» o «-revision», o uno fijo si se pegó. */
export function exportFileName(source: string, suffix: 'aptos' | 'revision'): string {
  const base = source.replace(/\.csv$/i, '').replace(/[^\p{L}\p{N}._-]+/gu, '-').replace(/^-+|-+$/g, '');
  return `${base || 'contactos'}-${suffix}.csv`;
}

/** Resumen en una frase para anunciar al terminar la revisión. */
export function reviewSummary(review: ContactsCsvReview): string {
  const rows = review.rows.length;
  return `${rows === 1 ? 'Revisada' : 'Revisadas'} ${plural(rows, 'fila', 'filas')}: `
    + `${plural(review.unique_contacts, 'contacto único', 'contactos únicos')}, `
    + `${plural(review.exact_duplicates, 'fila duplicada', 'filas duplicadas')}, `
    + `${plural(review.uncertain_rows, 'fila dudosa', 'filas dudosas')}, `
    + `${plural(review.excluded_rows, 'fila excluida', 'filas excluidas')} `
    + `y ${plural(review.eligible_contacts, 'contacto apto', 'contactos aptos')}.`;
}
