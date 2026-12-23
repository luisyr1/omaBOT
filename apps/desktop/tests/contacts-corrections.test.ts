import assert from 'node:assert/strict';
import test from 'node:test';
import {
  arrange, correctField, describe, drop, evaluate, exportCsv, moveContact, neutralizeCell, pairProblem, put, readTable, reasonProblem,
  type Correction, type Corrections,
} from '../src/lib/contacts-corrections.ts';
import { contactsSession, keepContacts, pendingContacts, unexported } from '../src/lib/contacts-session.ts';
import type { ContactClass, ContactsCsvReview, ExclusionCause } from '../src/lib/contacts-review.ts';
import { bigCsv, daemonReview } from './fixtures/contacts-daemon.ts';

const CSV = `Correo,Nombre,Empresa,Baja,Permiso,Interés,Fecha,Etapa
ana@example.com,Ana,Sur,no,si,medio,2026-01-02,Nuevo
ANA@example.com,Ana,Sur,no,si,alto,,Nuevo
leo@example.com,Leo,Norte,no,si,bajo,2026-03-01,Contactado
leo@example.com,Leonardo,Norte,no,si,,2026-05-01,
mar@example.com,Mar,Este,si,si,alto,2026-05-01,
eva@example.com,Eva,,no,,alto,2026-04-01,
eva.luna@example.com,éva,Oeste,no,si,medio,2026-02-30,=1+1
no-es-correo,Iker,Oeste,no,si,,,
,,,,,,,
teo@example.com,Teo,Sur,quizá,no,,,
noa@example.com,Noa,Sur,no,si,,2026-01-01,
noa@example.com,Noa,Centro,si,si,,,
`;
/** Lo que respondió de verdad `omabot revisar-contactos --json` para este CSV. */
const REAL: [number, ContactClass, ExclusionCause | null, number | null][] = [
  [2, 'unique', null, 1], [3, 'exact_duplicate', null, 1], [4, 'uncertain_match', null, 3], [5, 'uncertain_match', null, 3],
  [6, 'unique', 'unsubscribed', null], [7, 'unique', 'permission_unknown', null], [8, 'unique', null, 2], [9, 'unique', 'invalid_email', null],
  [11, 'unique', 'permission_denied', null], [12, 'uncertain_match', 'unsubscribed', null], [13, 'uncertain_match', 'unsubscribed', null],
];
const review: ContactsCsvReview = {
  rows: REAL.map(([row, kind, cause, position]) => ({ row, class: kind, class_label: kind, eligible: !cause, exclusion_cause: cause, reason: 'del daemon', position })),
  missing_columns: [], unique_contacts: 7, exact_duplicates: 1, uncertain_rows: 4, excluded_rows: 6, eligible_contacts: 3, ranking: '',
  possible_matches: [{ first_row: 7, second_row: 8 }], possible_matches_truncated: false, eligible_csv: '',
};
const table = readTable(CSV, review)!;
const NONE: Corrections = new Map();
const all = (...items: Correction[]) => items.reduce(put, NONE);
const at = (corrections: Corrections, row: number) => evaluate(table, review, corrections).byRow.get(row)!;
const pair = (first: number, second: number, same: boolean): Correction => ({ kind: 'pair', first, second, same });
const clear = (rows: number[], answers: { unsubscribe?: boolean; permission?: boolean }): Correction => ({ kind: 'clear', rows, reason: 'Lo confirmó por teléfono', ...answers });

test('sin correcciones dice lo mismo que el daemon', () => {
  const result = evaluate(table, review, NONE);
  assert.deepEqual(result.rows.map((r) => [r.row, r.class, r.cause, r.position]), REAL);
  assert.deepEqual([result.unique, result.duplicates, result.uncertain, result.excluded, result.eligible], [7, 1, 4, 6, 3]);
  assert.ok(result.rows.every((r) => r.reason === 'del daemon'));
  assert.deepEqual(result.doubts, [{ first: 4, second: 5, kind: 'email' }, { first: 12, second: 13, kind: 'email' }, { first: 7, second: 8, kind: 'person' }]);
});

test('una revisión de otro CSV no se acepta, y lo que excluye el daemon sin que se vea por qué sigue excluido', () => {
  assert.equal(readTable('Correo\nana@example.com\n', review), null);
  assert.equal(readTable('Correo\n"ana', review), null);
  const strict = { ...review, rows: review.rows.map((r) => (r.row === 8 ? { ...r, eligible: false, exclusion_cause: 'permission_unknown' as const } : r)) };
  const wary = readTable(CSV, strict)!;
  assert.equal(evaluate(wary, strict, NONE).byRow.get(8)!.cause, 'permission_unknown');
  assert.equal(evaluate(wary, strict, all(clear([8], { unsubscribe: false }))).byRow.get(8)!.eligible, false, 'contestar otra cosa no basta');
  assert.equal(evaluate(wary, strict, all(clear([8], { permission: true }))).byRow.get(8)!.eligible, true);
});

test('una baja o un permiso desconocido solo se levantan con una aclaración de ese contacto', () => {
  assert.equal(at(all(clear([7], { permission: true })), 7).eligible, true);
  assert.match(at(all(clear([7], { permission: true })), 7).reason, /Lo has aclarado tú: Lo confirmó por teléfono/);
  assert.equal(at(all(clear([6], { unsubscribe: false })), 6).eligible, true);
  // Contestar otra cosa no levanta la baja.
  assert.equal(at(all(clear([6], { permission: true })), 6).cause, 'unsubscribed');
  // Con dos cosas sin saber, hacen falta las dos respuestas.
  assert.equal(at(all(clear([11], { permission: true })), 11).cause, 'unsubscribe_unknown');
  assert.equal(at(all(clear([11], { permission: true, unsubscribe: false })), 11).eligible, true);
  // Una baja marcada a mano gana a cualquier aclaración, vaya antes o después.
  for (const order of [[0, 1], [1, 0]]) {
    const items = [clear([7], { permission: true, unsubscribe: false }), { kind: 'unsubscribe', rows: [7] } as Correction];
    assert.equal(at(all(...order.map((n) => items[n])), 7).cause, 'unsubscribed');
  }
  assert.match(reasonProblem('  .. ') ?? '', /Escribe cómo lo sabes/);
  assert.equal(reasonProblem('Llamada del lunes'), null);
});

test('unir filas nunca levanta una exclusión: si una es baja o no se sabe, la unión tampoco es apta', () => {
  const merged = at(all(pair(7, 8, true)), 8);
  assert.deepEqual([merged.contact, merged.rows, merged.cause, merged.causeRows], [7, [7, 8], 'permission_unknown', [7]]);
  assert.equal(at(all({ kind: 'unsubscribe', rows: [7] }, pair(7, 8, true)), 8).cause, 'unsubscribed');
  // Lo aclarado para una fila no aclara la otra.
  assert.equal(at(all(clear([8], { unsubscribe: false, permission: true }), pair(7, 8, true)), 8).cause, 'permission_unknown');
  assert.equal(at(all(pair(7, 8, true), clear([7, 8], { permission: true })), 8).eligible, true);
});

test('separar filas del mismo correo no libra de una baja, y pone en pausa lo aclarado para las dos', () => {
  const split = all(pair(12, 13, false));
  assert.deepEqual([at(split, 12).rows, at(split, 12).cause, at(split, 12).causeRows], [[12], 'unsubscribed', [13]]);
  assert.match(at(split, 12).reason, /fila 13\. Es otra persona, pero comparten correo/);
  const together = all(clear([12, 13], { unsubscribe: false }));
  assert.equal(at(together, 12).eligible, true);
  const after = put(together, pair(12, 13, false));
  assert.equal(at(after, 12).eligible, false);
  assert.deepEqual([...evaluate(table, review, after).paused], ['clear:12-13']);
  assert.equal(at(drop(after, 'pair:12-13'), 12).eligible, true, 'al deshacer, vuelve a valer');
});

test('declarar una baja o un «no» vale en todas las filas aunque se separen, y consta al exportar', () => {
  const csv = 'Correo,Nombre,Baja,Permiso\neva@example.com,Eva,,\neva.luna@example.com,Eva,no,sí\n';
  const said = daemonReview(csv);
  const two = readTable(csv, said)!;
  for (const answer of [{ unsubscribe: true }, { permission: false }]) {
    const together = all(pair(2, 3, true), clear([2, 3], answer));
    for (const apart of [drop(together, 'pair:2-3'), put(together, pair(2, 3, false))]) {
      const result = evaluate(two, said, apart);
      assert.deepEqual(result.rows.map(({ eligible }) => eligible), [false, false]);
      assert.equal(result.paused.size, 0);
      assert.match(result.byRow.get(3)!.reason, /^Has indicado que .*Lo confirmó por teléfono$/);
      const out = exportCsv(two, result, 'review').split('\r\n');
      assert.match(out[2], /eva\.luna@example\.com.*Motivo: Lo confirmó por teléfono/);
      assert.ok(!exportCsv(two, result, 'eligible').includes('eva.luna'));
    }
  }
  // Lo que levanta sí queda en pausa; lo que excluye, no.
  const half = evaluate(two, said, all(pair(2, 3, true), clear([2, 3], { unsubscribe: true, permission: true }), pair(2, 3, false)));
  assert.deepEqual([...half.paused], ['clear:2-3']);
  assert.deepEqual(half.active.get('clear:2-3'), { kind: 'clear', rows: [2, 3], reason: 'Lo confirmó por teléfono', unsubscribe: true });
  // Mismo correo: aclarar después solo la otra parte no la levanta.
  const mail = all(clear([12, 13], { unsubscribe: true }), pair(12, 13, false), clear([13], { unsubscribe: false }));
  assert.deepEqual([at(mail, 12).cause, at(mail, 13).cause], ['unsubscribed', 'unsubscribed']);
});

test('al azar: una exclusión declarada nunca desaparece sin deshacerla', () => {
  let seed = 916;
  const random = (n: number) => (seed = (seed * 48271) % 2147483647) % n;
  for (let round = 0; round < 60; round++) {
    const lines = Array.from({ length: 8 }, () => [`p${random(4)}@example.com`, ['Ana', 'Leo', 'Eva'][random(3)], ['no', 'no', 'sí', ''][random(4)], ['sí', 'sí', 'no', ''][random(4)]].join(','));
    const csv = `Correo,Nombre,Baja,Permiso\n${lines.join('\n')}\n`;
    const said = daemonReview(csv);
    const read = readTable(csv, said)!;
    const declared = new Map<string, { rows: number[]; reason: string }>();
    let corrections = NONE;
    for (let step = 0; step < 40; step++) {
      const now = evaluate(read, said, corrections);
      const person = now.rows[random(now.rows.length)];
      const pairs = [...corrections].filter(([, item]) => item.kind === 'pair');
      const what = random(6);
      if (what === 0 && now.doubts.length) {
        const doubt = now.doubts[random(now.doubts.length)];
        const same = random(3) > 0;
        if (!pairProblem(read, corrections, doubt, same)) corrections = put(corrections, pair(doubt.first, doubt.second, same));
      } else if (what === 1 && pairs.length) corrections = drop(corrections, pairs[random(pairs.length)][0]);
      else if (what === 2) corrections = moveContact(corrections, person, 1 + random(4));
      else if (what === 3 && declared.size && random(4) === 0) {
        const key = [...declared.keys()][random(declared.size)];
        corrections = drop(corrections, key);
        declared.delete(key);
      } else {
        const key = `clear:${person.rows.join('-')}`;
        if (declared.has(key)) continue;
        const answers = { ...(random(2) ? { unsubscribe: random(3) === 0 } : {}), permission: random(3) > 0 };
        const reason = `Motivo ${round}-${step} fin`;
        corrections = put(corrections, { kind: 'clear', rows: person.rows, reason, ...answers });
        if (answers.unsubscribe || !answers.permission) declared.set(key, { rows: person.rows, reason });
      }
      const after = evaluate(read, said, corrections);
      const out = exportCsv(read, after, 'review').split('\r\n');
      for (const { rows, reason } of declared.values()) {
        for (const row of rows) {
          assert.equal(after.byRow.get(row)!.eligible, false, `${csv}${JSON.stringify([...corrections.values()])}`);
          assert.ok(out[row - 1].includes(reason), 'la exportación lo dice en cada fila');
        }
      }
    }
  }
});

test('decidir una duda la quita, y separar da dos contactos', () => {
  const same = evaluate(table, review, all(pair(4, 5, true)));
  assert.equal(same.doubts.some(({ first }) => first === 4), false);
  assert.deepEqual([same.uncertain, same.unique, same.eligible], [2, 7, 3]);
  assert.match(same.byRow.get(5)!.label, /Misma persona: filas 4 y 5/);
  const apart = evaluate(table, review, all(pair(4, 5, false)));
  assert.deepEqual([apart.unique, apart.eligible, apart.byRow.get(5)!.label], [8, 4, 'Persona distinta']);
});

test('con tres versiones se pregunta por las que faltan y no se admiten decisiones que chocan', () => {
  const csv = 'Correo,Nombre,Baja,Permiso\nx@example.com,Uno,no,si\nx@example.com,Dos,no,si\nx@example.com,Tres,no,si\n';
  const said = daemonReview(csv);
  const three = readTable(csv, said)!;
  const doubts = (corrections: Corrections) => evaluate(three, said, corrections).doubts.map(({ first, second }) => [first, second]);
  assert.deepEqual(doubts(NONE), [[2, 3], [2, 4]]);
  assert.deepEqual(doubts(all(pair(2, 3, false), pair(2, 4, false))), [[3, 4]]);
  const decided = all(pair(2, 3, false), pair(2, 4, true));
  assert.deepEqual(doubts(decided), []);
  assert.match(pairProblem(three, decided, { first: 3, second: 4, kind: 'email' }, true) ?? '', /filas 2 y 3 son distintas/);
  assert.match(pairProblem(three, all(pair(2, 3, true), pair(2, 4, true)), { first: 3, second: 4, kind: 'email' }, false) ?? '', /ya son la misma persona/);
});

test('corregir el interés o la fecha cambia el orden, y mover a mano manda sobre él', () => {
  const leo = at(NONE, 4);
  const better = correctField(table, correctField(table, NONE, leo, 'interest', 'Alto'), leo, 'date', '2026-06-01');
  assert.deepEqual([at(better, 4).position, at(better, 2).position, at(better, 8).position], [1, 2, 3]);
  // Dejarlo como estaba retira la corrección.
  assert.equal(correctField(table, correctField(table, NONE, leo, 'name', 'Leo V.'), leo, 'name', ' Leo ').size, 0);
  assert.equal(correctField(table, NONE, leo, 'interest', 'Bajo').size, 0, '«bajo» y «Bajo» son lo mismo');
  const moved = moveContact(NONE, leo, 1);
  assert.deepEqual([at(moved, 4).position, at(moved, 2).position, at(moved, 8).position], [1, 2, 3]);
  // El último movimiento gana el puesto y el anterior se corre.
  const both = moveContact(moved, at(moved, 8), 1);
  assert.deepEqual([at(both, 8).position, at(both, 4).position, at(both, 2).position], [1, 2, 3]);
  assert.equal(at(moveContact(NONE, leo, 99), 4).position, 3);
  // Un contacto excluido no ocupa puesto aunque se hubiera movido.
  assert.equal(at(put(moved, { kind: 'unsubscribe', rows: [4, 5] }), 2).position, 1);
});

test('la exportación de aptos lleva identificador, origen y lo corregido, y neutraliza fórmulas', () => {
  const eva = at(NONE, 8);
  const corrections = [pair(7, 8, false), clear([7], { permission: true })].reduce(put,
    correctField(table, correctField(table, NONE, eva, 'name', '@Eva "Luna"'), eva, 'next', '+34 llamar'));
  const lines = exportCsv(table, evaluate(table, review, corrections), 'eligible').split('\r\n');
  assert.equal(lines[0], 'Correo,Nombre,Empresa,Baja,Permiso,Interés,Fecha,Etapa,Próxima acción,id_contacto,filas_origen,corregido_a_mano');
  assert.equal(lines.length, 6, 'cabecera, cuatro contactos y el final');
  assert.match(lines[1], /^eva@example\.com,Eva,,no,sí,alto,2026-04-01,,,c[0-9a-f]{16},7,.*Aclarado: permiso, sí \(el archivo no decía nada\)\. Motivo: Lo confirmó por teléfono/);
  assert.match(lines[2], /^ana@example\.com,Ana,.*,c[0-9a-f]{16},2 3,$/);
  assert.match(lines[3], /^eva\.luna@example\.com,"'@Eva ""Luna""",Oeste,no,si,medio,2026-02-30,'=1\+1,'\+34 llamar,c[0-9a-f]{16},8,/);
  assert.match(lines[3], /Nombre: «@Eva ""Luna""» \(antes «éva»\)/);
  assert.ok(!lines.join().includes('mar@example.com'));
  for (const cell of ['=1', '+1', '-1', '@a', '\ta', '\ra', '\na', '＝a', '＋a', '－a', '＠a']) assert.equal(neutralizeCell(cell), `'${cell}`);
  assert.equal(neutralizeCell('a=1'), 'a=1');
  // Una hoja que separe por otro carácter empezaría celda ahí.
  assert.equal(neutralizeCell('x;=1+1'), "x;'=1+1");
  assert.equal(neutralizeCell('x\t@a\n-1; "+2'), "x\t'@a\n'-1; \"'+2");
  assert.equal(neutralizeCell('x,=1', ';'), "x,'=1");
  assert.equal(neutralizeCell('Pérez, Ana; 600'), 'Pérez, Ana; 600');
  const risky = all({ kind: 'clear', rows: [7], permission: true, reason: 'dijo que sí;=1+1' });
  assert.match(exportCsv(table, evaluate(table, review, risky), 'eligible'), /Motivo: dijo que sí;'=1\+1/);
});

test('la revisión completa dice por qué se excluye cada fila; el identificador no depende del orden', () => {
  const out = exportCsv(table, evaluate(table, review, NONE), 'review').split('\r\n');
  assert.match(out[0], /id_contacto,fila_origen,filas_del_contacto,clase,apto,puesto,causa_exclusion,filas_de_la_causa,corregido_a_mano$/);
  assert.equal(out.length, 13);
  assert.match(out[5], /^mar@example\.com,.*,c[0-9a-f]{16},6,6,[^,]*,no,,Consta una baja,6,$/);
  const ids = (csv: string) => {
    const said = daemonReview(csv);
    const read = readTable(csv, said)!;
    return new Map(exportCsv(read, evaluate(read, said, NONE), 'eligible').trim().split('\r\n').slice(1).map((line) => [line.split(',')[0], line.split(',')[4]]));
  };
  const head = 'Correo,Nombre,Baja,Permiso\n';
  const [a, b] = ['a@example.com,Ana,no,si\n', 'b@example.com,Bea,no,si\n'];
  assert.deepEqual([...ids(head + a + b)].sort(), [...ids(head + b + a)].sort());
  // Volver a cargar lo exportado no repite cabeceras.
  const twice = 'Correo,Baja,Permiso,id_contacto\na@example.com,no,si,x\n';
  const said = daemonReview(twice);
  const read = readTable(twice, said)!;
  assert.match(exportCsv(read, evaluate(read, said, NONE), 'eligible'), /^Correo,Baja,Permiso,id_contacto,id_contacto_2,/);
});

test('buscar y ordenar no cambian lo corregido', () => {
  const corrections = correctField(table, NONE, at(NONE, 8), 'name', 'Eva Luna');
  const { rows } = evaluate(table, review, corrections);
  assert.deepEqual(arrange(rows, 'row', 'EVA').map(({ row }) => row), [7, 8]);
  assert.deepEqual(arrange(rows, 'position', '').slice(0, 5).map(({ row }) => row), [2, 3, 8, 4, 5]);
  assert.deepEqual(arrange(rows, 'name', 'example').slice(0, 2).map(({ name }) => name), ['Ana', 'Ana']);
  assert.equal(describe(table, [...corrections.values()][0]), 'Nombre: «Eva Luna» (antes «éva»)');
});

test('las revisiones a medias viven en memoria, cada una en su canal', () => {
  const corrections = all(pair(4, 5, true));
  const session = { csv: CSV, source: 'lista.csv', review, corrections, exported: NONE };
  keepContacts('a', session);
  assert.equal(contactsSession('a')?.corrections.size, 1);
  assert.equal(contactsSession('b'), undefined, 'no pasa a otro canal');
  assert.deepEqual(pendingContacts(), ['a']);
  keepContacts('a', { ...session, exported: corrections });
  assert.deepEqual(pendingContacts(), [], 'exportadas ya no se pierden');
  assert.equal(unexported({ corrections: NONE, exported: corrections }), false);
  keepContacts('a', { ...session, corrections: NONE });
  assert.equal(contactsSession('a'), undefined, 'sin correcciones no se retiene ningún dato');
});

test('miles de filas con el mismo correo no se atascan', () => {
  for (const count of [5000, 15000]) {
    for (const name of [() => 'A', (n: number) => `${n}`]) {
      const csv = `Correo,Nombre,Baja,Permiso\n${Array.from({ length: count }, (_, n) => `a@b.co,${name(n)},no,si`).join('\n')}\n`;
      const said = daemonReview(csv);
      const started = performance.now();
      const read = readTable(csv, said)!;
      const result = evaluate(read, said, all({ kind: 'unsubscribe', rows: [2] }));
      const out = exportCsv(read, result, 'review');
      const spent = performance.now() - started;
      assert.equal(result.excluded, count);
      assert.ok(out.length < count * 600, 'la exportación no crece con el cuadrado');
      assert.ok(spent < 2000, `${count} filas: ${Math.round(spent)} ms`);
    }
  }
});

test('5.000 filas se recalculan de sobra entre una pulsación y otra', () => {
  const csv = bigCsv(5000);
  const said = daemonReview(csv);
  const big = readTable(csv, said)!;
  let corrections = NONE;
  for (let row = 2; row < 302; row++) corrections = put(corrections, { kind: 'unsubscribe', rows: [row] });
  const started = performance.now();
  const result = evaluate(big, said, corrections);
  exportCsv(big, result, 'review');
  const spent = performance.now() - started;
  assert.equal(result.rows.length, 5000);
  // Margen amplio para una máquina cargada; en reposo son decenas de milisegundos.
  assert.ok(spent < 2000, `ha tardado ${Math.round(spent)} ms`);
});
