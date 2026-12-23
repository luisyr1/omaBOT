import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_CONTACTS_CSV_BYTES, csvProblem, decodeCsv, exportFileName, filterRows, formatKiB, plural, reviewSummary, sizeProblem,
  type ContactsCsvReview, type ContactsCsvReviewRow,
} from '../src/lib/contacts-review.ts';

const row = (n: number, extra: Partial<ContactsCsvReviewRow>): ContactsCsvReviewRow => ({
  row: n, class: 'unique', class_label: 'Única o primera aparición', eligible: true,
  exclusion_cause: null, reason: 'El archivo indica permiso y no consta baja.', position: 1, ...extra,
});

const rows = [
  row(2, {}),
  row(3, { class: 'exact_duplicate', class_label: 'Duplicado exacto', position: 1 }),
  row(4, { class: 'uncertain_match', class_label: 'Coincidencia dudosa', position: 2 }),
  row(5, { eligible: false, exclusion_cause: 'unsubscribed', position: null }),
];

test('los filtros solo separan lo que ya ha clasificado el daemon', () => {
  assert.deepEqual(filterRows(rows, 'all').map((r) => r.row), [2, 3, 4, 5]);
  assert.deepEqual(filterRows(rows, 'excluded').map((r) => r.row), [5]);
  assert.deepEqual(filterRows(rows, 'uncertain').map((r) => r.row), [4]);
  assert.deepEqual(filterRows(rows, 'duplicate').map((r) => r.row), [3]);
  assert.deepEqual(filterRows(rows, 'eligible').map((r) => r.row), [2, 3, 4]);
});

test('avisa antes de enviar un CSV vacío o demasiado grande', () => {
  assert.match(csvProblem('  \n') ?? '', /Carga un archivo CSV/);
  assert.equal(csvProblem('Correo\nana@example.com\n'), null);
  assert.equal(csvProblem('a'.repeat(MAX_CONTACTS_CSV_BYTES)), null, 'justo en el máximo sí cabe');
  assert.equal(csvProblem('a'.repeat(MAX_CONTACTS_CSV_BYTES + 1)),
    'El CSV ocupa 256,1 KiB y el máximo es 256 KiB. Divide el archivo en varios más pequeños, con la misma cabecera, y revísalos por separado.',
    'dice el tamaño actual, el máximo y que se divida; un byte de más no se redondea a 256');
  // Se mide en bytes UTF-8, como el daemon: «ñ» ocupa dos.
  assert.match(csvProblem('ñ'.repeat(MAX_CONTACTS_CSV_BYTES / 2 + 1)) ?? '', /ocupa 256,1 KiB/);
  assert.match(sizeProblem(300 * 1024) ?? '', /ocupa 300 KiB y el máximo es 256 KiB/);
  assert.equal(sizeProblem(10), null);
  assert.equal(formatKiB(1536), '1,5 KiB');
});

test('el archivo de aptos toma el nombre del original sin rutas ni caracteres raros', () => {
  assert.equal(exportFileName('Lista de marzo.csv', 'aptos'), 'Lista-de-marzo-aptos.csv');
  assert.equal(exportFileName('clientes.CSV', 'aptos'), 'clientes-aptos.csv');
  assert.equal(exportFileName('Lista.csv', 'revision'), 'Lista-revision.csv');
  assert.equal(exportFileName('', 'aptos'), 'contactos-aptos.csv');
  assert.equal(exportFileName('///.csv', 'aptos'), 'contactos-aptos.csv');
});

test('el resumen anuncia los cinco recuentos', () => {
  const review: ContactsCsvReview = {
    rows, missing_columns: [], unique_contacts: 3, exact_duplicates: 1, uncertain_rows: 1,
    excluded_rows: 1, eligible_contacts: 2, ranking: '', possible_matches: [],
    possible_matches_truncated: false, eligible_csv: '',
  };
  assert.equal(reviewSummary(review),
    'Revisadas 4 filas: 3 contactos únicos, 1 fila duplicada, 1 fila dudosa, 1 fila excluida y 2 contactos aptos.');
  assert.equal(reviewSummary({ ...review, rows: [rows[0]], unique_contacts: 1, exact_duplicates: 0, uncertain_rows: 0, excluded_rows: 0, eligible_contacts: 1 }),
    'Revisada 1 fila: 1 contacto único, 0 filas duplicadas, 0 filas dudosas, 0 filas excluidas y 1 contacto apto.');
  assert.equal(plural(2, 'fila', 'filas'), '2 filas');
  assert.equal(plural(1, 'fila', 'filas'), '1 fila');
});

test('lee UTF-8 estricto con BOM y, si no lo es, Windows-1252 con aviso', () => {
  const header = 'Correo,Nombre\n';
  const utf8 = new TextEncoder().encode(`﻿${header}ana@example.com,Muñoz\n`);
  const fromUtf8 = decodeCsv(utf8);
  assert.equal(fromUtf8.encoding, 'utf-8');
  assert.equal(fromUtf8.warning, null);
  assert.ok(fromUtf8.text.startsWith('﻿Correo'), 'la BOM se conserva para que el daemon la mantenga al exportar');
  assert.ok(fromUtf8.text.includes('Muñoz'));

  // «Muñoz» guardado por Excel en Windows-1252: la «ñ» es el byte 0xF1, que no es UTF-8 válido.
  const ansi = Uint8Array.from([...new TextEncoder().encode(`${header}ana@example.com,Mu`), 0xf1, ...new TextEncoder().encode('oz\n')]);
  const fromAnsi = decodeCsv(ansi);
  assert.equal(fromAnsi.encoding, 'windows-1252');
  assert.equal(fromAnsi.text, `${header}ana@example.com,Muñoz\n`, 'sin caracteres de sustitución');
  assert.match(fromAnsi.warning ?? '', /no estaba en UTF-8.*Windows-1252/);

  // Con BOM y un byte suelto no UTF-8, también se avisa en vez de perder la letra.
  const mixed = Uint8Array.from([0xef, 0xbb, 0xbf, ...new TextEncoder().encode('Nombre\nMu'), 0xf1, ...new TextEncoder().encode('oz\n')]);
  const fromMixed = decodeCsv(mixed);
  assert.equal(fromMixed.encoding, 'windows-1252');
  assert.ok(!fromMixed.text.includes('�'));
});

test('una marca UTF-8 delante de texto Windows-1252 no ensucia la cabecera', () => {
  const text = 'Correo,Nombre\nana@example.com,Muñoz\n';
  const bytes = Uint8Array.from([0xef, 0xbb, 0xbf, ...Array.from(text, (char) => char.charCodeAt(0))]);
  const decoded = decodeCsv(bytes);
  assert.equal(decoded.encoding, 'windows-1252');
  assert.equal(decoded.text, text);
});
