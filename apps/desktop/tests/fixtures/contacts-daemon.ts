// Revisión como la que daría el daemon para un CSV ficticio. Las causas y los puestos salen de las reglas de
// la app, que `contacts-corrections.test.ts` compara con una respuesta real; aquí solo sirve para la pantalla.
import { evaluate, normalize, readTable } from '../../src/lib/contacts-corrections.ts';
import type { ContactsCsvReview, ContactsCsvReviewRow } from '../../src/lib/contacts-review.ts';

const REASONS: Record<string, string> = {
  ok: 'El archivo indica permiso y no consta baja.',
  invalid_email: 'El correo está vacío o no es válido.',
  unsubscribed: 'Consta una baja en esta fila o en otra con el mismo correo.',
  permission_unknown: 'No se sabe si hay permiso, en esta fila o en otra con el mismo correo.',
  permission_denied: 'El archivo indica que no hay permiso, en esta fila o en otra con el mismo correo.',
  unsubscribe_unknown: 'No se sabe si hay una baja, en esta fila o en otra con el mismo correo.',
};

export function daemonReview(csv: string): ContactsCsvReview {
  const count = csv.trimEnd().split('\n').length - 1;
  const row = (n: number): ContactsCsvReviewRow => ({
    row: n + 2, class: 'unique', class_label: 'Única o primera aparición', eligible: true, exclusion_cause: null, reason: REASONS.ok, position: null,
  });
  const review: ContactsCsvReview = {
    rows: Array.from({ length: count }, (_, n) => row(n)), missing_columns: [], unique_contacts: 0, exact_duplicates: 0, uncertain_rows: 0,
    excluded_rows: 0, eligible_contacts: 0, ranking: 'Orden de los aptos: interés (alto, medio, bajo), después fecha AAAA-MM-DD más reciente y, en empate, orden de fila; sin valor reconocido va al final.',
    possible_matches: [], possible_matches_truncated: false, eligible_csv: '',
  };
  const table = readTable(csv, review);
  if (!table) throw new Error('CSV con comillas sin cerrar');
  for (const variants of table.variants.values()) {
    variants.flat().forEach((n, index) => {
      if (variants.length > 1) Object.assign(review.rows[n - 2], { class: 'uncertain_match', class_label: 'Coincidencia dudosa' });
      else if (index) Object.assign(review.rows[n - 2], { class: 'exact_duplicate', class_label: 'Duplicado exacto' });
    });
  }
  // Mismo nombre y misma empresa, o ninguna en una de las dos.
  const named = new Map<string, number[]>();
  for (const { row: n, name, company, email, validEmail } of table.people) {
    if (!validEmail || !name) continue;
    const others = named.get(normalize(name)) ?? [];
    const match = others.map((other) => table.byRow.get(other)!)
      .find((other) => other.email !== email && (!other.company || !company || normalize(other.company) === normalize(company)));
    if (match) review.possible_matches.push({ first_row: match.row, second_row: n });
    named.set(normalize(name), [...others, n]);
  }
  const result = evaluate(table, review, new Map());
  for (const item of result.rows) {
    Object.assign(review.rows[item.row - 2], {
      eligible: item.eligible, exclusion_cause: item.cause, position: item.position,
      reason: REASONS[item.cause ?? 'ok'] + (item.class === 'exact_duplicate' ? ' Repite una fila anterior: es el mismo contacto.'
        : item.class === 'uncertain_match' ? ' Otra fila tiene el mismo correo y datos distintos: revísalas.' : ''),
    });
  }
  return {
    ...review, unique_contacts: result.unique, exact_duplicates: review.rows.filter((item) => item.class === 'exact_duplicate').length,
    uncertain_rows: result.uncertain, excluded_rows: result.excluded, eligible_contacts: result.eligible,
  };
}

const NAMES = ['Ana Ríos', 'Leo Vidal', 'Mar Soto', 'Iker Paz', 'Noa Gil', 'Teo Mora', 'Eva Luna', 'Hugo Rey'];
/** Lista grande con personas inventadas: hay repetidas, dudosas, bajas y permisos sin indicar. */
export function bigCsv(rows: number): string {
  const lines = ['Correo,Nombre,Empresa,Baja,Permiso,Interés,Fecha'];
  for (let n = 0; n < rows; n++) {
    const twin = n % 50 === 49 ? n - 1 : n;
    lines.push([`p${twin}@example.com`, `${NAMES[n % 8]} ${twin}${twin === n ? '' : ' B'}`, '', n % 17 ? 'no' : 'sí', n % 11 ? 'sí' : '', ['alto', 'medio', 'bajo'][n % 3], `2026-0${1 + (n % 9)}-1${n % 10}`].join(','));
  }
  return `${lines.join('\n')}\n`;
}
