/** Editor local para hojas CSV/TSV incluidas en una página Markdown. */
import { serializeStoredZip } from './zip-store.ts';
import { countInvalidXml10Characters, escapeXml10 } from './xml-text.ts';
export interface SheetComment {
  id: number;
  range: string;
  quote: string;
  note: string;
}

export interface SpreadsheetDraft {
  source: string;
  delimiter: ',' | '\t';
  rows: string[][];
  comments: SheetComment[];
  nextId: number;
}

const SHEET_BLOCK = /```(csv|tsv)\s*\r?\n([\s\S]*?)\r?\n```/i;

export function extractSpreadsheet(markdown: string): { format: 'csv' | 'tsv'; source: string } | null {
  const match = SHEET_BLOCK.exec(markdown);
  return match ? { format: match[1].toLowerCase() as 'csv' | 'tsv', source: match[2] } : null;
}

export function parseDelimited(source: string, delimiter: ',' | '\t'): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let quoted = false;
  for (let i = 0; i < source.length; i += 1) {
    const char = source[i];
    if (quoted) {
      if (char === '"' && source[i + 1] === '"') { cell += '"'; i += 1; }
      else if (char === '"') quoted = false;
      else cell += char;
    } else if (char === '"' && cell === '') quoted = true;
    else if (char === delimiter) { row.push(cell); cell = ''; }
    else if (char === '\n') { row.push(cell.replace(/\r$/, '')); rows.push(row); row = []; cell = ''; }
    else cell += char;
  }
  if (cell || row.length || source.endsWith(delimiter)) { row.push(cell.replace(/\r$/, '')); rows.push(row); }
  const width = Math.max(0, ...rows.map((item) => item.length));
  return rows.map((item) => [...item, ...Array(Math.max(0, width - item.length)).fill('')]);
}

export function serializeDelimited(rows: string[][], delimiter: ',' | '\t'): string {
  return rows.map((row) => row.map((value) => {
    const text = value ?? '';
    return /[",\t\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
  }).join(delimiter)).join('\n');
}

/** Cuenta celdas cuyo valor puede emitirse como fórmula. */
export function formulaCellCount(rows: string[][]): number {
  return rows.flat().filter((value) => value.startsWith('=') && value.length > 1).length;
}

/** Cuenta caracteres que XML 1.0 no permite en valores de texto o fórmula. */
export function xmlInvalidCharacterCount(rows: string[][]): number {
  return rows.flat().reduce((count, value) => count + countInvalidXml10Characters(value), 0);
}

/** XLSX mínimo; por defecto todo se trata como texto. */
export function serializeXlsx(rows: string[][], options: { saveFormulas?: boolean } = {}): Uint8Array {
  const xml = escapeXml10;
  const columnName = (index: number) => {
    let name = '';
    for (let value = index + 1; value; value = Math.floor((value - 1) / 26)) name = String.fromCharCode(65 + (value - 1) % 26) + name;
    return name;
  };
  const sheet = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>${rows.map((row, r) => `<row r="${r + 1}">${row.map((value, c) => {
    const ref = `${columnName(c)}${r + 1}`;
    return options.saveFormulas && value.startsWith('=') && value.length > 1
      ? `<c r="${ref}"><f>${xml(value.slice(1))}</f></c>`
      : `<c r="${ref}" t="inlineStr"><is><t xml:space="preserve">${xml(value)}</t></is></c>`;
  }).join('')}</row>`).join('')}</sheetData></worksheet>`;
  const files: [string, string][] = [
    ['[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>'],
    ['_rels/.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>'],
    ['xl/workbook.xml', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Hoja1" sheetId="1" r:id="rId1"/></sheets></workbook>'],
    ['xl/_rels/workbook.xml.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>'],
    ['xl/worksheets/sheet1.xml', sheet],
  ];
  return serializeStoredZip(files);
}

export function createSpreadsheetDraft(source: string, format: 'csv' | 'tsv'): SpreadsheetDraft {
  const delimiter = format === 'tsv' ? '\t' : ',';
  return { source, delimiter, rows: parseDelimited(source, delimiter), comments: [], nextId: 1 };
}

export function editCell(draft: SpreadsheetDraft, row: number, column: number, value: string): SpreadsheetDraft {
  if (row < 0 || column < 0 || row >= draft.rows.length || column >= (draft.rows[row]?.length ?? 0)) return draft;
  if (draft.rows[row][column] === value) return draft;
  const rows = draft.rows.map((items) => [...items]);
  rows[row][column] = value;
  return { ...draft, rows };
}

export function addSheetComment(draft: SpreadsheetDraft, range: string, note: string): SpreadsheetDraft {
  const normalized = range.trim().toUpperCase().replace(/\s/g, '');
  const match = /^([A-Z]+[1-9]\d*)(?::([A-Z]+[1-9]\d*))?$/.exec(normalized);
  const text = note.trim();
  if (!match || !text || !draft.rows.length) return draft;
  const quote = match[2] ? `${match[1]}:${match[2]}` : match[1];
  return { ...draft, comments: [...draft.comments, { id: draft.nextId, range: quote, quote, note: text }], nextId: draft.nextId + 1 };
}

export function spreadsheetReviewMessage(draft: SpreadsheetDraft, context: { channelId: string; title: string }): string {
  const contents = serializeDelimited(draft.rows, draft.delimiter);
  const fence = draft.delimiter === '\t' ? 'tsv' : 'csv';
  const comments = draft.comments.length ? draft.comments.map((item, i) => `${i + 1}. ${item.range}: ${item.note}`).join('\n') : 'Sin comentarios.';
  return [
    `Revisión de hoja de cálculo: «${context.title}»`, '', `- Canal: ${context.channelId}`,
    '- Borrador local; no se ha guardado ni publicado el documento.',
    '- Devuelve una hoja completa en un bloque CSV o TSV, según el formato recibido.', '',
    '## Hoja revisada', '', `\`\`\`${fence}`, contents, '\`\`\`', '',
    `## Comentarios (${draft.comments.length})`, '', comments, '',
  ].join('\n');
}

export function isSpreadsheetReviewSent(sentMessage: string, currentMessage: string): boolean {
  return sentMessage !== '' && sentMessage === currentMessage;
}

export function createSpreadsheetSender<T>(send: (channel: string, text: string, attachments: string[], mode: 'queue', opts: { clientId: string }) => Promise<T>, newId: () => string) {
  let pending: Promise<{ ok: true; accepted: T } | { ok: false; error: string }> | null = null;
  let retry: { channel: string; text: string; id: string } | null = null;
  return {
    send(channel: string, text: string) {
      if (pending) return pending;
      const id = retry?.channel === channel && retry.text === text ? retry.id : newId();
      retry = { channel, text, id };
      pending = send(channel, text, [], 'queue', { clientId: id })
        .then((accepted) => { retry = null; return { ok: true as const, accepted }; })
        .catch((error: unknown) => ({ ok: false as const, error: `No se ha podido enviar la revisión: ${String(error)}. Puedes reintentarlo sin duplicarla.` }))
        .finally(() => { pending = null; });
      return pending;
    },
  };
}
