import assert from 'node:assert/strict';
import test from 'node:test';
import { alignRows, clearReviewedPaste, decideSheetChanges, realignChanges, realignComments, sheetChangeName, sheetChangeNotes, sheetChanges, sheetChangeState, sheetProposal, strandedFormulas, type SheetChange } from '../src/lib/sheet-proposal.ts';
import { addSheetComment, createSpreadsheetDraft, editCell, parseDelimited, restoreSpreadsheetDraft, restoreSpreadsheetRevision } from '../src/lib/spreadsheet-draft.ts';
import { formulaNotes, formulaRows, formulaResult, shownResult } from '../src/lib/sheet-formula.ts';
import { plainNotes } from '../src/lib/proposal-notes.ts';

const table = (text: string) => parseDelimited(text, ',');
const SHEET = 'Concepto,Mes,Coste\nAlquiler,enero,900\nLuz,enero,80\nAgua,enero,40\nTotal,,=SUM(C2:C4)';
const brief = (changes: SheetChange[]) => changes.map((change) => `${change.kind} ${sheetChangeName(change)}`);
const all = (changes: SheetChange[]) => changes.map((change) => change.id);

test('al resolver una propuesta solo se limpia el texto que se revisó', () => {
  assert.equal(clearReviewedPaste('A,B\nx,2', 'A,B\nx,2'), '');
  assert.equal(clearReviewedPaste('A,B\nx,3', 'A,B\nx,2'), 'A,B\nx,3', 'conserva una propuesta pegada después');
  assert.equal(clearReviewedPaste('A,B\nx,2', ''), 'A,B\nx,2', 'editar la hoja antes de revisar no consume el texto');
});

test('una fila añadida o quitada es un solo cambio, no una hoja entera distinta', () => {
  const added = sheetChanges(table(SHEET), table('Concepto,Mes,Coste\nAlquiler,enero,900\nInternet,enero,35\nLuz,enero,80\nAgua,enero,40\nTotal,,=SUM(C2:C5)'));
  assert.deepEqual(brief(added), ['insert fila nueva tras la 2', 'cell C5']);
  const removed = sheetChanges(table(SHEET), table('Concepto,Mes,Coste\nAlquiler,enero,900\nAgua,enero,45\nTotal,,=SUM(C2:C3)'));
  assert.deepEqual(brief(removed), ['remove fila 3', 'cell C4', 'cell C5']);
  // Con el mismo número de filas, todas distintas, son las mismas cambiadas de arriba abajo.
  assert.deepEqual(brief(sheetChanges(table('a,b\nc,d'), table('1,2\n3,4'))), ['cell A1', 'cell B1', 'cell A2', 'cell B2']);
});

test('aceptarlo todo, de una vez o en cualquier orden, da la hoja del bot', () => {
  let seed = 7;
  const random = (n: number) => { seed = (seed * 48271) % 2147483647; return seed % n; };
  for (let round = 0; round < 300; round += 1) {
    const base = Array.from({ length: 1 + random(9) }, () => [`n${random(6)}`, String(random(4)), String(random(3))]);
    const proposed = base.map((row) => [...row]);
    for (let edits = random(6); edits >= 0; edits -= 1) {
      const at = random(proposed.length + 1);
      const kind = random(3);
      if (kind === 0) proposed.splice(at, 0, [`n${random(9)}`, String(random(4)), String(random(5))]);
      else if (kind === 1 && proposed.length > 1) proposed.splice(Math.min(at, proposed.length - 1), 1);
      else proposed[Math.min(at, proposed.length - 1)][random(3)] = String(random(9));
    }
    const draft = { ...createSpreadsheetDraft('', 'csv'), rows: base };
    const changes = sheetProposal(base, proposed);
    const once = decideSheetChanges(draft, changes, all(changes), true);
    assert.deepEqual(once.draft.rows, proposed, `a la vez, vuelta ${round}`);
    let [step, left] = [draft, changes];
    const order = all(changes).map((id) => ({ id, by: random(1000) })).sort((a, b) => a.by - b.by);
    for (const { id } of order) ({ draft: step, changes: left } = decideSheetChanges(step, left, [id], true));
    assert.deepEqual(step.rows, proposed, `de una en una, vuelta ${round}`);
    assert.ok(left.every((change) => change.status === 'accepted'));
    const none = decideSheetChanges(draft, changes, all(changes), false);
    assert.equal(none.draft, draft, 'rechazar no toca nada');
  }
});

test('lo que cambió después de pedir la propuesta es un conflicto: ni se acepta solo ni con «Aceptar todo»', () => {
  const sent = createSpreadsheetDraft(SHEET, 'csv');
  const mine = editCell(editCell(sent, 1, 2, '950'), 2, 1, 'febrero');
  const changes = sheetProposal(mine.rows, table('Concepto,Mes,Coste\nAlquiler,enero,890\nAgua,enero,42\nTotal,,=SUM(C2:C4)'), sent.rows);
  assert.deepEqual(brief(changes), ['cell C2', 'remove fila 3', 'cell C4']);
  assert.deepEqual(changes.map((change) => sheetChangeState(change, mine.rows)), ['conflict', 'conflict', 'open']);
  for (const id of [changes[0].id, changes[1].id]) assert.equal(decideSheetChanges(mine, changes, [id], true).draft, mine);
  const { draft, changes: left } = decideSheetChanges(mine, changes, all(changes), true);
  assert.deepEqual([draft.rows[1][2], draft.rows[2][1], draft.rows[3][2]], ['950', 'febrero', '42']);
  assert.deepEqual(left.map((change) => change.status), ['pending', 'pending', 'accepted'], 'lo que choca sigue a la vista');
  // Lo que la persona ya había puesto igual no se propone, y lo que solo tocó ella no parece del bot.
  const same = editCell(sent, 1, 2, '890');
  assert.equal(sheetChangeState(sheetProposal(same.rows, table(SHEET.replace('900', '890')), sent.rows)[0], same.rows), 'done');
  assert.deepEqual(sheetProposal(mine.rows, sent.rows, sent.rows), []);
});

test('al volver a una versión, lo pendiente sigue a su fila; si ya no está, no va a otra', () => {
  const draft = createSpreadsheetDraft(SHEET, 'csv');
  const proposed = table('Concepto,Mes,Coste\nInternet,enero,35\nAlquiler,enero,900\nLuz,enero,80\nAgua,enero,99\nTotal,,=SUM(C2:C4)');
  const changes = sheetProposal(draft.rows, proposed);
  assert.deepEqual(brief(changes), ['insert fila nueva tras la 1', 'cell C4']);
  const after = decideSheetChanges(draft, changes, [changes[0].id], true);
  assert.deepEqual(brief(after.changes.slice(1)), ['cell C5']);
  const back = restoreSpreadsheetRevision(after.draft, after.draft.revisions[0].id);
  const again = realignChanges(after.changes, after.draft.rows, back.rows);
  assert.deepEqual(brief(again.slice(1)), ['cell C4']);
  const lost = realignChanges(changes, draft.rows, draft.rows.filter((row) => row[0] !== 'Agua'));
  assert.equal(lost[1].lost, true);
  assert.equal(sheetChangeState(lost[1], draft.rows), 'conflict');
  // Traer dos veces la misma respuesta no vuelve a añadir la fila.
  assert.deepEqual(sheetProposal(after.draft.rows, proposed, draft.rows).map((change) => sheetChangeState(change, after.draft.rows)), ['done', 'open']);
});

test('los comentarios van con su fila al aceptar y al volver atrás', () => {
  const draft = addSheetComment(createSpreadsheetDraft(SHEET, 'csv'), 'C3:C4', 'Revisar');
  const changes = sheetProposal(draft.rows, table(SHEET.replace('Luz', 'Internet,enero,35\nLuz')));
  const after = decideSheetChanges(draft, changes, all(changes), true).draft;
  assert.equal(after.comments[0].range, 'C4:C5');
  assert.equal(realignComments(after.comments, after.rows, draft.rows)[0].range, 'C3:C4');
});

test('una propuesta más ancha añade columnas a todas las filas', () => {
  const draft = createSpreadsheetDraft('A,B\n1,2', 'csv');
  const changes = sheetProposal(draft.rows, table('A,B,C\n1,2,3'));
  assert.deepEqual(decideSheetChanges(draft, changes, [changes[1].id], true).draft.rows, [['A', 'B', ''], ['1', '2', '3']]);
});

test('5.000 filas: comparar y aceptar no se nota', () => {
  const rows = Array.from({ length: 5000 }, (_, i) => [`Pedido ${i}`, 'enero', String(i % 97), `=C${i + 1}*2`]);
  const proposed = rows.map((row, i) => (i % 5 ? row : [row[0], row[1], `${row[2]}0`, row[3]])).filter((_, i) => i % 50 !== 1);
  proposed.splice(2500, 0, ['Pedido nuevo', 'enero', '1', '']);
  const draft = { ...createSpreadsheetDraft('', 'csv'), rows };
  const start = performance.now();
  const changes = sheetProposal(rows, proposed);
  const after = decideSheetChanges(draft, changes, all(changes), true);
  const spent = performance.now() - start;
  assert.deepEqual(after.draft.rows, proposed);
  assert.equal(after.draft.revisions.length, 1, 'una sola copia en el historial');
  assert.ok(spent < 1500, `${Math.round(spent)} ms`);
  // El peor caso, todo distinto y sin mojones, tampoco se dispara.
  const worst = performance.now();
  assert.equal(alignRows(rows, rows.map((_, i) => ['x', String(i)])).length, 5000);
  assert.ok(performance.now() - worst < 1500);
});

test('un borrador guardado por la versión de main se abre igual, sin campos nuevos', () => {
  const saved = '{"source":"A,B\\n1,2","delimiter":",","rows":[["A","B"],["1","3"]],"comments":[{"id":1,"range":"B2","quote":"B2","note":"Mirar"}],"nextId":2,"revisions":[{"id":1,"rows":[["A","B"],["1","2"]],"label":"Antes de editar B2"}],"nextRevisionId":2,"pageVersion":3}';
  const draft = restoreSpreadsheetDraft(saved)!;
  assert.deepEqual(draft, JSON.parse(saved));
  const changes = sheetProposal(draft.rows, table('A,B\n1,4\n5,6'));
  const after = decideSheetChanges(draft, changes, all(changes), true).draft;
  assert.deepEqual(Object.keys(after).sort(), Object.keys(JSON.parse(saved)).sort(), 'aceptar no cambia la forma de lo guardado');
  assert.deepEqual(restoreSpreadsheetDraft(JSON.stringify(after)), after);
});

test('fórmulas: resultado solo cuando es seguro, y nunca se ejecuta nada', () => {
  const rows = table('Concepto,Coste\nA,10\nB,"2,5"\nC,1.200\nD,\nE,=B2*2\nF,=B7\nG,10 €');
  const read = (row: number, column: number) => rows[row]?.[column] ?? '';
  const results: [string, number | undefined][] = [
    ['=B2*2', 20], ['=B2+B3*2', 15], ['=(B2+2)/4', 3], ['=-B2', -10], ['=SUM(B1:B3)', 12.5], ['=SUMA(B2;B3)', 12.5], ['=PROMEDIO(B2:B3)', 6.25], ['=MAX(B2:B3)', 10],
    ['=B6+1', 21], ['=B5+1', 1], ['=$B$2', 10],
    // Dudas: sin resultado.
    ['=B4', undefined], ['=SUM(B2:B4)', undefined], ['=B7', undefined], ['=B8', undefined], ['=A2', undefined], ['=B2/0', undefined], ['=SUMA(2,5)', undefined], ['=B2^2', undefined],
    ['=HYPERLINK("https://ejemplo.invalid")', undefined], ["=cmd|'/c calc'!A0", undefined], ['=constructor(1)', undefined], ['=alert(1)', undefined], ['=1;alert(1)', undefined], ['=', undefined], ['-B2', undefined], [`=${'('.repeat(5000)}`, undefined],
  ];
  for (const [text, expected] of results) assert.equal(formulaResult(text, read), expected, text.slice(0, 40));
  assert.equal(shownResult(1 / 3), '≈ 0,333333');
  assert.equal(shownResult(0.1 + 0.2), '0,3');
  assert.deepEqual(formulaRows(rows).map(({ row, looks }) => [row, looks]), [[5, [1]], [6, [6]]]);
  const chain = Array.from({ length: 5000 }, (_, i) => [i ? `=A${i}+1` : '1']);
  assert.equal(formulaResult('=A5000', (row, column) => chain[row]?.[column] ?? ''), undefined, 'una cadena larguísima se deja, sin romper');
});

test('avisa de las fórmulas que quedarían mirando a otra fila, y no de las que el bot ya ajusta', () => {
  const draft = createSpreadsheetDraft('A,B\nx,1\ny,=B2\nz,=B3', 'csv');
  const insert = sheetProposal(draft.rows, table('A,B\nnueva,7\nx,1\ny,=B3\nz,=B3'));
  assert.deepEqual(brief(insert), ['insert fila nueva tras la 1', 'cell B3']);
  assert.deepEqual(strandedFormulas(draft.rows, insert), [{ name: 'B4', look: 2 }], 'solo la que no se ha ajustado');
  assert.deepEqual(sheetChangeNotes(insert[0], draft.rows, strandedFormulas(draft.rows, insert)), ['La fórmula de B4 mira a filas que se mueven y no se ajusta sola: repásala después.']);
  assert.match(sheetChangeNotes(insert[0], draft.rows, [9, 8, 7, 6, 5, 0].map((look) => ({ name: `X${look}`, look })))[0], /^5 fórmulas \(X9, X8, X7 y 2 más\) miran/);
  // Un cambio en conflicto no se acepta: ni mueve filas ni ajusta la fórmula.
  const mine = editCell(draft, 2, 1, '=B2+1');
  assert.deepEqual(strandedFormulas(mine.rows, insert).map(({ name }) => name), ['B4', 'B3']);
  const swap = sheetProposal(draft.rows, table('A,B\nnueva,7\ny,=B2\nz,=B3'));
  assert.equal(strandedFormulas(draft.rows, swap.filter((change) => change.kind !== 'cell')).filter(({ look }) => look > 1).length, 0, 'una entra y otra sale: lo de debajo no se mueve');
});

test('lo que no se ve en una celda se dice con palabras', () => {
  assert.deepEqual(plainNotes('10', '12'), []);
  assert.match(plainNotes('Pago', 'Pa​go').join(), /Trae un carácter que no se ve: ⟦U\+200B⟧/);
  assert.match(plainNotes('Pago', 'P\u0430go').join(), /U\+0430/, 'una letra de otro alfabeto que imita a la «a»');
  assert.deepEqual(plainNotes('Pago', 'Pago '), ['Solo cambian espacios o saltos de línea.']);
  assert.deepEqual(plainNotes('', '*texto*'), [], 'en una celda los asteriscos son asteriscos');
  assert.deepEqual(formulaNotes('10', '=B2'), ['Pasa a ser una fórmula.']);
  for (const outside of ['=HYPERLINK("x")', '=1+WEBSERVICE("x")', '=[otro.xlsx]Hoja1!A1', "='C:\\datos\\[x.xlsx]H'!A1", "='\\\\equipo\\x'!A1", '=A1&"https://ejemplo.invalid"', "=cmd|'/c x'!A0"]) {
    assert.match(formulaNotes('', outside).join(), /algo de fuera/, outside);
  }
  for (const plain of ['=SUM(A1:B2)', '=B2/2', '=Hoja2!A1', '=IF(A1=1;2;3)']) assert.deepEqual(formulaNotes('', plain), [], plain);
});
