import assert from 'node:assert/strict';
import { draftStorage } from '../src/lib/draft-storage.ts';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  addSheetComment, createSpreadsheetDraft, createSpreadsheetSender, editCell, extractSpreadsheet, hasOwnSheetWork, restoreSpreadsheetDraft, spreadsheetDraftShape,
  readSpreadsheetProposal,
  restoreSpreadsheetRevision, sanitizeSpreadsheetRevisions, SPREADSHEET_HISTORY_LIMIT,
  formulaCellCount, isSpreadsheetReviewSent,
  parseDelimited, serializeDelimited, serializeXlsx, spreadsheetReviewMessage, xlsxExportNotice, xmlInvalidCharacterCount,
  defaultSaveFormulas, formulaSafety, saveFormulasChoice,
} from '../src/lib/spreadsheet-draft.ts';
import { decideSheetChanges, sheetChangeState, sheetProposal } from '../src/lib/sheet-proposal.ts';

const source = 'Concepto,Coste,Total\nServicio,10,=B2*2';
const component = readFileSync(new URL('../src/lib/SheetGrid.svelte', import.meta.url), 'utf8');

test('acepta cada celda propuesta por separado, rechaza sin alterar y conserva historial restaurable', () => {
  const original = createSpreadsheetDraft('Concepto,Coste\nServicio,10', 'csv');
  const changes = sheetProposal(original.rows, [['Concepto', 'Coste'], ['Servicio', '12']]);
  assert.equal(changes.length, 1);
  const rejected = decideSheetChanges(original, changes, [changes[0].id], false);
  assert.equal(rejected.draft.rows[1][1], '10');
  assert.equal(rejected.draft.revisions.length, 0);
  assert.equal(rejected.changes[0].status, 'rejected');

  const accepted = decideSheetChanges(original, changes, [changes[0].id], true);
  assert.equal(accepted.draft.rows[1][1], '12');
  assert.equal(accepted.draft.revisions.length, 1);
  assert.equal(accepted.changes[0].status, 'accepted');
  const restored = restoreSpreadsheetRevision(accepted.draft, accepted.draft.revisions[0].id);
  assert.equal(restored.rows[1][1], '10');
  assert.equal(restored.revisions.length, 2);
});

test('aceptar y rechazar propuestas no llaman al emisor del chat', () => {
  const original = createSpreadsheetDraft('A,B\nuno,dos', 'csv');
  const changes = sheetProposal(original.rows, [['A', 'B'], ['uno', 'tres']]);
  let sends = 0;
  const sender = createSpreadsheetSender(async () => { sends += 1; return {}; }, () => 'id');
  const rejected = decideSheetChanges(original, changes, [changes[0].id], false);
  assert.equal(rejected.draft.rows[1][1], 'dos');
  assert.equal(rejected.changes[0].status, 'rejected');
  const accepted = decideSheetChanges(original, changes, [changes[0].id], true);
  assert.equal(accepted.draft.rows[1][1], 'tres');
  assert.equal(accepted.changes[0].status, 'accepted');
  assert.equal(typeof sender.send, 'function');
  assert.equal(sends, 0);
});

test('valida el pegado sin bloque por estructura y columnas de la hoja actual', () => {
  assert.deepEqual(readSpreadsheetProposal('Concepto,Coste\nServicio,12\nExtra,8', ',', false, 2, 2), [['Concepto', 'Coste'], ['Servicio', '12'], ['Extra', '8']]);
  assert.equal(readSpreadsheetProposal('Frase, con varias, comas', ',', false, 2, 2), null);
  assert.equal(readSpreadsheetProposal('No, lo tengo', ',', false, 2, 2), null);
  assert.equal(readSpreadsheetProposal('No puedo extraer una tabla', ',', false, 2, 2), null);
  assert.equal(readSpreadsheetProposal('Solo una columna\nCon otra fila', ',', false, 1, 2), null);
  assert.equal(readSpreadsheetProposal('  ', ',', false, 2, 2), null);
  assert.equal(readSpreadsheetProposal('Concepto,Coste\nServicio,12', ',', true, 2, 2), null);
});

test('distingue aceptación, rechazo y conflicto por celda editada', () => {
  const original = createSpreadsheetDraft('Concepto,Coste\nServicio,10', 'csv');
  const changes = sheetProposal(original.rows, [['Concepto', 'Coste'], ['Servicio', '12']]);
  const accepted = decideSheetChanges(original, changes, [changes[0].id], true);
  const rejected = decideSheetChanges(original, changes, [changes[0].id], false);
  assert.equal(accepted.changes[0].status, 'accepted');
  assert.equal(rejected.changes[0].status, 'rejected');

  const edited = editCell(original, 1, 1, '11');
  const conflict = decideSheetChanges(edited, changes, [changes[0].id], true);
  assert.equal(conflict.changes[0].status, 'pending', 'sigue a la vista hasta que la persona lo descarte');
  assert.equal(sheetChangeState(conflict.changes[0], edited.rows), 'conflict');
  assert.equal(conflict.draft.rows[1][1], '11');
});

function readStoredZip(bytes: Uint8Array): Map<string, string> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const decoder = new TextDecoder(); const entries = new Map<string, string>(); let offset = 0;
  while (view.getUint32(offset, true) === 0x04034b50) {
    const nameLength = view.getUint16(offset + 26, true); const extraLength = view.getUint16(offset + 28, true);
    const size = view.getUint32(offset + 18, true); const nameAt = offset + 30;
    const name = decoder.decode(bytes.subarray(nameAt, nameAt + nameLength)); const dataAt = nameAt + nameLength + extraLength;
    entries.set(name, decoder.decode(bytes.subarray(dataAt, dataAt + size))); offset = dataAt + size;
  }
  return entries;
}

test('escribe por defecto como texto literal el contenido que empieza por igual', () => {
  const draft = createSpreadsheetDraft('Nombre,Importe,Fórmula\nA & B,12,=B2*2\nTexto,"<seguro> & sí",', 'csv');
  draft.rows[0][0] = 'Nombre';
  const bytes = serializeXlsx(draft.rows);
  assert.equal(new DataView(bytes.buffer, bytes.byteOffset).getUint32(0, true), 0x04034b50);
  const files = readStoredZip(bytes);
  assert.ok(files.has('[Content_Types].xml'));
  const xml = files.get('xl/worksheets/sheet1.xml')!;
  assert.match(xml, /<c r="C2" t="inlineStr"><is><t xml:space="preserve">=B2\*2<\/t><\/is><\/c>/);
  assert.match(xml, /A &amp; B/);
  assert.match(xml, /&lt;seguro&gt; &amp; sí/);
  assert.match(xml, /<c r="C3" t="inlineStr"><is><t xml:space="preserve"><\/t><\/is><\/c>/);
});

test('solo opt-in emite fórmulas y el recuento incluye celdas no vacías con prefijo igual', () => {
  const rows = [['=1+1', '=SUM(A1:A2)', '='], ['texto', '=2']];
  assert.equal(formulaCellCount(rows), 3);
  const xml = readStoredZip(serializeXlsx(rows, { saveFormulas: true })).get('xl/worksheets/sheet1.xml')!;
  assert.equal((xml.match(/<f>/g) ?? []).length, 3);
  assert.match(xml, /<f>1\+1<\/f>/);
});

test('una sola «=» sigue siendo texto aunque se guarden fórmulas; «=A1&B1» sí es fórmula y su & va escapado', () => {
  const xml = readStoredZip(serializeXlsx([['=', '=A1&B1']], { saveFormulas: true })).get('xl/worksheets/sheet1.xml')!;
  assert.match(xml, /<c r="A1" t="inlineStr"><is><t xml:space="preserve">=<\/t><\/is><\/c>/);
  assert.match(xml, /<c r="B1"><f>A1&amp;B1<\/f><\/c>/);
  assert.equal((xml.match(/<f>/g) ?? []).length, 1);
  // El recuento del aviso sigue a lo que se emite: el «=» suelto no cuenta como fórmula.
  assert.equal(formulaCellCount([['=', '=A1&B1']]), 1);
  assert.match(xlsxExportNotice('Hoja.xlsx', { omitted: 0, formulaCells: formulaCellCount([['=', '=A1&B1']]), saveFormulas: true }), /La fórmula se ha guardado para que Excel haga las cuentas\./);
});

test('tras descargar, el aviso dice el nombre y cuenta las fórmulas según se hayan guardado', () => {
  const formulas = xlsxExportNotice('ventas.xlsx', { omitted: 0, formulaCells: 3, saveFormulas: true });
  assert.equal(formulas, 'Descargando «ventas.xlsx». Suele quedar en tu carpeta de descargas. Las 3 fórmulas se han guardado para que Excel haga las cuentas.');
  assert.doesNotMatch(formulas, /ruta|navegador|se ha guardado en|Búscalo/, 'no afirma dónde ha quedado ni habla del navegador');

  const text = xlsxExportNotice('Hoja.xlsx', { omitted: 3, formulaCells: 2, saveFormulas: false });
  assert.match(text, /^Descargando «Hoja\.xlsx»\. Suele quedar en tu carpeta de descargas\./);
  assert.match(text, /Se omitieron 3 caracteres no permitidos por XML 1\.0/);
  assert.match(text, /Las 2 celdas con «=» se han guardado como texto\./);

  assert.equal(xlsxExportNotice('una.xlsx', { omitted: 0, formulaCells: 1, saveFormulas: true }).endsWith('La fórmula se ha guardado para que Excel haga las cuentas.'), true);
  assert.doesNotMatch(xlsxExportNotice('Vacía.xlsx', { omitted: 0, formulaCells: 0, saveFormulas: false }), /«=»|fórmula/);
});

test('«Guardar fórmulas» viene marcada solo si todas las fórmulas son cálculos normales', () => {
  assert.equal(defaultSaveFormulas([['Total', '=SUM(B1:B3)', '=IF(A1>0,ROUND(B1/2,1),0)'], ['1', '2', '3']]), true);
  assert.equal(defaultSaveFormulas([['=COUNTIF(A1:A3,"x")+AVERAGE(B1:B2)*2', '=$A$1^2']]), true);
  assert.equal(defaultSaveFormulas([['Solo texto', '1,5']]), false, 'sin fórmulas no hay nada que marcar');
  assert.equal(defaultSaveFormulas([['=', 'x']]), false, 'el «=» suelto no es una fórmula');

  const link = formulaSafety([['=HYPERLINK("https://ejemplo.invalid";"web")', '=SUM(A1:A2)']]);
  assert.equal(defaultSaveFormulas([['=HYPERLINK("https://ejemplo.invalid";"web")', '=SUM(A1:A2)']]), false);
  assert.equal(link.count, 2);
  assert.deepEqual(link.unsafe.map((item) => item.cell), ['A1']);
  assert.match(link.unsafe[0].reason, /HYPERLINK, que puede pedir o abrir algo de fuera/);
});

test('cada fórmula que no es cálculo normal queda explicada: otra hoja, fichero, «|», función o nombre', () => {
  const cases: [string, RegExp][] = [
    ['=Hoja2!A1+1', /otra hoja/],
    ['=[otro.xlsx]Hoja1!A1', /otro fichero/],
    ['=A1|B1', /«\|»/],
    ['=WEBSERVICE("x")', /WEBSERVICE/],
    ['=FOO(1)', /función FOO/],
    ['=Total*2', /«Total»/],
    ['=A1+{1}', /caracteres/],
  ];
  for (const [formula, reason] of cases) {
    const safety = formulaSafety([[formula]]);
    assert.equal(safety.unsafe.length, 1, formula);
    assert.match(safety.unsafe[0].reason, reason, formula);
    assert.equal(defaultSaveFormulas([[formula]]), false, formula);
  }
});

test('una fórmula mal escrita no cuenta como cálculo normal, aunque sus funciones lo sean', () => {
  for (const formula of ['=SUM(A1,', '=SUM(A1', '=1+', '=5 5', '=1,5+A1', '=SUM(A1:A2', '=(A1+2', '=A1+2)', '=A1+*2', '=2*', '=SUM(,A1)', '=SUM(A1 A2)', '=SUM(A1,,A2)', '=1.', '=A1 B1', '=(A1)(B1)', '=()']) {
    const safety = formulaSafety([[formula]]);
    assert.equal(safety.unsafe.length, 1, formula);
    assert.match(safety.unsafe[0].reason, /no está bien escrita/, formula);
    assert.equal(defaultSaveFormulas([[formula]]), false, formula);
  }
  assert.match(formulaSafety([['=IF(A1>0;1;2)']]).unsafe[0].reason, /Excel espera comas/);
  for (const formula of ['=(A1+B1)*2', '=-A1', '=10%', '=SUM(A1:A3,B2)', '=IF(A1>=2,"sí","no")', '=ROUND(A1,2)', '=SUM(1,2)', '=SUM(A1:A2)', '=(A1+2)*3', '=SUM()', '=A1%', '=$A$1^2']) {
    assert.equal(defaultSaveFormulas([[formula]]), true, formula);
  }
});

test('una elección manual de la casilla manda sobre el valor por defecto', () => {
  const sum = [['=SUM(A1:A2)']];
  const link = [['=HYPERLINK("x";"y")']];
  assert.equal(saveFormulasChoice(undefined, sum), true, 'por defecto, marcada');
  assert.equal(saveFormulasChoice(false, sum), false, 'la persona la desmarca');
  assert.equal(saveFormulasChoice(undefined, link), false, 'por defecto, desmarcada');
  assert.equal(saveFormulasChoice(true, link), true, 'la persona la marca aunque haya un enlace');
});

test('el recuento del aviso cuenta solo fórmulas: el «=» suelto no cuenta', () => {
  assert.equal(formulaCellCount([['=', '=A1&B1']]), 1);
  assert.equal(formulaSafety([['=', '=A1&B1']]).count, 1);
  assert.match(xlsxExportNotice('Hoja.xlsx', { omitted: 0, formulaCells: formulaCellCount([['=', '=A1&B1']]), saveFormulas: true }), /La fórmula se ha guardado/);
});

test('el gráfico OOXML usa únicamente el rango tabular solicitado y no añade fórmulas a la hoja', () => {
  const files = readStoredZip(serializeXlsx([['Etiqueta', 'Ventas', 'Ajena'], ['Ene', '12', '=1+1'], ['Feb', '18', '99'], ['Fuera', '500', '700']], { chartRange: 'A1:B3' }));
  const chart = files.get('xl/charts/chart1.xml')!;
  const sheet = files.get('xl/worksheets/sheet1.xml')!;
  assert.match(chart, /<c:f>'Hoja1'!\$A\$2:\$A\$3<\/c:f>/);
  assert.match(chart, /<c:f>'Hoja1'!\$B\$2:\$B\$3<\/c:f>/);
  assert.match(chart, /<c:numCache><c:formatCode>General<\/c:formatCode><c:ptCount val="2"\/><c:pt idx="0"><c:v>12<\/c:v><\/c:pt><c:pt idx="1"><c:v>18<\/c:v><\/c:pt><\/c:numCache>/);
  assert.match(chart, /<c:strCache><c:ptCount val="2"\/><c:pt idx="0"><c:v>Ene<\/c:v><\/c:pt><c:pt idx="1"><c:v>Feb<\/c:v><\/c:pt><\/c:strCache>/);
  assert.doesNotMatch(chart, /C[1-4]|A4|B4|500|700/);
  assert.equal((chart.match(/<c:ser>/g) ?? []).length, 1);
  assert.doesNotMatch(sheet, /<f>/);
  assert.match(sheet, /=1\+1/);
  assert.equal(files.has('xl/worksheets/_rels/sheet1.xml.rels'), true);
});

test('rechaza rangos de gráfico malformados o fuera de la tabla', () => {
  const rows = [['Etiqueta', 'Ventas'], ['Ene', '12']];
  assert.throws(() => serializeXlsx(rows, { chartRange: 'A1:B3' }), /dentro de la tabla/);
  assert.throws(() => serializeXlsx(rows, { chartRange: 'A1;B2' }), /formato A1:B3/);
  assert.throws(() => serializeXlsx([['Etiqueta', 'Ventas'], ['Ene', '0x10']], { chartRange: 'A1:B2' }), /al menos un número/);
});

test('cacha decimales con punto y coma, excluye texto ambiguo y conserva sus valores en la hoja', () => {
  const rows = [
    ['Etiqueta', 'Ventas'], ['Punto', '1.25'], ['Coma', '1,25'], ['Mixto punto-coma', '1.2,5'],
    ['Mixto coma-punto', '1,2.5'], ['Hexadecimal', '0x10'], ['Miles coma', '1,234'], ['Miles punto', '1.234'], ['Miles largo coma', '1234,567'], ['Miles largo punto', '1234.567'],
    ['Decimal incompleto punto', '1.'], ['Decimal incompleto coma', '1,'],
  ];
  const files = readStoredZip(serializeXlsx(rows, { chartRange: 'A1:B12' }));
  const chart = files.get('xl/charts/chart1.xml')!;
  const sheet = files.get('xl/worksheets/sheet1.xml')!;
  assert.match(chart, /<c:numCache><c:formatCode>General<\/c:formatCode><c:ptCount val="2"\/><c:pt idx="0"><c:v>1\.25<\/c:v><\/c:pt><c:pt idx="1"><c:v>1\.25<\/c:v><\/c:pt><\/c:numCache>/);
  assert.match(chart, /<c:strCache><c:ptCount val="2"\/><c:pt idx="0"><c:v>Punto<\/c:v><\/c:pt><c:pt idx="1"><c:v>Coma<\/c:v><\/c:pt><\/c:strCache>/);
  assert.match(chart, /<c:v>Ventas<\/c:v><\/c:pt><\/c:strCache>/);
  const numericCache = chart.match(/<c:numCache>[\s\S]*?<\/c:numCache>/)?.[0] ?? '';
  const stringCaches = [...chart.matchAll(/<c:strCache>[\s\S]*?<\/c:strCache>/g)].map(([cache]) => cache).join('');
  for (const value of ['1234,567', '1234.567']) {
    assert.doesNotMatch(numericCache, new RegExp(value.replace('.', '\\.'), 'g'));
    assert.doesNotMatch(stringCaches, new RegExp(value.replace('.', '\\.'), 'g'));
  }
  assert.doesNotMatch(chart, /<\/pt>/);
  assert.doesNotMatch(chart, /Mixto punto-coma|Mixto coma-punto|Hexadecimal|Miles coma|Miles punto|Miles largo|Decimal incompleto|0x10|1,234|1\.234|1234,567|1234\.567|1,</);
  for (const value of ['1.2,5', '1,2.5', '0x10', '1,234', '1.234', '1234,567', '1234.567', '1.', '1,']) assert.ok(sheet.includes(`<t xml:space="preserve">${value}</t>`));
});

test('omite controles XML 1.0, cuenta omisiones y no produce esos caracteres en el XML', () => {
  const rows = [['antes\u0001medio\u000Bfin\uFFFE', '=1\u0002+2\uFFFF']];
  assert.equal(xmlInvalidCharacterCount(rows), 5);
  const xml = readStoredZip(serializeXlsx(rows, { saveFormulas: true })).get('xl/worksheets/sheet1.xml')!;
  assert.doesNotMatch(xml, /[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/);
  assert.match(xml, /antesmediofin/);
  assert.match(xml, /<f>1\+2<\/f>/);
});

test('detecta CSV/TSV en una página y conserva comillas, saltos y fórmulas como texto', () => {
  assert.deepEqual(extractSpreadsheet(`Título\n\n\`\`\`csv\n${source}\n\`\`\``), { format: 'csv', source });
  assert.equal(extractSpreadsheet('sin tabla'), null);
  const parsed = parseDelimited('a,"b, c","línea 1\nlínea 2"\nx,"dice ""hola"""', ',');
  assert.deepEqual(parsed, [['a', 'b, c', 'línea 1\nlínea 2'], ['x', 'dice "hola"', '']]);
  const draft = createSpreadsheetDraft(source, 'csv');
  assert.equal(draft.rows[1][2], '=B2*2');
  assert.equal(serializeDelimited(draft.rows, ','), source);
});

test('serializa TSV con quoting y conserva tabuladores, comillas y saltos al volver a parsear', () => {
  const rows = [['con\ttabulador', 'dice "hola"'], ['línea 1\nlínea 2', 'normal']];
  const serialized = serializeDelimited(rows, '\t');
  assert.deepEqual(parseDelimited(serialized, '\t'), rows);
});

test('el envío queda marcado sin cambios y se reactiva cuando cambia el borrador', () => {
  let draft = createSpreadsheetDraft(source, 'csv');
  const sentMessage = spreadsheetReviewMessage(draft, { channelId: 'canal-7', title: 'Presupuesto' });
  assert.equal(isSpreadsheetReviewSent(sentMessage, sentMessage), true, 'el botón debe quedar deshabilitado tras enviar el mismo borrador');
  draft = editCell(draft, 1, 1, '12');
  const changedMessage = spreadsheetReviewMessage(draft, { channelId: 'canal-7', title: 'Presupuesto' });
  assert.equal(isSpreadsheetReviewSent(sentMessage, changedMessage), false, 'editar una celda debe habilitar un nuevo envío');
});

test('edita celdas y ancla comentarios a una celda o rango', () => {
  let draft = createSpreadsheetDraft(source, 'csv');
  draft = editCell(draft, 1, 1, '12');
  draft = addSheetComment(draft, 'C2', '¿Confirmar el cálculo?');
  draft = addSheetComment(draft, 'A1:B2', 'Revisar encabezados y coste');
  assert.equal(draft.rows[1][1], '12');
  assert.equal(draft.rows[1][2], '=B2*2');
  assert.deepEqual(draft.comments.map((item) => [item.range, item.note]), [
    ['C2', '¿Confirmar el cálculo?'], ['A1:B2', 'Revisar encabezados y coste'],
  ]);
  assert.equal(addSheetComment(draft, 'ZZ0', 'No válido'), draft);
});

test('el label accesible queda contenido en el scroll horizontal de la tabla', () => {
  assert.match(component, /<div class="grid-wrap"[^\n]*>\s*<table[\s\S]*?<label class="sr-only"/,
    'las etiquetas accesibles de celdas pertenecen al contenedor desplazable');
  assert.match(component, /\.grid-wrap\s*\{[^}]*position:\s*relative;[^}]*max-width:\s*100%;[^}]*overflow:\s*auto;/,
    'el scroll container limita la posición absoluta de la etiqueta al ancho disponible');
  assert.match(component, /\.sr-only\s*\{[^}]*position:\s*absolute;[^}]*clip:\s*rect\(0, 0, 0, 0\);/,
    'la etiqueta permanece accesible y no se pinta fuera de la cuadrícula');
});

test('envía un único mensaje al canal; el doble clic y el reintento conservan la idempotencia', async () => {
  const calls: { channel: string; text: string; attachments: string[]; mode: string; clientId: string }[] = [];
  const results: { resolve: (value: string) => void; reject: (error: Error) => void }[] = [];
  const send = (channel: string, text: string, attachments: string[], mode: 'queue', opts: { clientId: string }) => {
    calls.push({ channel, text, attachments, mode, clientId: opts.clientId });
    return new Promise<string>((resolve, reject) => results.push({ resolve, reject }));
  };
  let ids = 0;
  const sender = createSpreadsheetSender(send, () => `client-${++ids}`);
  let draft = createSpreadsheetDraft(source, 'csv');
  draft = editCell(draft, 1, 1, '12');
  draft = addSheetComment(draft, 'C2', 'Revisar fórmula');
  const message = spreadsheetReviewMessage(draft, { channelId: 'canal-7', title: 'Presupuesto' });
  assert.match(message, /- Canal: canal-7/);
  assert.match(message, /=B2\*2/);
  assert.match(message, /C2: Revisar fórmula/);

  const first = sender.send('canal-7', message);
  const duplicate = sender.send('canal-7', message);
  assert.equal(calls.length, 1);
  results[0].resolve('queued');
  assert.deepEqual(await first, { ok: true, accepted: 'queued' });
  assert.deepEqual(await duplicate, { ok: true, accepted: 'queued' });
  assert.deepEqual(calls[0], { channel: 'canal-7', text: message, attachments: [], mode: 'queue', clientId: 'client-1' });

  const retryMessage = `${message}\nCambio pendiente`;
  const failed = sender.send('canal-7', retryMessage);
  results[1].reject(new Error('desconectado'));
  assert.equal((await failed).ok, false);
  const retried = sender.send('canal-7', retryMessage);
  assert.equal(calls.length, 3);
  assert.equal(calls[1].clientId, calls[2].clientId, 'el reintento conserva el mismo idempotency key');
  results[2].resolve('queued');
  assert.deepEqual(await retried, { ok: true, accepted: 'queued' });
});
test('el historial local restaura una revisión como estado nuevo y conserva los estados posteriores', () => {
  const original = createSpreadsheetDraft('nombre,valor\nA,1', 'csv');
  const edited = editCell(original, 1, 1, '2');
  const restored = restoreSpreadsheetRevision(edited, edited.revisions[0].id);

  assert.equal(edited.rows[1][1], '2');
  assert.equal(restored.rows[1][1], '1');
  assert.equal(restored.revisions.length, 2);
  assert.equal(restored.revisions[1].rows[1][1], '2');
});

test('limita a 20 revisiones tanto al editar como al restaurar', () => {
  let draft = createSpreadsheetDraft(Array.from({ length: SPREADSHEET_HISTORY_LIMIT + 2 }, () => '0').join('\n'), 'csv');
  for (let index = 1; index <= SPREADSHEET_HISTORY_LIMIT + 2; index += 1) draft = editCell(draft, index - 1, 0, String(index));
  assert.equal(draft.revisions.length, SPREADSHEET_HISTORY_LIMIT);

  const restored = restoreSpreadsheetRevision(draft, draft.revisions[0].id);
  assert.equal(restored.revisions.length, SPREADSHEET_HISTORY_LIMIT);
  assert.equal(restored.rows[2][0], '0');
  assert.equal(restored.revisions.at(-1)?.label, 'Estado anterior a la restauración');
});

test('si falla el guardado completo, conserva borrador y comentarios sin revisiones', () => {
  const draft = addSheetComment(editCell(createSpreadsheetDraft(source, 'csv'), 1, 1, '12'), 'B2', 'Revisar');
  const kept = new Map<string, string>();
  // Cabe la hoja con su comentario, pero no el historial.
  const storage = {
    length: 0, key: () => null,
    getItem: (key: string) => kept.get(key) ?? null,
    removeItem: (key: string) => { kept.delete(key); },
    setItem: (key: string, value: string) => {
      if (key === 'hoja') throw new Error('cuota llena');
      kept.set(key, value);
    },
  };
  assert.equal(draftStorage(() => storage, 'hoja', spreadsheetDraftShape).save(draft).state, 'partial');
  const saved = JSON.parse(draftStorage(() => storage, 'hoja', spreadsheetDraftShape).read()!);
  assert.equal(saved.rows[1][1], '12');
  assert.equal(saved.comments[0].note, 'Revisar');
  assert.deepEqual(saved.revisions, []);
});

test('valida revisiones persistidas y avanza el siguiente id sobre el máximo válido', () => {
  const valid = { id: 8, label: 'Válida', rows: [['a', '1']] };
  const result = sanitizeSpreadsheetRevisions([
    valid,
    { id: '9', label: 'Id incorrecto', rows: [['b']] },
    { id: 10, label: 10, rows: [['c']] },
    { id: 11, label: 'Celda no textual', rows: [['d', 1]] },
  ], 2);

  assert.deepEqual(result.revisions, [valid]);
  assert.equal(result.nextRevisionId, 9);
});

test('un borrador de otra versión de la hoja se recupera con su tabla y se distingue si tiene cambios', () => {
  const untouched = createSpreadsheetDraft(source, 'csv');
  assert.equal(hasOwnSheetWork(untouched), false);
  const edited = { ...editCell(untouched, 1, 1, '12'), pageVersion: 3 };
  const back = restoreSpreadsheetDraft(JSON.stringify(edited));
  assert.deepEqual(back, edited);
  assert.equal(hasOwnSheetWork(back!), true);
  for (const raw of [null, '{roto', '{}', JSON.stringify({ ...edited, rows: 'x' })]) assert.equal(restoreSpreadsheetDraft(raw), null);
});
