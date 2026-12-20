import assert from 'node:assert/strict';
import test from 'node:test';
import {
  addSheetComment, createSpreadsheetDraft, createSpreadsheetSender, editCell, extractSpreadsheet,
  formulaCellCount, isSpreadsheetReviewSent,
  parseDelimited, serializeDelimited, serializeXlsx, spreadsheetReviewMessage, xmlInvalidCharacterCount,
} from '../src/lib/spreadsheet-draft.ts';

const source = 'Concepto,Coste,Total\nServicio,10,=B2*2';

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
