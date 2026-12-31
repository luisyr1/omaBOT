// Tarjeta «PR listo» de la bandeja (#537), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import {
  TONE_ICON,
  TONE_LABEL,
  ago,
  canDismiss,
  compactChips,
  diffStat,
  fold,
  forHead,
  keepFocus,
  splitSummary,
  statusBoxes,
  testReportForHead,
  verifiedFiles,
  withPostponedLast,
} from '../src/lib/pr-card.ts';
import type { DiffFile, MergeCi, MergeReadiness, MergeReview, TaskDiff } from '../src/lib/types.ts';

const ready = (over: Partial<MergeReadiness> = {}): MergeReadiness => ({
  task_id: 't1',
  repo: 'equipo/proyecto',
  pr_number: 42,
  pr_url: 'https://forja.example/equipo/proyecto/pulls/42',
  pr_title: 'Añade el saludo',
  head: 'bot/t1-saludo',
  base: 'main',
  head_sha: 'abc1234def',
  draft: false,
  merged: false,
  open: true,
  ci: 'success',
  conflicts: false,
  conflicts_known: true,
  changes_requested: false,
  ready: true,
  ...over,
});

const box = (r: MergeReadiness | null, id: string) => statusBoxes(r).find((b) => b.id === id);
const prReadyCard = readFileSync(new URL('../src/lib/PrReadyCard.svelte', import.meta.url), 'utf8');
const shown = (r: MergeReadiness, id: string) => {
  const b = box(r, id)!;
  return [b.tone, b.title, b.sub];
};

test('la lectura pertenece solo a la cabecera indicada', () => {
  assert.equal(forHead(ready(), 'abc1234def')?.repo, 'equipo/proyecto');
  assert.equal(forHead(ready(), 'otra-cabecera'), null);
});

test('CI: cada estado con su tono, y sin inventar trabajos', () => {
  const cases: [MergeCi, string, string][] = [
    ['success', 'ok', 'Comprobaciones en verde'],
    ['pending', 'warn', 'Comprobaciones en curso'],
    ['failure', 'bad', 'Comprobaciones en rojo'],
    ['no_checks', 'warn', 'Sin comprobaciones'],
    ['unknown', 'none', 'Comprobaciones'],
  ];
  for (const [ci, tone, title] of cases) {
    const b = box(ready({ ci }), 'ci')!;
    assert.deepEqual([b.tone, b.title], [tone, title], ci);
  }
  assert.equal(box(ready(), 'ci')!.sub, 'trabajos: sin datos');
  assert.equal(box(ready({ ci: 'unknown' }), 'ci')!.sub, 'sin datos');
});

test('CI: cuántos trabajos hay, si la forja los detalla', () => {
  const jobs = (total: number, success: number, pending: number, failure: number) => ({ total, success, pending, failure });
  assert.equal(box(ready({ jobs: { ...jobs(3, 3, 0, 0), skipped_names: [], skipped_names_truncated: false } }), 'ci')!.sub, '3 de 3 en verde · ninguno omitido');
  assert.equal(box(ready({ ci: 'pending', jobs: jobs(4, 1, 2, 0) }), 'ci')!.sub, '1 de 4 en verde, 2 en curso, 1 sin datos · omitidos: sin datos');
  assert.equal(box(ready({ ci: 'failure', jobs: jobs(3, 1, 1, 1) }), 'ci')!.sub, '1 de 3 en verde, 1 en rojo, 1 en curso · omitidos: sin datos');
  assert.equal(box(ready({ jobs: jobs(0, 0, 0, 0) }), 'ci')!.sub, 'ningún trabajo ha corrido · omitidos: sin datos');
});

test('CI: omitidos conocidos, detalle ausente y nombres externos seguros', () => {
  const jobs = (skipped_names?: string[] | null, skipped_names_truncated?: boolean | null) => ({
    total: 5, success: 5, pending: 0, failure: 0, skipped_names, skipped_names_truncated,
  });
  assert.equal(box(ready({ jobs: jobs(['Documentación'], false) }), 'ci')!.sub, '5 de 5 en verde · omitidos: Documentación');
  const several = box(ready({ jobs: jobs(['uno', 'dos', 'tres', 'cuatro'], false) }), 'ci')!;
  assert.equal(several.sub, '5 de 5 en verde · omitidos: uno, dos, tres y 1 más');
  assert.deepEqual(several.more, ['cuatro']);
  assert.equal(several.moreLabel, 'Ver 1 nombre restante');
  const partial = box(ready({ jobs: jobs(['uno', 'dos', 'tres', 'cuatro'], true) }), 'ci')!;
  assert.equal(partial.sub, '5 de 5 en verde · omitidos: uno, dos, tres y 1 más · lista parcial');
  assert.equal(partial.moreLabel, 'Ver 1 nombre disponible');
  assert.equal(box(ready({ jobs: jobs() }), 'ci')!.sub, '5 de 5 en verde · omitidos: sin datos');
  assert.equal(box(ready({ jobs: jobs(null, false) }), 'ci')!.sub, '5 de 5 en verde · omitidos: sin datos');
  assert.equal(box(ready({ jobs: { total: 5, success: 5, pending: 0, failure: 0 } }), 'ci')!.sub, '5 de 5 en verde · omitidos: sin datos');
  const unsafe = box(ready({ jobs: jobs(['Doc\numentación', 'Doc\u061cumentación', '\u200b\u200c\u200d\u2060\ufeff', 'x'.repeat(100)], false) }), 'ci')!;
  assert.equal(unsafe.sub, `5 de 5 en verde · omitidos: Documentación, sin nombre, ${'x'.repeat(80)}…`);
});

test('CI: los nombres largos del desplegable pueden partirse en pantalla estrecha', () => {
  assert.match(prReadyCard, /\.more-checks li\s*\{\s*overflow-wrap:\s*anywhere;/);
});

test('fixture de forja simulada: resumen estructurado, omisiones y artefactos por SHA', () => {
  const previous = ready({
    head_sha: 'sha-anterior',
    test_report: {
      head_sha: 'sha-anterior', attempt: 1, state: 'passed',
      passed: 15, failed: 0, omitted: 0, unknown: 0, unreported_jobs: [], omitted_cases: [],
      artifacts: [{ name: 'captura.png', provenance: 'CI escritorio', state: 'available' }],
    },
  });
  const omittedCases = Array.from({ length: 6 }, (_, i) => ({
    name: `navegador ${i + 1}`,
    reason: 'falta navegador Chromium en este entorno',
  }));
  const current = ready({
    head_sha: 'sha-actual',
    jobs: {
      total: 2, success: 2, pending: 0, failure: 0,
      skipped_names: omittedCases.map(({ name }) => name),
      skipped_names_truncated: false,
    },
    test_report: {
      head_sha: 'sha-actual', attempt: 2, state: 'passed',
      passed: 9, failed: 0, omitted: 6, unreported_jobs: ['núcleo'],
      omitted_cases: omittedCases,
      artifacts: [],
    },
  });

  // La simulación ofrece la cabecera anterior y la actual. Solo se atribuye el informe actual a SHA actual.
  assert.equal(forHead(previous, current.head_sha), null);
  assert.equal(testReportForHead(previous, current.head_sha), null);
  const report = forHead(current, current.head_sha)?.test_report;
  assert.ok(report);
  assert.equal(testReportForHead(current, current.head_sha), report);
  assert.deepEqual([report.passed, report.failed, report.omitted, report.unknown ?? null], [9, 0, 6, null]);
  assert.deepEqual(report.unreported_jobs, ['núcleo']);
  assert.equal(report.omitted_cases.length, 6);
  assert.ok(report.omitted_cases.every((item) => item.reason === 'falta navegador Chromium en este entorno'));
  assert.deepEqual(box(current, 'ci')!.more, ['navegador 4', 'navegador 5', 'navegador 6']);
  assert.equal(report.artifacts.length, 0);
  assert.match(prReadyCard, /Pruebas omitidas/);
  assert.match(prReadyCard, /Controles verdes sin informe de pruebas/);
  assert.match(prReadyCard, /Este servicio no ofrece artefactos/);
});

test('repetir CI mantiene el intento y separa pendiente de fallido; sin informe dice Sin detalle', () => {
  const attempt = (state: 'pending' | 'failed') => ready({ test_report: {
    head_sha: 'abc1234def', attempt: 3, state,
    passed: 2, failed: state === 'failed' ? 1 : 0, omitted: 0, unknown: 0, unreported_jobs: [],
    omitted_cases: [], artifacts: [],
  } });
  const pending = forHead(attempt('pending'), 'abc1234def')!.test_report!;
  const failed = forHead(attempt('failed'), 'abc1234def')!.test_report!;
  assert.equal(pending.attempt, failed.attempt);
  assert.equal(pending.state, 'pending');
  assert.equal(failed.state, 'failed');
  assert.equal(box(ready(), 'ci')!.id, 'ci');
  assert.match(prReadyCard, /Pruebas: Sin detalle · resultados desconocidos/);
});

test('artefactos caducados y sin permisos muestran estado y procedencia sin URL', () => {
  const report = {
    head_sha: 'abc1234def', attempt: 1, state: 'passed' as const,
    passed: 1, failed: 0, omitted: 0, unknown: 0, unreported_jobs: [], omitted_cases: [],
    artifacts: [
      { name: 'captura.png', provenance: 'CI escritorio', state: 'expired' as const },
      { name: 'registro.txt', provenance: 'CI núcleo', state: 'forbidden' as const },
    ],
  };
  const encoded = JSON.stringify(report);
  assert.doesNotMatch(encoded, /https?:|token|\/home\//i);
  assert.match(prReadyCard, /caducado/);
  assert.match(prReadyCard, /sin permisos/);
  assert.match(prReadyCard, /Abrir PR/);
  assert.match(prReadyCard, /<details class="test-evidence">/);
  assert.match(prReadyCard, /overflow-wrap:\s*anywhere/);
});

test('revisión: cambios pedidos bloquea; sin ellos no se inventa el revisor', () => {
  assert.deepEqual([box(ready({ changes_requested: true }), 'review')!.tone, box(ready({ changes_requested: true }), 'review')!.title], ['bad', 'Cambios pedidos']);
  // Un daemon anterior no dice quién revisó: no es una revisión en verde.
  assert.deepEqual(shown(ready(), 'review'), ['none', 'Revisión', 'sin cambios pedidos; revisor y versión: sin datos']);
});

test('revisión: quién, qué y sobre qué versión', () => {
  const head_sha = 'abc1234def';
  const by = (review: MergeReview, over: Partial<MergeReadiness> = {}) =>
    shown(ready({ review_count: 1, review: { author: 'ana', ...review }, ...over }), 'review');
  assert.deepEqual(shown(ready({ review_count: 0 }), 'review'), ['warn', 'Sin revisión', 'nadie lo ha revisado']);
  assert.deepEqual(by({ action: 'approve', head_sha, current: true }), ['ok', 'Revisión aprobada', 'ana: aprueba · abc1234, esta versión']);
  assert.deepEqual(by({ action: 'comment', head_sha, current: true }), ['warn', 'Solo comentarios', 'ana: comenta · abc1234, esta versión']);
  // Una revisión antigua no cuenta como de esta versión, diga lo que diga.
  for (const [action, text] of [['approve', 'aprueba'], ['request_changes', 'pide cambios']] as const) {
    assert.deepEqual(by({ action, head_sha: '1111111999', current: false }), [
      'warn',
      'Versión sin revisar',
      `ana: ${text} · 1111111, una versión anterior`,
    ]);
  }
  // Cambios pedidos: vigentes según la forja, o publicados como comentario.
  assert.deepEqual(by({ action: 'request_changes', head_sha: '1111111999', current: false }, { changes_requested: true }), [
    'bad',
    'Cambios pedidos',
    'ana: pide cambios · 1111111, una versión anterior',
  ]);
  assert.equal(by({ action: 'request_changes', head_sha, current: true })[0], 'bad');
  // Sin commit no se afirma que la aprobación sea de esta versión.
  assert.deepEqual(by({ action: 'approve' }), ['none', 'Revisión', 'ana: aprueba · versión: sin datos']);
  assert.ok(by({ author: undefined, action: 'comment', current: true })[2].startsWith('revisor sin datos: comenta'));
  // Texto de la forja: acotado.
  assert.ok(by({ author: 'x'.repeat(500), action: 'approve', current: true })[2].length < 80);
});

test('chapa «Revisión ✓»: solo con una aprobación confirmada de esta cabecera', () => {
  const chip = (over: Partial<MergeReadiness>) => {
    const c = compactChips(ready(over))[1];
    return [c.text, c.tone];
  };
  assert.deepEqual(chip({ review: { action: 'approve', current: true } }), ['Revisión ✓', 'ok']);
  assert.deepEqual(chip({ review: { action: 'comment', current: true } }), ['Solo comentarios', 'warn']);
  assert.deepEqual(chip({ review: { action: 'approve', current: false } }), ['Versión sin revisar', 'warn']);
  assert.deepEqual(chip({ review: { action: 'approve' } }), ['Revisión: sin datos', 'none']);
  assert.deepEqual(chip({ review: { action: 'comment' } }), ['Revisión: sin datos', 'none']);
  assert.deepEqual(chip({ review_count: 0 }), ['Sin revisión', 'warn']);
  assert.deepEqual(chip({}), ['Revisión: sin datos', 'none']);
});

test('los datos de otra cabecera no se enseñan junto a la del aviso', () => {
  const a = ready({ head_sha: 'aaaaaaa1', limitations: 0, review: { action: 'approve', head_sha: 'aaaaaaa1', current: true } });
  const empty = statusBoxes(null);
  // Caché de A mientras se pide B, y respuesta que llega ya con otra cabecera (C).
  for (const other of [a, { ...a, head_sha: 'ccccccc3' }]) {
    const seen = forHead(other, 'bbbbbbb2');
    assert.equal(seen, null);
    assert.deepEqual(statusBoxes(seen ?? null), empty);
    assert.ok(compactChips(seen ?? null).every((c) => c.tone === 'none' && c.text.endsWith('sin datos')));
  }
  // La que coincide, sí; cargando y fallida se distinguen; sin cabecera en el aviso, vale la suya.
  assert.equal(forHead(a, 'aaaaaaa1'), a);
  assert.equal(forHead(undefined, 'bbbbbbb2'), undefined);
  assert.equal(forHead(null, 'bbbbbbb2'), null);
  assert.equal(forHead(a, null), a);
});

test('conflictos', () => {
  const bad = box(ready({ conflicts: true }), 'conflicts')!;
  assert.deepEqual([bad.tone, bad.title, bad.sub], ['bad', 'Con conflictos', 'con main']);
  const ok = box(ready(), 'conflicts')!;
  assert.deepEqual([ok.tone, ok.title, ok.sub], ['ok', 'Sin conflictos', 'al día con main: sin datos']);
});

test('conflictos: verde solo si la forja lo sabe; con un daemon anterior, tampoco', () => {
  for (const conflicts_known of [false, undefined]) {
    const r = ready({ conflicts_known });
    assert.deepEqual(shown(r, 'conflicts'), ['none', 'Conflictos', 'sin datos']);
    assert.deepEqual(compactChips(r)[2], { text: 'Conflictos: sin datos', tone: 'none' });
    assert.equal(box(ready({ conflicts_known, behind: true }), 'conflicts')!.sub, 'sin datos; por detrás de main');
    // Si los hay, se dice siempre.
    assert.equal(box(ready({ conflicts_known, conflicts: true }), 'conflicts')!.tone, 'bad');
  }
  assert.deepEqual(compactChips(ready())[2], { text: 'Sin conflictos ✓', tone: 'ok' });
});

test('rama por detrás de la base: se dice, sin cambiar el tono', () => {
  const sub = (over: Partial<MergeReadiness>) => shown(ready(over), 'conflicts');
  assert.deepEqual(sub({ behind: false, behind_by: 0 }), ['ok', 'Sin conflictos', 'al día con main']);
  assert.deepEqual(sub({ behind: true }), ['ok', 'Sin conflictos', 'por detrás de main']);
  assert.equal(sub({ behind: true, behind_by: 1 })[2], '1 commit por detrás de main');
  assert.equal(sub({ behind: true, behind_by: 12 })[2], '12 commits por detrás de main');
  assert.equal(sub({ conflicts: true, behind: true })[0], 'bad');
});

test('limitaciones: en ámbar si el PR las declara y «sin datos» si no se conocen', () => {
  assert.deepEqual(shown(ready(), 'limits'), ['none', 'Limitaciones', 'sin datos']);
  assert.deepEqual(shown(ready({ limitations: 0 }), 'limits'), ['ok', 'Sin limitaciones', 'según el PR']);
  assert.deepEqual(shown(ready({ limitations: 1 }), 'limits'), ['warn', '1 limitación', 'declarada en el PR']);
  assert.deepEqual(shown(ready({ limitations: 3 }), 'limits'), ['warn', '3 limitaciones', 'declaradas en el PR']);
  // Siempre las cuatro casillas.
  for (const limitations of [undefined, 0, 2]) assert.equal(statusBoxes(ready({ limitations })).length, 4);
});

test('sin merge_readiness: todas las casillas dicen «sin datos»', () => {
  const boxes = statusBoxes(null);
  assert.deepEqual(boxes.map((b) => [b.id, b.tone, b.sub]), [
    ['ci', 'none', 'sin datos'],
    ['review', 'none', 'sin datos'],
    ['conflicts', 'none', 'sin datos'],
    ['limits', 'none', 'sin datos'],
  ]);
});

test('cada tono tiene un icono de forma distinta y un texto para lector', () => {
  assert.equal(new Set(Object.values(TONE_ICON)).size, 4);
  assert.deepEqual(TONE_LABEL, { ok: 'Bien', warn: 'Atención', bad: 'Bloquea', none: 'Sin datos' });
});

test('chapas de la fila compacta', () => {
  assert.deepEqual(compactChips(ready()).map((c) => c.text), ['Comprobaciones ✓', 'Revisión: sin datos', 'Sin conflictos ✓', 'Limitaciones: sin datos']);
  assert.deepEqual(
    compactChips(ready({ ci: 'pending', changes_requested: true, limitations: 2 })).map((c) => [c.text, c.tone]),
    [
      ['Comprobaciones en curso', 'warn'],
      ['Cambios pedidos', 'bad'],
      ['Sin conflictos ✓', 'ok'],
      ['2 limitaciones', 'warn'],
    ],
  );
  assert.equal(compactChips(null)[0].text, 'Comprobaciones: sin datos');
  const chips = compactChips(ready({ review_count: 0, limitations: 0 }));
  assert.deepEqual([chips[1].text, chips[3].text], ['Sin revisión', 'Sin limitaciones ✓']);
});

const SUMMARY = [
  '## Resumen',
  '',
  'Añade el **saludo** al arrancar.',
  'Sigue en la misma línea lógica.',
  '',
  '## Qué cambia',
  '',
  '- `src/saludo.rs`: nuevo.',
  '',
  '## Limitaciones',
  '',
  '- Sin capturas.',
  '- Solo en español.',
  '',
  '## Pruebas',
  '',
  '- cargo test',
].join('\n');

test('resumen: el primer párrafo a la vista, sin su título; el resto, plegado', () => {
  const { lead, rest } = splitSummary(SUMMARY);
  assert.equal(lead, 'Añade el **saludo** al arrancar.\nSigue en la misma línea lógica.');
  assert.ok(rest.startsWith('## Qué cambia'));
  assert.ok(rest.includes('`src/saludo.rs`'));
  assert.ok(!rest.includes('al arrancar'));
  assert.deepEqual(splitSummary('Solo un párrafo.'), { lead: 'Solo un párrafo.', rest: '' });
  assert.deepEqual(splitSummary(''), { lead: '', rest: '' });
  assert.deepEqual(splitSummary(null), { lead: '', rest: '' });
});

test('plegado: texto del botón según esté abierto, y nada que plegar sin resto ni ficheros', () => {
  assert.deepEqual(fold('## Qué cambia', null, false), { shown: false, label: 'Ver qué cambia y ficheros' });
  assert.deepEqual(fold('## Qué cambia', null, true), { shown: true, label: 'Ver menos' });
  assert.deepEqual(fold('', [{}], false), { shown: false, label: 'Ver qué cambia y ficheros' });
  assert.equal(fold('  ', [], false), null);
  assert.equal(fold('', null, true), null);
});

test('+A −B en N ficheros', () => {
  const files = [
    { path: 'a.rs', status: 'modified', additions: 10, deletions: 2 },
    { path: 'b.rs', status: 'added', additions: 5, deletions: 0 },
  ] as DiffFile[];
  assert.deepEqual(diffStat(files), { additions: 15, deletions: 2, files: 2 });
  assert.equal(diffStat(null), null);
  assert.equal(diffStat(undefined), null);
});

test('ficheros: solo si el diff del worktree es el del PR que se ve', () => {
  const head = 'abc1234def';
  const files = [{ path: 'a.rs', status: 'modified', additions: 1, deletions: 0 }] as DiffFile[];
  const diff = (over: Partial<TaskDiff> = {}): TaskDiff => ({
    task_id: 't1',
    base_ref: 'main',
    base_sha: 'b',
    head_sha: head,
    diff_id: 'd',
    uncommitted: 0,
    files,
    ...over,
  });
  assert.equal(verifiedFiles(diff(), ready(), head), files);
  assert.equal(verifiedFiles(diff({ base_ref: 'origin/main' }), ready(), head), files);
  assert.equal(verifiedFiles(diff({ head_sha: 'otra' }), ready(), head), null);
  assert.equal(verifiedFiles(diff({ uncommitted: 1 }), ready(), head), null);
  assert.equal(verifiedFiles(diff({ base_ref: 'desarrollo' }), ready(), head), null);
  assert.equal(verifiedFiles(diff(), ready({ head_sha: 'nueva' }), head), null);
  assert.equal(verifiedFiles(diff(), ready(), undefined), null);
  assert.equal(verifiedFiles(diff(), null, head), null);
  assert.equal(verifiedFiles(null, undefined, head), null);
  // Aún cargando.
  assert.equal(verifiedFiles(undefined, ready(), head), undefined);
  assert.equal(verifiedFiles(diff(), undefined, head), undefined);
});

test('«Hecho, quitar»: también en la tarjeta de respaldo, pero solo con la cabecera en la clave', () => {
  assert.ok(canDismiss({ key: 'pr_ready:t1:abc1234', head_sha: 'abc1234' }));
  assert.ok(!canDismiss({ key: 'pr_ready:t1' }));
  // Un daemon anterior da la cabecera, pero no la pone en la clave de respaldo.
  assert.ok(!canDismiss({ key: 'pr_ready:t1', head_sha: 'abc1234' }));
  assert.ok(!canDismiss({ key: 'question:t1:abc1234', head_sha: 'abc1234' }));
});

test('foco: si el botón de la fila desaparece, pasa a la tarjeta o a la lista', () => {
  const inside = {} as Node;
  const body = {} as Node;
  const run = (active: Node | null, card: boolean) => {
    const focused: string[] = [];
    const list = {
      contains: (n: Node | null) => n === inside,
      querySelector: (sel: string) => {
        assert.equal(sel, '[data-index="2"] [data-card]');
        return card ? { focus: () => focused.push('card') } : null;
      },
      focus: () => focused.push('list'),
    };
    keepFocus(list, 2, active);
    return focused;
  };
  assert.deepEqual(run(body, true), ['card']);
  assert.deepEqual(run(null, true), ['card']);
  assert.deepEqual(run(body, false), ['list']);
  // El foco sigue en la lista o en un botón que no ha cambiado: no se toca.
  assert.deepEqual(run(inside, true), []);
  keepFocus(null, 0, body);
});

test('hace N min', () => {
  const now = 10_000_000;
  assert.equal(ago(now - 10_000, now), 'ahora');
  assert.equal(ago(now - 5 * 60_000, now), 'hace 5 min');
  assert.equal(ago(now - 2 * 3_600_000, now), 'hace 2 h');
});

test('posponer manda al final sin quitar nada', () => {
  const items = [{ key: 'a' }, { key: 'b' }, { key: 'c' }];
  assert.deepEqual(withPostponedLast(items, new Set(['a'])).map((i) => i.key), ['b', 'c', 'a']);
  assert.deepEqual(withPostponedLast(items, new Set(['b', 'a'])).map((i) => i.key), ['c', 'a', 'b']);
  assert.deepEqual(withPostponedLast(items, new Set()).map((i) => i.key), ['a', 'b', 'c']);
});
