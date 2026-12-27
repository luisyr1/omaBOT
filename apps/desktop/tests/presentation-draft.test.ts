import assert from 'node:assert/strict';
import { posix } from 'node:path';
import test from 'node:test';
import { addSlideComment, canSendPresentationReview, createPresentationDraft, createPresentationSender, editSlideText, isCommentStale, presentationReviewPayload, presentationStorageKey, reorderSlides, removeSlideComment, reanchorSlideComment, restorePresentationDraft, stalePresentationComments } from '../src/lib/presentation-draft.ts';
import { serializePptx } from '../src/lib/presentation-pptx.ts';

function readStoredZip(bytes: Uint8Array): Map<string, string> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); const decoder = new TextDecoder(); const entries = new Map<string, string>(); const local = new Map<string, { crc: number; size: number; offset: number }>();
  const crc32 = (data: Uint8Array) => {
    let crc = 0xffffffff;
    for (const byte of data) { crc ^= byte; for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0); }
    return (crc ^ 0xffffffff) >>> 0;
  };
  const endAt = bytes.length - 22;
  assert.equal(view.getUint32(endAt, true), 0x06054b50, 'firma EOCD');
  const totalEntries = view.getUint16(endAt + 10, true); const centralSize = view.getUint32(endAt + 12, true); const centralOffset = view.getUint32(endAt + 16, true);
  assert.equal(view.getUint16(endAt + 20, true), 0, 'sin comentario ZIP');
  let offset = 0;
  while (offset < centralOffset) {
    assert.equal(view.getUint32(offset, true), 0x04034b50, 'cabecera local');
    const method = view.getUint16(offset + 8, true); const checksum = view.getUint32(offset + 14, true); const size = view.getUint32(offset + 18, true);
    const nameLength = view.getUint16(offset + 26, true); const extraLength = view.getUint16(offset + 28, true); const nameAt = offset + 30;
    const name = decoder.decode(bytes.subarray(nameAt, nameAt + nameLength)); const dataAt = nameAt + nameLength + extraLength; const data = bytes.subarray(dataAt, dataAt + size);
    assert.equal(method, 0, `${name}: método ZIP almacenado`); assert.equal(view.getUint32(offset + 22, true), size, `${name}: tamaño local`); assert.equal(crc32(data), checksum, `${name}: CRC local`);
    entries.set(name, decoder.decode(data)); local.set(name, { crc: checksum, size, offset }); offset = dataAt + size;
  }
  assert.equal(offset, centralOffset, 'directorio central sigue los miembros');
  assert.equal(centralOffset + centralSize, endAt, 'tamaño del directorio central');
  let centralAt = centralOffset;
  for (let index = 0; index < totalEntries; index += 1) {
    assert.equal(view.getUint32(centralAt, true), 0x02014b50, 'entrada del directorio central');
    const checksum = view.getUint32(centralAt + 16, true); const size = view.getUint32(centralAt + 24, true);
    const nameLength = view.getUint16(centralAt + 28, true); const extraLength = view.getUint16(centralAt + 30, true); const commentLength = view.getUint16(centralAt + 32, true);
    const nameAt = centralAt + 46; const name = decoder.decode(bytes.subarray(nameAt, nameAt + nameLength)); const localEntry = local.get(name);
    assert.ok(localEntry, `${name}: entrada local correspondiente`); assert.equal(checksum, localEntry.crc, `${name}: CRC central`); assert.equal(size, localEntry.size, `${name}: tamaño central`);
    assert.equal(view.getUint32(centralAt + 42, true), localEntry.offset, `${name}: offset local`);
    assert.equal(view.getUint32(localEntry.offset + 14, true), checksum, `${name}: CRC central/local igual`);
    centralAt = nameAt + nameLength + extraLength + commentLength;
  }
  assert.equal(centralAt, endAt, 'cantidad de entradas central coincide con EOCD'); assert.equal(entries.size, totalEntries);
  return entries;
}

function storedZipEntry(bytes: Uint8Array, wanted: string): Uint8Array {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); const decoder = new TextDecoder();
  let offset = 0;
  while (view.getUint32(offset, true) === 0x04034b50) {
    const nameLength = view.getUint16(offset + 26, true); const extraLength = view.getUint16(offset + 28, true); const size = view.getUint32(offset + 18, true);
    const nameAt = offset + 30; const dataAt = nameAt + nameLength + extraLength;
    if (decoder.decode(bytes.subarray(nameAt, nameAt + nameLength)) === wanted) return bytes.subarray(dataAt, dataAt + size);
    offset = dataAt + size;
  }
  assert.fail(`no se encontró ${wanted}`);
}

function assertRelationshipsResolve(files: Map<string, string>): void {
  for (const [name, xml] of files) {
    if (!name.endsWith('.rels')) continue;
    const source = name === '_rels/.rels' ? '' : name.replace(/(^|\/)\_rels\//, '$1').replace(/\.rels$/, '');
    const base = source ? posix.dirname(source) : '.';
    for (const tag of xml.match(/<Relationship\b[^>]*\/>/g) ?? []) {
      const target = /\bTarget="([^"]+)"/.exec(tag)?.[1];
      assert.ok(target, `${name}: relación con Target`);
      assert.ok(files.has(posix.normalize(posix.join(base, target!))), `${name}: destino ${target} existe`);
    }
  }
  const contentTypes = files.get('[Content_Types].xml')!;
  for (const [, part] of contentTypes.matchAll(/<Override\s+PartName="\/([^"]+)"/g)) assert.ok(files.has(part), `parte declarada ${part} existe`);
}

function assertXmlWellFormed(xml: string, part: string): void {
  const tokens = xml.match(/<\?[^?]*\?>|<!--[\s\S]*?-->|<\/?[A-Za-z_][\w:.-]*(?:\s+[^<>]*?)?\s*\/?>|[^<]+/g) ?? [];
  assert.equal(tokens.join(''), xml, `${part}: sintaxis XML completa`);
  const stack: string[] = [];
  for (const token of tokens) {
    if (!token.startsWith('<') || token.startsWith('<?') || token.startsWith('<!--')) {
      assert.doesNotMatch(token, /&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[\da-fA-F]+);)/, `${part}: entidad XML válida`);
      continue;
    }
    const closing = /^<\/([^\s>]+)>$/.exec(token);
    if (closing) { assert.equal(stack.pop(), closing[1], `${part}: cierre de ${closing[1]}`); continue; }
    const opening = /^<([^\s/>]+)([\s\S]*?)\s*(\/?)>$/.exec(token);
    assert.ok(opening, `${part}: etiqueta válida ${token}`);
    const [, name, rawAttributes, selfClosing] = opening!;
    let remaining = rawAttributes;
    const attributes = /\s+([A-Za-z_:][\w:.-]*)="([^"<]*)"/g;
    for (const match of remaining.matchAll(attributes)) {
      remaining = remaining.replace(match[0], '');
      assert.doesNotMatch(match[2], /&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[\da-fA-F]+);)/, `${part}: entidad en atributo`);
    }
    assert.equal(remaining.trim(), '', `${part}: atributos entrecomillados en <${name}>`);
    if (!selfClosing) stack.push(name);
  }
  assert.deepEqual(stack, [], `${part}: todas las etiquetas se cierran`);
}

test('genera PPTX 16:9 con cinco diapositivas y notas, con texto editable y escapado', () => {
  const draft = createPresentationDraft();
  draft.slides[0].title = 'Resultados: campaña ñ';
  draft.slides[0].elements[0].text = 'Alcance & respuestas <ficticias>';
  draft.slides[0].notes = 'Fuente ficticia; periodo abril–junio.';
  const bytes = serializePptx(draft);
  assert.equal(new DataView(bytes.buffer, bytes.byteOffset).getUint32(0, true), 0x04034b50);
  const files = readStoredZip(bytes);
  assert.ok(files.has('[Content_Types].xml'));
  assert.match(files.get('ppt/presentation.xml')!, /cx="12192000" cy="6858000"/);
  assert.equal(draft.slides.filter((_, i) => files.has(`ppt/slides/slide${i + 1}.xml`)).length, 5);
  assert.match(files.get('ppt/slides/slide1.xml')!, /Resultados: campaña ñ/);
  assert.match(files.get('ppt/slides/slide1.xml')!, /Alcance &amp; respuestas &lt;ficticias&gt;/);
  assert.match(files.get('ppt/notesSlides/notesSlide1.xml')!, /Fuente ficticia; periodo abril–junio\./);
  assert.match(files.get('ppt/notesSlides/notesSlide1.xml')!, /<p:ph type="body" idx="1"\/>/);
});

test('elimina caracteres no permitidos por XML 1.0 de títulos, texto y notas', () => {
  const draft = createPresentationDraft();
  draft.slides[0].title = 'Título\uFFFE válido';
  draft.slides[0].elements[0].text = 'Texto\uFFFF válido';
  draft.slides[0].notes = 'Nota\uFFFE y\uFFFF válida';
  const files = readStoredZip(serializePptx(draft));
  for (const name of ['ppt/slides/slide1.xml', 'ppt/notesSlides/notesSlide1.xml']) {
    assert.doesNotMatch(files.get(name)!, /[\uFFFE\uFFFF]/);
  }
  assert.match(files.get('ppt/slides/slide1.xml')!, /Título válido/);
  assert.match(files.get('ppt/slides/slide1.xml')!, /Texto válido/);
  assert.match(files.get('ppt/notesSlides/notesSlide1.xml')!, /Nota y válida/);
});

test('el ZIP PPTX tiene CRC/directorio coherentes y relaciones OOXML a partes XML válidas', () => {
  const bytes = serializePptx(createPresentationDraft());
  const files = readStoredZip(bytes);
  assertRelationshipsResolve(files);
  const xmlFiles = [...files].filter(([name]) => name.endsWith('.xml') || name.endsWith('.rels'));
  assert.ok(xmlFiles.length > 0);
  for (const [name, xml] of xmlFiles) assertXmlWellFormed(xml, name);
  const chart = files.get('ppt/charts/chart1.xml')!;
  assert.match(chart, /Tasas de campaña · muestra sintética #917/);
  assert.match(chart, /Tasa \(%\)/);
  assert.match(chart, /'Datos'!\$A\$2:\$A\$3/);
  assert.match(chart, /'Datos'!\$B\$2:\$B\$3/);
  // Sin un color propio, LibreOffice deja las barras sin pintar.
  assert.match(chart, /<\/c:tx><c:spPr><a:solidFill><a:srgbClr val="[0-9A-F]{6}"\/><\/a:solidFill><\/c:spPr>/);
  assert.match(chart, /<c:v>CTR \(clics \/ impresiones\)<\/c:v>[\s\S]*<c:v>4<\/c:v>[\s\S]*<c:v>10<\/c:v>/);
  assert.match(files.get('ppt/slides/slide2.xml')!, /<p:graphicFrame>/);
  assert.match(files.get('ppt/slides/_rels/slide2.xml.rels')!, /Target="\.\.\/charts\/chart1.xml"/);
  assert.match(files.get('ppt/notesSlides/notesSlide2.xml')!, /CSV sintético #917, fila 2/);
  assert.match(files.get('ppt/notesSlides/notesSlide2.xml')!, /1\.000 impresiones, 40 clics, 4 conversiones/);
  assert.match(files.get('ppt/notesSlides/notesSlide2.xml')!, /CTR = clics ÷ impresiones × 100 = 4 %/);
  const workbook = readStoredZip(storedZipEntry(bytes, 'ppt/embeddings/workbook.xlsx'));
  assertRelationshipsResolve(workbook);
  for (const [name, xml] of workbook) if (name.endsWith('.xml') || name.endsWith('.rels')) assertXmlWellFormed(xml, `workbook/${name}`);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<f>C2/D2*100</f><v>4</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<f>C3/D3*100</f><v>10</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<v>1000</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<v>40</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<v>4</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<v>80</v>'), true);
  assert.equal(workbook.get('xl/worksheets/sheet1.xml')?.includes('<v>240</v>'), true);
});

test('el ejemplo #917 vincula cada tasa con cifras, unidad, fuente y periodo en gráfico, hoja y notas', () => {
  const draft = createPresentationDraft();
  const bytes = serializePptx(draft);
  const files = readStoredZip(bytes);
  const chart = files.get('ppt/charts/chart1.xml')!;
  const slide = files.get('ppt/slides/slide2.xml')!;
  const notes = files.get('ppt/notesSlides/notesSlide2.xml')!;
  const chartRelationships = files.get('ppt/charts/_rels/chart1.xml.rels')!;
  const externalDataId = /<c:externalData r:id="([^"]+)"/.exec(chart)?.[1];
  assert.ok(externalDataId, 'el gráfico declara la relación al libro');
  const workbookRelationship = chartRelationships.match(new RegExp(`<Relationship Id="${externalDataId}" Type="[^"]*/package" Target="([^"]+)"\\/>`));
  assert.ok(workbookRelationship, 'la relación del gráfico resuelve c:externalData como paquete');
  const workbookPath = posix.normalize(posix.join(posix.dirname('ppt/charts/chart1.xml'), workbookRelationship[1]!));
  assert.equal(workbookPath, 'ppt/embeddings/workbook.xlsx');
  const workbook = readStoredZip(storedZipEntry(bytes, workbookPath));
  const workbookXml = workbook.get('xl/workbook.xml')!;
  const sheetId = /<sheet name="Datos"[^>]*r:id="([^"]+)"/.exec(workbookXml)?.[1];
  assert.ok(sheetId, 'el libro declara la hoja Datos');
  const workbookRelationships = workbook.get('xl/_rels/workbook.xml.rels')!;
  const sheetRelationship = workbookRelationships.match(new RegExp(`<Relationship Id="${sheetId}" Type="[^"]*/worksheet" Target="([^"]+)"\\/>`));
  assert.ok(sheetRelationship, 'la relación de Datos resuelve a una hoja');
  const sheetPath = posix.normalize(posix.join(posix.dirname('xl/workbook.xml'), sheetRelationship[1]!));
  assert.equal(sheetPath, 'xl/worksheets/sheet1.xml');
  const sheet = workbook.get(sheetPath)!;
  const source = 'CSV sintético #917, fila 2; campaña de muestra; periodo abril de 2026';

  assert.match(chart, /<c:v>Tasa \(%\)<\/c:v>/);
  assert.match(chart, /'Datos'!\$A\$2:\$A\$3/);
  assert.match(chart, /'Datos'!\$B\$2:\$B\$3/);
  const cachePoints = (tag: 'strCache' | 'numCache') => {
    const body = new RegExp(`<c:${tag}>([\\s\\S]*?)<\\/c:${tag}>`).exec(chart)?.[1];
    assert.ok(body, `el gráfico incluye c:${tag}`);
    return new Map([...body.matchAll(/<c:pt idx="(\d+)"><c:v>(.*?)<\/c:v><\/c:pt>/g)].map(([, index, value]) => [index, value]));
  };
  const labels = cachePoints('strCache');
  const values = cachePoints('numCache');
  assert.deepEqual([...labels], [['0', 'CTR (clics / impresiones)'], ['1', 'Conversión por clic (conversiones / clics)']]);
  assert.deepEqual([...values], [['0', '4'], ['1', '10']]);
  assert.deepEqual([...labels].map(([index, label]) => [label, values.get(index)]), [
    ['CTR (clics / impresiones)', '4'],
    ['Conversión por clic (conversiones / clics)', '10'],
  ]);
  assert.match(slide, /CTR: 4 % · Conversión por clic: 10 %/);
  assert.match(slide, /Gasto: 80 EUR · Ingresos: 240 EUR/);

  assert.match(sheet, /<c r="B1"[^>]*>.*?<t>Tasa \(%\)<\/t>/);
  assert.match(sheet, /<c r="H1"[^>]*>.*?<t>Gasto \(EUR\)<\/t>/);
  assert.match(sheet, /<c r="I1"[^>]*>.*?<t>Ingresos \(EUR\)<\/t>/);
  const rows = new Map([...sheet.matchAll(/<row r="(\d+)">([\s\S]*?)<\/row>/g)].map(([, row, body]) => [row, body]));
  assert.match(rows.get('2')!, /<c r="A2"[^>]*>.*?<t>CTR \(clics \/ impresiones\)<\/t>/);
  assert.match(rows.get('2')!, /<c r="B2"><f>C2\/D2\*100<\/f><v>4<\/v>/);
  assert.match(rows.get('2')!, /<c r="C2"><v>40<\/v>/);
  assert.match(rows.get('2')!, /<c r="D2"><v>1000<\/v>/);
  assert.match(rows.get('3')!, /<c r="A3"[^>]*>.*?<t>Conversión por clic \(conversiones \/ clics\)<\/t>/);
  assert.match(rows.get('3')!, /<c r="B3"><f>C3\/D3\*100<\/f><v>10<\/v>/);
  assert.match(rows.get('3')!, /<c r="C3"><v>4<\/v>/);
  assert.match(rows.get('3')!, /<c r="D3"><v>40<\/v>/);
  for (const [row, values] of [['2', [1000, 40, 4, 80, 240]], ['3', [1000, 40, 4, 80, 240]]] as const) {
    for (const [column, value] of ['E', 'F', 'G', 'H', 'I'].map((column, index) => [column, values[index]] as const)) {
      assert.match(rows.get(row)!, new RegExp(`<c r="${column}${row}"><v>${value}<\\/v>`));
    }
    assert.ok(rows.get(row)!.includes(`<c r="J${row}" t="inlineStr"><is><t>${source}</t></is></c>`));
  }

  assert.match(notes, /1\.000 impresiones, 40 clics, 4 conversiones, 80 EUR de gasto y 240 EUR de ingresos/);
  assert.match(notes, /CTR = clics ÷ impresiones × 100 = 4 %/);
  assert.match(notes, /Conversión por clic = conversiones ÷ clics × 100 = 10 %/);
  assert.ok(notes.includes(source));
  assert.match(notes, /Hipótesis: todas las conversiones se atribuyen a esta campaña/);
});

test('comentarios siguen IDs y texto citado, quedan obsoletos al editar y sobreviven al reordenar', () => {
  const draft = createPresentationDraft();
  const commented = addSlideComment(draft, 'slide-results', 'reach', '¿Cuál es la fuente?');
  assert.equal(commented.comments[0].quote, 'CTR: 4 % · Conversión por clic: 10 %');
  const edited = editSlideText(commented, 'slide-results', 'reach', 'CTR: 5 % · Conversión por clic: 10 %');
  assert.equal(isCommentStale(edited, edited.comments[0]), true);
  const reordered = reorderSlides(edited);
  assert.equal(reordered.comments[0].slideId, 'slide-results');
  assert.equal(isCommentStale(reordered, reordered.comments[0]), true);
  assert.deepEqual(stalePresentationComments(reordered), [reordered.comments[0]]);
  assert.equal(canSendPresentationReview(reordered), false);
  const freshReordered = reorderSlides(commented);
  assert.deepEqual(stalePresentationComments(freshReordered), []);
  assert.equal(canSendPresentationReview(freshReordered), true);
  assert.equal(freshReordered.comments[0].slideId, 'slide-results', 'reordenar no reasigna el anclaje');
});

test('comentarios obsoletos se re-anclan explícitamente o se eliminan antes de habilitar envío', () => {
  const original = addSlideComment(createPresentationDraft(), 'slide-results', 'reach', 'Revisar el cambio');
  const stale = editSlideText(original, 'slide-results', 'reach', 'CTR: 5 % · Conversión por clic: 10 %');
  const comment = stale.comments[0];
  assert.equal(canSendPresentationReview(stale), false);

  const invalidTarget = reanchorSlideComment(stale, comment.id, 'slide-results', 'missing-element');
  assert.equal(invalidTarget, stale, 'un destino inexistente no reasigna el comentario');
  const reanchored = reanchorSlideComment(stale, comment.id, 'slide-results', 'reach');
  assert.equal(reanchored.comments[0].quote, 'CTR: 5 % · Conversión por clic: 10 %');
  assert.equal(reanchored.comments[0].slideId, 'slide-results');
  assert.equal(reanchored.comments[0].elementId, 'reach');
  assert.equal(canSendPresentationReview(reanchored), true);

  const removed = removeSlideComment(stale, comment.id);
  assert.deepEqual(removed.comments, []);
  assert.equal(canSendPresentationReview(removed), true);
});

test('eliminar y añadir comentarios no reutiliza un ID que siga ocupado', () => {
  const first = addSlideComment(createPresentationDraft(), 'slide-results', 'reach', 'Primer comentario');
  const second = addSlideComment(first, 'slide-results', 'response', 'Segundo comentario');
  const afterRemoval = removeSlideComment(second, 'comment-1');
  const withThird = addSlideComment(afterRemoval, 'slide-results', 'reach', 'Tercer comentario');
  assert.deepEqual(withThird.comments.map(comment => comment.id), ['comment-2', 'comment-3']);
  assert.equal(new Set(withThird.comments.map(comment => comment.id)).size, withThird.comments.length);

  const reanchored = reanchorSlideComment(withThird, 'comment-3', 'slide-results', 'response');
  assert.deepEqual(reanchored.comments.find(comment => comment.id === 'comment-2'), withThird.comments[0], 're-anclar no modifica el comentario vecino');
  const afterThirdRemoval = removeSlideComment(reanchored, 'comment-3');
  assert.deepEqual(afterThirdRemoval.comments, [withThird.comments[0]], 'eliminar por ID conserva el otro comentario');
});

test('payload único y reintento conserva ID idempotente; destino indisponible no duplica', async () => {
  const draft = addSlideComment(createPresentationDraft(), 'slide-intro', 'title', 'Revisar el título');
  const message = presentationReviewPayload(draft);
  assert.equal(message, presentationReviewPayload(draft));
  const sent: string[] = [];
  let unavailable = true;
  const sender = createPresentationSender(async (_channel, payload, id) => { if (unavailable) { unavailable = false; throw Error('sin destino'); } sent.push(`${id}:${payload}`); }, () => 'fake-id');
  assert.equal((await sender.send('chat-explicito', message)).ok, false);
  assert.equal((await sender.send('chat-explicito', message)).ok, true);
  assert.equal(sent.length, 1);
  assert.match(sent[0], /fake-id/);
  assert.equal(sent[0].includes('chat-explicito'), false);
});

test('el borrador y sus comentarios persisten localmente; un raw inválido vuelve al borrador inicial', () => {
  const commented = editSlideText(addSlideComment(createPresentationDraft(), 'slide-results', 'reach', 'Revisar la cifra'), 'slide-results', 'reach', 'CTR: 5 %');
  const restored = restorePresentationDraft(JSON.stringify(commented));
  assert.deepEqual(restored, commented);
  assert.equal(restored.comments.length, 1);
  assert.equal(isCommentStale(restored, restored.comments[0]), true);
  assert.deepEqual(restorePresentationDraft(null), createPresentationDraft());
  assert.deepEqual(restorePresentationDraft('{no es json'), createPresentationDraft());
  assert.deepEqual(restorePresentationDraft(JSON.stringify({ slides: 'roto' })), createPresentationDraft());
  const dropped = restorePresentationDraft(JSON.stringify({ ...commented, comments: [...commented.comments, { id: 'x', slideId: 3 }] }));
  assert.equal(dropped.comments.length, 1);
  // Formas anidadas malformadas: deben volver al borrador inicial y no romper la vista.
  const malformed = [
    { ...commented, slides: [{ ...commented.slides[0], elements: [null] }, ...commented.slides.slice(1)] },
    { ...commented, slides: [{ ...commented.slides[0], elements: [{ id: 'title' }] }, ...commented.slides.slice(1)] },
    { ...commented, chart: { ...commented.chart, points: null } },
    { ...commented, chart: { ...commented.chart, points: [{ label: 'CTR', value: '4', numerator: 40, denominator: 1000 }] } },
    { ...commented, chart: { ...commented.chart, report: null } },
    { ...commented, chart: { ...commented.chart, report: { ...commented.chart.report, clicks: 'muchos' } } },
    { ...commented, slides: [null, ...commented.slides.slice(1)] },
    { ...commented, slides: [{ ...commented.slides[0], elements: [{ id: 'title', text: 5 }] }, ...commented.slides.slice(1)] },
    { ...commented, chart: { ...commented.chart, points: [null] } },
    // Claves repetidas o vacías: el componente las usa en {#each}, así que vuelven al borrador inicial.
    { ...commented, slides: [commented.slides[0], { ...commented.slides[1], id: commented.slides[0].id }, ...commented.slides.slice(2)] },
    { ...commented, slides: [{ ...commented.slides[0], elements: [...commented.slides[0].elements, { ...commented.slides[0].elements[0] }] }, ...commented.slides.slice(1)] },
    { ...commented, slides: [{ ...commented.slides[0], id: '' }, ...commented.slides.slice(1)] },
    { ...commented, chart: { ...commented.chart, points: [commented.chart.points[0], { ...commented.chart.points[0], value: 9 }] } },
    { ...commented, chart: { ...commented.chart, points: [{ ...commented.chart.points[0], label: ' ' }] } },
  ];
  for (const value of malformed) assert.deepEqual(restorePresentationDraft(JSON.stringify(value)), createPresentationDraft());
  // Duplicados de IDs de diapositiva y de elemento: evitan claves Svelte repetidas y vuelven al borrador inicial.
  const repeatedSlide = { ...commented, slides: [commented.slides[0], { ...commented.slides[1], id: commented.slides[0].id }, ...commented.slides.slice(2)] };
  const repeatedElement = { ...commented, slides: [{ ...commented.slides[0], elements: [commented.slides[0].elements[0], { ...commented.slides[0].elements[1], id: commented.slides[0].elements[0].id }] }, ...commented.slides.slice(1)] };
  assert.deepEqual(restorePresentationDraft(JSON.stringify(repeatedSlide)), createPresentationDraft(), 'ID de diapositiva duplicado');
  assert.deepEqual(restorePresentationDraft(JSON.stringify(repeatedElement)), createPresentationDraft(), 'ID de elemento duplicado');
  // Un comentario repetido se descarta; el primero se conserva y los demás no se ven afectados.
  const twice = { ...commented, comments: [...commented.comments, { ...commented.comments[0], note: 'duplicado' }] };
  const deduped = restorePresentationDraft(JSON.stringify(twice));
  assert.equal(deduped.comments.length, 1);
  assert.equal(deduped.comments[0].note, commented.comments[0].note);
  assert.equal(presentationStorageKey('chat-1'), 'omabot.presentation-draft.chat-1');
});

test('el payload único ancla cada comentario a su diapositiva y elemento, una sola vez en el envío', async () => {
  const draft = addSlideComment(addSlideComment(createPresentationDraft(), 'slide-intro', 'title', 'Revisar el título'), 'slide-proposals', 'measure', 'Confirmar la frecuencia');
  const payload = presentationReviewPayload(draft);
  const parsed = JSON.parse(payload) as { comments: { slideId: string; elementId: string; stale: boolean }[] };
  assert.deepEqual(parsed.comments.map(({ slideId, elementId, stale }) => ({ slideId, elementId, stale })), [
    { slideId: 'slide-intro', elementId: 'title', stale: false },
    { slideId: 'slide-proposals', elementId: 'measure', stale: false },
  ]);
  const sent: { channel: string; message: string }[] = [];
  const sender = createPresentationSender(async (channel, message) => { sent.push({ channel, message }); }, () => 'id-unico');
  // Una sola acción explícita: un único envío al chat elegido, con los anclajes dentro.
  assert.equal((await sender.send('chat-actual', payload)).ok, true);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].channel, 'chat-actual');
  assert.equal(sent[0].message, payload);
  assert.equal(sent[0].message.split('"slideId": "slide-intro"').length - 1, 1);
  assert.equal(sent[0].message.split('"elementId": "measure"').length - 1, 1);
});

test('un reintento tras fallo reutiliza el clientId y el backend deja una sola revisión aceptada', async () => {
  const payload = presentationReviewPayload(addSlideComment(createPresentationDraft(), 'slide-intro', 'title', 'Revisar el título'));
  // Modelo del backend: acepta cada clientId una vez y descarta los repetidos.
  const accepted = new Map<string, string>();
  let failNext = true;
  const sender = createPresentationSender(async (_channel, message, clientId) => {
    if (failNext) { failNext = false; throw Error('red caída'); }
    if (!accepted.has(clientId)) accepted.set(clientId, message);
  }, () => 'cliente-1');
  assert.equal((await sender.send('chat-actual', payload)).ok, false);
  assert.equal((await sender.send('chat-actual', payload)).ok, true);
  assert.equal((await sender.send('chat-actual', payload)).ok, true);
  assert.equal(accepted.size, 1);
  assert.equal([...accepted.values()][0], payload);
});
