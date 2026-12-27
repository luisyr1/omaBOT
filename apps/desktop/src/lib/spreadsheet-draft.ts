/** Editor local para hojas CSV/TSV incluidas en una página Markdown. */
import { serializeStoredZip } from './zip-store.ts';
import type { DraftShape } from './draft-storage.ts';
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
  revisions: { id: number; rows: string[][]; label: string }[];
  nextRevisionId: number;
  /** Versión de la página de la que salió; falta en borradores anteriores. */
  pageVersion?: number;
}

export const SPREADSHEET_HISTORY_LIMIT = 20;

export function sanitizeSpreadsheetRevisions(value: unknown, nextRevisionId: unknown): Pick<SpreadsheetDraft, 'revisions' | 'nextRevisionId'> {
  const revisions = Array.isArray(value) ? value.filter((item): item is SpreadsheetDraft['revisions'][number] =>
    Number.isInteger(item?.id) && typeof item?.label === 'string'
      && Array.isArray(item?.rows) && item.rows.every((row: unknown) => Array.isArray(row) && row.every((cell: unknown) => typeof cell === 'string')))
    .slice(-SPREADSHEET_HISTORY_LIMIT) : [];
  const maxId = revisions.reduce((max, revision) => Math.max(max, revision.id), 0);
  const candidate = Number.isInteger(nextRevisionId) && (nextRevisionId as number) > 0 ? nextRevisionId as number : 1;
  return { revisions, nextRevisionId: Math.max(candidate, maxId + 1) };
}

/** El historial de una hoja guarda la tabla entera en cada paso: va aparte y se suelta si no cabe. */
export const spreadsheetDraftShape: DraftShape<SpreadsheetDraft> = {
  core: (draft) => ({ ...draft, revisions: [] }),
  join: (full, core) => ({ ...core, revisions: full.revisions, nextRevisionId: Math.max(full.nextRevisionId, core.nextRevisionId) }),
  heavy: (draft) => `${draft.nextRevisionId}:${draft.revisions.length}`,
  trim: (draft) => draft.revisions.length ? { ...draft, revisions: draft.revisions.slice(Math.ceil(draft.revisions.length / 2)) } : null,
  valid: (value) => isSpreadsheetDraft(value as Partial<SpreadsheetDraft>),
  base: (draft) => `${draft.delimiter}${draft.source}`,
  version: (draft) => draft.pageVersion ?? 0,
  same: (a, b) => JSON.stringify([a.rows, a.comments]) === JSON.stringify([b.rows, b.comments]),
  blank: (draft) => !hasOwnSheetWork(draft),
};

function isSpreadsheetDraft(value: Partial<SpreadsheetDraft> | null): value is SpreadsheetDraft {
  return !!value && typeof value.source === 'string' && (value.delimiter === ',' || value.delimiter === '\t')
    && Array.isArray(value.rows) && value.rows.every((row) => Array.isArray(row) && row.every((cell) => typeof cell === 'string'))
    && Array.isArray(value.comments) && value.comments.every((item) => typeof item?.range === 'string' && typeof item?.note === 'string');
}

/** Borrador guardado sobre cualquier versión de la hoja, o `null` si no es legible. */
export function restoreSpreadsheetDraft(raw: string | null): SpreadsheetDraft | null {
  try {
    const value = JSON.parse(raw ?? 'null') as Partial<SpreadsheetDraft> | null;
    if (!isSpreadsheetDraft(value)) return null;
    const initial = createSpreadsheetDraft(value.source, value.delimiter === '\t' ? 'tsv' : 'csv');
    return { ...initial, ...value, ...sanitizeSpreadsheetRevisions(value.revisions, value.nextRevisionId) } as SpreadsheetDraft;
  } catch { return null; }
}

/** Guarda en el historial de `keep` la tabla de `other`, sus revisiones y sus comentarios, para no perder ninguna. */
export function keepBothSheets(keep: SpreadsheetDraft, other: SpreadsheetDraft, label: string): SpreadsheetDraft {
  const comments = [...keep.comments];
  let nextId = keep.nextId;
  for (const item of other.comments) if (!comments.some(({ range, note }) => range === item.range && note === item.note)) comments.push({ ...item, id: nextId++ });
  const table = (item: { rows: string[][] }) => JSON.stringify(item.rows);
  const mine = new Set([keep, ...keep.revisions].map(table));
  let nextRevisionId = keep.nextRevisionId;
  const add = (item: { rows: string[][] }, name: string) => ({ id: nextRevisionId++, rows: item.rows.map((row) => [...row]), label: name });
  const extra = other.revisions.filter((item) => !mine.has(table(item))).map((item) => add(item, item.label));
  const last = table(keep) === table(other) ? [] : [add(other, label)];
  const revisions = [...extra, ...keep.revisions, ...last].slice(-SPREADSHEET_HISTORY_LIMIT);
  return { ...keep, comments, nextId, revisions, nextRevisionId };
}

/** ¿Tiene algo que la persona echaría de menos? Abrir la hoja sin tocar nada no cuenta. */
export function hasOwnSheetWork(draft: SpreadsheetDraft): boolean {
  return draft.comments.length > 0 || draft.revisions.length > 0
    || JSON.stringify(draft.rows) !== JSON.stringify(parseDelimited(draft.source, draft.delimiter));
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

/** Funciones de lista cerrada que «Guardar fórmulas» acepta por defecto. */
const NORMAL_FUNCTIONS = new Set(['SUM', 'AVERAGE', 'MIN', 'MAX', 'COUNT', 'COUNTA', 'ROUND', 'ABS', 'IF', 'IFERROR', 'AND', 'OR', 'NOT', 'SUMIF', 'COUNTIF', 'PRODUCT']);
/** Funciones que, en otro programa, piden o abren algo de fuera. */
const OUTSIDE_FUNCTIONS = new Set(['HYPERLINK', 'HIPERVINCULO', 'WEBSERVICE', 'SERVICIOWEB', 'IMAGE', 'IMAGEN', 'RTD', 'DDE', 'FILTERXML', 'IMPORTDATA', 'IMPORTXML', 'IMPORTRANGE', 'IMPORTHTML', 'IMPORTFEED']);

/** Por qué una fórmula (sin el «=») no es un cálculo normal, o nada si lo es. */
function unsafeFormulaReason(body: string): string | undefined {
  const plain = body.replace(/"(?:[^"]|"")*"/g, '""');
  const calls = [...plain.matchAll(/([A-Za-z_][A-Za-z0-9_.]*)\s*\(/g)].map((match) => match[1].toUpperCase());
  const outside = calls.find((name) => OUTSIDE_FUNCTIONS.has(name));
  if (outside) return `usa ${outside}, que puede pedir o abrir algo de fuera`;
  if (/\[|\\|:\/\//.test(plain)) return 'enlaza con otro fichero o con una dirección';
  if (plain.includes('|')) return 'usa «|», que no es un cálculo normal';
  if (plain.includes('!')) return 'hace referencia a otra hoja';
  const unknown = calls.find((name) => !NORMAL_FUNCTIONS.has(name));
  if (unknown) return `usa la función ${unknown}, que no está en la lista de cálculos normales`;
  if (plain.includes(';')) return 'usa «;» como separador; Excel espera comas dentro del archivo';
  if (/[^A-Za-z0-9\s$.,;:()+\-*/^&=<>%"_]/.test(plain)) return 'usa caracteres que no son de un cálculo normal';
  return formulaStructureReason(plain);
}

const BROKEN_FORMULA = 'no está bien escrita (revisa paréntesis, operadores o comas)';

/** Recorre los tokens: un operando donde toca, paréntesis cerrados y argumentos separados dentro de una función. */
function formulaStructureReason(plain: string): string | undefined {
  const stack: boolean[] = []; // true: paréntesis de una función
  let expectOperand = true;
  let justOpened = false;
  let pos = 0;
  while (pos < plain.length) {
    if (!plain.slice(pos).trim()) break;
    FORMULA_TOKEN.lastIndex = pos;
    const match = FORMULA_TOKEN.exec(plain);
    if (!match) return BROKEN_FORMULA;
    pos = FORMULA_TOKEN.lastIndex;
    const [, operand, name, open, number, operator, punct] = match;
    const wasJustOpened = justOpened;
    justOpened = false;
    if (operand !== undefined || number !== undefined) {
      if (!expectOperand) return BROKEN_FORMULA;
      expectOperand = false;
    } else if (name !== undefined) {
      if (!expectOperand) return BROKEN_FORMULA;
      if (open) { stack.push(true); expectOperand = true; justOpened = true; }
      else if (name.toUpperCase() === 'TRUE' || name.toUpperCase() === 'FALSE') expectOperand = false;
      else return `usa «${name}», que no es una celda de esta hoja`;
    } else if (operator !== undefined) {
      if (operator === '%') { if (expectOperand) return BROKEN_FORMULA; }
      else if (expectOperand) { if (operator !== '+' && operator !== '-') return BROKEN_FORMULA; }
      else expectOperand = true;
    } else if (punct === '(') {
      if (!expectOperand) return BROKEN_FORMULA;
      stack.push(false); expectOperand = true;
    } else if (punct === ')') {
      if (!stack.length || (expectOperand && !(wasJustOpened && stack[stack.length - 1]))) return BROKEN_FORMULA;
      stack.pop(); expectOperand = false;
    } else {
      // Coma solo entre argumentos de una función, después de un operando.
      if (!stack.length || stack[stack.length - 1] !== true || expectOperand) return BROKEN_FORMULA;
      expectOperand = true;
    }
  }
  return expectOperand || stack.length ? BROKEN_FORMULA : undefined;
}

const CELL_PART = String.raw`\$?[A-Za-z]{1,3}\$?[1-9]\d{0,6}`;
const FORMULA_TOKEN = new RegExp(String.raw`\s*(?:(""|${CELL_PART}(?::${CELL_PART})?(?![\w(.]))|([A-Za-z_][A-Za-z0-9_.]*)(\s*\()?|(\d+(?:\.\d+)?)|(<>|<=|>=|[-+*/^&=<>%])|([(),;]))`, 'y');

export interface FormulaSafety {
  /** Celdas que se escriben como fórmula si se guardan (mismo criterio que `formulaCellCount`). */
  count: number;
  unsafe: { cell: string; formula: string; reason: string }[];
}

/** Revisa cada fórmula de la hoja. El «=» suelto no es fórmula y no cuenta. */
export function formulaSafety(rows: string[][]): FormulaSafety {
  const unsafe: FormulaSafety['unsafe'] = [];
  let count = 0;
  rows.forEach((cells, row) => cells.forEach((value, column) => {
    if (!(value.startsWith('=') && value.length > 1)) return;
    count += 1;
    const reason = unsafeFormulaReason(value.slice(1));
    if (reason) unsafe.push({ cell: spreadsheetCellName(row, column), formula: value, reason });
  }));
  return { count, unsafe };
}

/** «Guardar fórmulas» viene marcada solo si hay fórmulas y todas son cálculos normales. */
export function defaultSaveFormulas(rows: string[][]): boolean {
  const safety = formulaSafety(rows);
  return safety.count > 0 && safety.unsafe.length === 0;
}

/** Si la persona ha cambiado la casilla, su elección manda sobre el valor por defecto. */
export function saveFormulasChoice(manual: boolean | undefined, rows: string[][]): boolean {
  return manual ?? defaultSaveFormulas(rows);
}

/**
 * Aviso breve tras descargar el XLSX. Usa solo el nombre pedido al navegador: la carpeta la decide el navegador.
 */
export function xlsxExportNotice(fileName: string, options: { omitted: number; formulaCells: number; saveFormulas: boolean }): string {
  const parts = [`Descargando «${fileName}». Suele quedar en tu carpeta de descargas.`];
  if (options.omitted) parts.push(`Se omitieron ${options.omitted} caracteres no permitidos por XML 1.0 al crear el XLSX.`);
  if (options.formulaCells) {
    const many = options.formulaCells !== 1;
    const n = options.formulaCells;
    parts.push(options.saveFormulas
      ? `${many ? `Las ${n} fórmulas se han guardado` : 'La fórmula se ha guardado'} para que Excel haga las cuentas.`
      : `${many ? `Las ${n} celdas con «=» se han guardado` : 'La celda con «=» se ha guardado'} como texto.`);
  }
  return parts.join(' ');
}

/** XLSX mínimo; por defecto todo se trata como texto. */
export function serializeXlsx(rows: string[][], options: { saveFormulas?: boolean; chartRange?: string } = {}): Uint8Array {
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
  const chart = options.chartRange ? chartParts(rows, options.chartRange) : null;
  const files: [string, string][] = [
    ['[Content_Types].xml', `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>${chart ? '<Override PartName="/xl/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>' : ''}</Types>`],
    ['_rels/.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>'],
    ['xl/workbook.xml', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Hoja1" sheetId="1" r:id="rId1"/></sheets></workbook>'],
    ['xl/_rels/workbook.xml.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>'],
    ['xl/worksheets/sheet1.xml', chart ? `${sheet.replace('</worksheet>', '<drawing r:id="rId1"/></worksheet>').replace('<worksheet ', '<worksheet xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" ')}` : sheet],
    ...(chart ? [['xl/worksheets/_rels/sheet1.xml.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>'], ['xl/drawings/drawing1.xml', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>12</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>18</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Gráfico local"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>'], ['xl/drawings/_rels/drawing1.xml.rels', '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/></Relationships>'], ['xl/charts/chart1.xml', chart]] as [string, string][] : []),
  ];
  return serializeStoredZip(files);
}

function chartParts(rows: string[][], range: string): string {
  const columnIndex = (name: string) => [...name].reduce((n, ch) => n * 26 + ch.charCodeAt(0) - 64, 0) - 1;
  const match = /^([A-Z]+)([1-9]\d*):([A-Z]+)([1-9]\d*)$/.exec(range.trim().toUpperCase());
  if (!match) throw new Error('El rango del gráfico debe tener formato A1:B3.');
  const [, left, topText, right, bottomText] = match;
  const firstCol = columnIndex(left); const lastCol = columnIndex(right);
  const firstRow = Number(topText); const lastRow = Number(bottomText);
  if (firstCol >= lastCol || firstRow >= lastRow || lastRow > rows.length || lastCol >= (rows[0]?.length ?? 0)) throw new Error('El rango del gráfico debe incluir categorías y datos dentro de la tabla.');
  const categories = `'Hoja1'!$${left}$${firstRow + 1}:$${left}$${lastRow}`;
  const series = Array.from({ length: lastCol - firstCol }, (_, offset) => {
    let c = firstCol + offset + 2; let letters = '';
    while (c) { letters = String.fromCharCode(65 + (c - 1) % 26) + letters; c = Math.floor((c - 1) / 26); }
    const values = rows.slice(firstRow, lastRow).map((row) => row[firstCol + offset + 1] ?? '');
    const decimalNumber = /^[+-]?(?:\d+(?:[.,]\d+)?|[.,]\d+)$/;
    const thousandsGroup = /^[+-]?\d+[.,]\d{3}$/;
    const points = values.flatMap((value, index) => {
      const trimmed = value.trim();
      if (!decimalNumber.test(trimmed) || thousandsGroup.test(trimmed)) return [];
      const numeric = Number(trimmed.replace(',', '.'));
      return Number.isFinite(numeric) ? [{ index, value: numeric, category: rows[firstRow + index]?.[firstCol] ?? '' }] : [];
    });
    if (!points.length) throw new Error('Cada serie del gráfico debe contener al menos un número decimal válido.');
    const valueCache = points.map(({ index, value }) => `<c:pt idx="${index}"><c:v>${value}</c:v></c:pt>`).join('');
    const categoryCache = points.map(({ index, category }) => `<c:pt idx="${index}"><c:v>${escapeXml10(category)}</c:v></c:pt>`).join('');
    return `<c:ser><c:idx val="${offset}"/><c:order val="${offset}"/><c:tx><c:strRef><c:f>'Hoja1'!$${letters}$${firstRow}</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>${escapeXml10(rows[firstRow - 1]?.[firstCol + offset + 1] ?? '')}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>${categories}</c:f><c:strCache><c:ptCount val="${points.length}"/>${categoryCache}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>'Hoja1'!$${letters}$${firstRow + 1}:$${letters}$${lastRow}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="${points.length}"/>${valueCache}</c:numCache></c:numRef></c:val></c:ser>`;
  }).join('');
  return `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>${series}<c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>`;
}

export function createSpreadsheetDraft(source: string, format: 'csv' | 'tsv'): SpreadsheetDraft {
  const delimiter = format === 'tsv' ? '\t' : ',';
  return { source, delimiter, rows: parseDelimited(source, delimiter), comments: [], nextId: 1, revisions: [], nextRevisionId: 1 };
}

export function restoreSpreadsheetRevision(draft: SpreadsheetDraft, revisionId: number): SpreadsheetDraft {
  const revision = draft.revisions.find((item) => item.id === revisionId);
  if (!revision) return draft;
  const revisions = [...draft.revisions, { id: draft.nextRevisionId, rows: draft.rows.map((row) => [...row]), label: 'Estado anterior a la restauración' }].slice(-SPREADSHEET_HISTORY_LIMIT);
  return { ...draft, rows: revision.rows.map((row) => [...row]), revisions, nextRevisionId: draft.nextRevisionId + 1 };
}

export function editCell(draft: SpreadsheetDraft, row: number, column: number, value: string): SpreadsheetDraft {
  if (row < 0 || column < 0 || row >= draft.rows.length || column >= (draft.rows[row]?.length ?? 0)) return draft;
  if (draft.rows[row][column] === value) return draft;
  const rows = draft.rows.map((items) => [...items]);
  rows[row][column] = value;
  const label = `Antes de editar ${spreadsheetCellName(row, column)}`;
  const revisions = draft.revisions.at(-1)?.label === label ? draft.revisions : [...draft.revisions, { id: draft.nextRevisionId, rows: draft.rows.map((items) => [...items]), label }].slice(-SPREADSHEET_HISTORY_LIMIT);
  return {
    ...draft,
    rows,
    revisions,
    nextRevisionId: revisions === draft.revisions ? draft.nextRevisionId : draft.nextRevisionId + 1,
  };
}

/** Lee el bloque solicitado o, para el pegado manual, la tabla completa sin bloque. */
export function readSpreadsheetProposal(text: string, delimiter: ',' | '\t', requireCodeBlock: boolean, expectedColumns: number, expectedRows: number): string[][] | null {
  const language = delimiter === '\t' ? 'tsv' : 'csv';
  const block = new RegExp(`\\x60\\x60\\x60${language}\\s*\\r?\\n([\\s\\S]*?)\\r?\\n\\x60\\x60\\x60`, 'i').exec(text);
  if (requireCodeBlock && !block) return null;
  const contents = block?.[1] ?? text;
  if (!contents.trim()) return null;
  const rows = parseDelimited(contents, delimiter);
  if (!block && (expectedColumns < 2 || (expectedRows >= 2 && rows.length < 2) || !contents.includes(delimiter) || rows[0]?.length !== expectedColumns)) return null;
  return rows.length && rows.some((row) => row.some((cell) => cell.trim())) ? rows : null;
}

export function spreadsheetCellName(row: number, column: number): string {
  let name = '';
  for (let value = column + 1; value; value = Math.floor((value - 1) / 26)) name = String.fromCharCode(65 + (value - 1) % 26) + name;
  return `${name}${row + 1}`;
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
