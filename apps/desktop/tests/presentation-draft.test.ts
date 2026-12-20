import assert from 'node:assert/strict';
import { posix } from 'node:path';
import test from 'node:test';
import { addSlideComment, createPresentationDraft, createPresentationSender, editSlideText, isCommentStale, presentationReviewPayload, reorderSlides } from '../src/lib/presentation-draft.ts';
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

test('comentarios siguen IDs y texto citado, quedan obsoletos al editar y sobreviven al reordenar', () => {
  const draft = createPresentationDraft();
  const commented = addSlideComment(draft, 'slide-results', 'reach', '¿Cuál es la fuente?');
  assert.equal(commented.comments[0].quote, 'CTR: 4 % · Conversión por clic: 10 %');
  const edited = editSlideText(commented, 'slide-results', 'reach', 'CTR: 5 % · Conversión por clic: 10 %');
  assert.equal(isCommentStale(edited, edited.comments[0]), true);
  const reordered = reorderSlides(edited);
  assert.equal(reordered.comments[0].slideId, 'slide-results');
  assert.equal(isCommentStale(reordered, reordered.comments[0]), true);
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
