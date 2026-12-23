// Evaluar informes de búsqueda (#920): lo que se envía y cómo se cuenta lo que responde el daemon.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  MAX_SEARCH_REPORT_BYTES, clicksChange, clicksPerHundred, figure, filterComparisons, groupCompetition, oneIn, orderComparisons,
  competitionKnown, reportContent, rowName, searchReportProblem, searchReportRequest, searchSizeProblem, searchSummary, segmentLabel, signals, thresholdProblem, truncationNotice,
  type PeriodMetrics, type SearchComparison, type SearchEvaluation,
} from '../src/lib/search-report.ts';

const read = (path: string) => readFileSync(new URL(`../../../${path}`, import.meta.url), 'utf8');

function period(clicks: number | null, impressions: number | null): PeriodMetrics {
  return {
    clicks, impressions, sources: [{ source: 'a.csv', rows: [2] }], duplicate_rows: [],
    ctr: clicks === null || impressions === null ? { estado: 'missing' }
      : impressions === 0 ? { estado: 'no_base' } : { estado: 'value', valor: clicks / impressions },
  };
}
const absent: PeriodMetrics = { ...period(null, null), sources: [] };
function row(query: string, extra: Partial<SearchComparison> = {}): SearchComparison {
  return {
    key: { query, page: 'https://tienda.example/a', device: null, country: null },
    previous: period(20, 500), current: period(10, 500),
    ctr_change_points: { estado: 'value', valor: -2 }, clicks_change_relative: { estado: 'value', valor: -0.5 },
    small_sample: false, high_volume_low_ctr: false, clicks_decline: false, ...extra,
  };
}
const evaluation = (comparisons: SearchComparison[], total = comparisons.length): SearchEvaluation => ({
  report: { comparisons, total_comparisons: total, possible_internal_competition: [] }, unevaluated_segments: [],
});
const queries = (rows: SearchComparison[]) => rows.map((item) => item.key.query);

test('la petición es la del ejemplo del protocolo y el límite, el del daemon', () => {
  const example = /^\| `search_report_evaluate` \| `(.+?)` \|/m.exec(read('docs/protocolo.md'))?.[1];
  assert.ok(example);
  // La tabla escribe `\\n` para que se vea el salto de línea.
  const { req } = JSON.parse(example.replaceAll('\\\\n', '\\n'));
  assert.deepEqual(searchReportRequest({
    previous: { name: req.previous_name, csv: req.previous_csv }, current: { name: req.current_name, csv: req.current_csv },
    smallSample: 100, volume: 1000,
  }), req);
  assert.match(read('crates/omabot-proto/src/search_report.rs'), /MAX_SEARCH_REPORT_BYTES: usize = 512 \* 1024/);
  assert.equal(searchSizeProblem(MAX_SEARCH_REPORT_BYTES), null);
  assert.match(searchSizeProblem(MAX_SEARCH_REPORT_BYTES + 1) ?? '', /512,1 KiB y el máximo es 512 KiB/);
});

test('los campos que se leen son los del esquema del protocolo', () => {
  const schema = JSON.stringify(JSON.parse(read('docs/protocol.schema.json')));
  for (const field of [...Object.keys(row('a')), ...Object.keys(row('a').previous), 'total_comparisons', 'possible_internal_competition', 'unevaluated_segments']) {
    assert.ok(schema.includes(`"${field}":`), field);
  }
});

test('un dato ausente se dice y nunca sale como cero', () => {
  assert.equal(figure(period(null, 5), null), 'sin dato');
  assert.equal(figure(absent, null), 'no aparece');
  assert.equal(figure(period(0, 5), 0), '0');
  assert.equal(figure(period(1234, 5000), 1234), '1.234');
  assert.equal(clicksPerHundred(period(20, 500)), '4');
  assert.equal(clicksPerHundred(period(0, 0)), 'no se vio');
  assert.equal(clicksPerHundred(period(null, 9)), 'sin dato');
  assert.equal(clicksPerHundred(absent), 'no aparece');
  assert.equal(clicksChange(row('a')), '−50 %');
  assert.equal(clicksChange(row('a', { clicks_change_relative: { estado: 'missing' } })), 'no se puede comparar');
  assert.equal(clicksChange(row('a', { previous: period(0, 9), clicks_change_relative: { estado: 'no_base' } })), 'antes no tenía clics');
  assert.equal(clicksChange(row('a', { previous: absent, clicks_change_relative: { estado: 'missing' } })), '');
});

test('cada señal se explica sin jerga', () => {
  assert.deepEqual([0, 0.0004, 0.002, 0.024, 0.5].map(oneIn),
    ['ninguna', 'menos de 1 de cada 1.000', '2 de cada 1.000', '2 de cada 100', '50 de cada 100']);
  const both = signals(row('a', { clicks_decline: true, high_volume_low_ctr: true, small_sample: true }));
  assert.deepEqual(both.map((signal) => signal.kind), ['decline', 'ignored', 'small']);
  assert.equal(both[0].text, '10 clics menos que antes.');
  assert.equal(both[1].text, 'Se pulsa 2 de cada 100 veces que sale.');
  assert.equal(signals(row('a', { current: absent }))[0].title, 'Solo salía antes');
  assert.equal(signals(row('a', { previous: absent }))[0].title, 'Solo sale ahora');
  assert.deepEqual(signals(row('a')), []);
  assert.doesNotMatch(JSON.stringify(both), /CTR|segmento|muestra/i);
});

test('filtra y ordena: las señaladas primero y lo desconocido al final', () => {
  const rows = [row('zeta', { current: period(null, 900) }), row('árbol', { current: period(19, null) }), row('mesa', { clicks_decline: true })];
  assert.deepEqual(queries(orderComparisons(rows, 'priority')), ['mesa', 'zeta', 'árbol']);
  assert.deepEqual(queries(orderComparisons(rows, 'lost')), ['mesa', 'árbol', 'zeta']);
  assert.deepEqual(queries(orderComparisons(rows, 'seen')), ['zeta', 'mesa', 'árbol']);
  assert.deepEqual(queries(orderComparisons(rows, 'query')), ['árbol', 'mesa', 'zeta']);
  assert.deepEqual(queries(filterComparisons(rows, 'flagged')), ['mesa']);
  assert.deepEqual(queries(filterComparisons([...rows, row('nueva', { previous: absent })], 'only_one')), ['nueva']);
});

test('avisa del recorte, también si no caben todas las señaladas', () => {
  assert.equal(truncationNotice(evaluation([row('a')])), null);
  assert.match(truncationNotice(evaluation([row('a')], 1240)) ?? '', /Hay 1\.240 .* salen 1: están todas las que conviene revisar/);
  assert.match(truncationNotice(evaluation([row('a', { clicks_decline: true })], 1240)) ?? '', /puede haber más/);
  assert.match(searchSummary(evaluation([row('a', { clicks_decline: true })], 1240)), /^Listo: 1 fila para revisar de 1\.240 y 0 búsquedas/);
});

test('junta las páginas que compiten en varios dispositivos y nombra los segmentos', () => {
  const pages = ['https://tienda.example/a', 'https://tienda.example/b'];
  assert.deepEqual(groupCompetition([
    { query: 'botas', device: 'MOBILE', country: null, pages }, { query: 'botas', device: 'desktop', country: null, pages },
    { query: 'botas', device: 'TABLET', country: null, pages: pages.slice(1) },
  ]), [{ query: 'botas', pages, segments: ['Móvil', 'Ordenador'] }, { query: 'botas', pages: pages.slice(1), segments: ['Tableta'] }]);
  assert.equal(segmentLabel({ device: null, country: null }), '');
  assert.equal(segmentLabel({ device: '', country: 'España' }), 'dispositivo sin indicar · España');
});

test('los umbrales tienen que ser enteros de 0 en adelante', () => {
  for (const good of [0, 100]) assert.equal(thresholdProblem(good), null);
  for (const wrong of [null, undefined, -1, 1.5, NaN, 2 ** 60]) assert.ok(thresholdProblem(wrong), String(wrong));
});

/** El informe con una sola columna, como lo descarga Search Console. */
function only(kind: 'query' | 'page', names: string[], total?: number): SearchEvaluation {
  const result = evaluation(names.map((name) => row(name, {
    key: { query: kind === 'query' ? name : null, page: kind === 'page' ? name : null, device: null, country: null },
  })), total);
  result.report.competition_available = false;
  return result;
}

test('las tres formas del informe: búsquedas, páginas o las dos', () => {
  const search = only('query', ['mesa', 'árbol'], 900);
  const pages = only('page', ['https://tienda.example/b', 'https://tienda.example/a'], 900);
  const both = evaluation([row('mesa')]);
  assert.deepEqual([search, pages, both].map(reportContent), ['queries', 'pages', 'both']);
  assert.deepEqual([search, pages, both].map((result) => rowName(result.report.comparisons[0])), [
    { title: 'mesa', page: null }, { title: 'https://tienda.example/b', page: null }, { title: 'mesa', page: 'https://tienda.example/a' },
  ]);
  assert.deepEqual(orderComparisons(pages.report.comparisons, 'query').map((item) => item.key.page), ['https://tienda.example/a', 'https://tienda.example/b']);
  assert.deepEqual(queries(orderComparisons(search.report.comparisons, 'query')), ['árbol', 'mesa']);
  assert.match(truncationNotice(search) ?? '', /^Hay 900 búsquedas, y/);
  assert.match(truncationNotice(pages) ?? '', /^Hay 900 páginas, y/);
  // Sin las dos columnas no se sabe si compiten: no es «0». Un daemon anterior no manda el dato y las exigía.
  assert.deepEqual([search, pages, both].map(competitionKnown), [false, false, true]);
  assert.match(searchSummary(search), /no se puede saber si varias páginas tuyas compiten/);
  assert.doesNotMatch(searchSummary(search), /0 búsquedas/);
});

test('cada rechazo del daemon dice qué pasa, en qué archivo y en qué fila', () => {
  const tell = (reason: unknown) => searchReportProblem(reason);
  assert.deepEqual(tell(new Error('Archivo actual «Consultas.csv», fila 7: «Clics» no es entero no negativo válido')), {
    text: 'En el archivo del periodo actual («Consultas.csv»), fila 7, «Clics» no es un número entero. Corrige esa casilla o vuelve a descargar el archivo.',
    periods: ['current'],
  });
  assert.match(tell('Archivo anterior, fila 3: la consulta no puede estar vacía').text, /^En el archivo del periodo anterior, fila 3, falta la búsqueda\.$/);
  assert.deepEqual(tell('Archivo anterior «a»: b».csv»: CSV vacío').periods, ['previous']);
  const missing = tell('Archivo anterior «Fechas.csv»: Faltan columnas obligatorias: consulta o página');
  assert.match(missing.text, /\(«Fechas\.csv»\), falta esta información: consulta o página\. Usa «Consultas\.csv» o «Páginas\.csv»/);
  assert.deepEqual(missing.periods, ['previous']);
  // Un periodo trae búsquedas y el otro, páginas.
  const mixed = tell('Los dos archivos deben traer lo mismo: el archivo anterior «Consultas.csv» trae búsquedas y el archivo actual «Páginas.csv» trae páginas');
  assert.match(mixed.text, /^El archivo del periodo anterior trae búsquedas y el del actual, páginas: así no se pueden comparar\. Elige el mismo/);
  assert.deepEqual(mixed.periods, ['previous', 'current']);
  assert.match(tell('Los dos archivos deben traer lo mismo: el archivo anterior trae búsquedas y páginas y el archivo actual trae búsquedas').text,
    /anterior trae búsquedas y páginas y el del actual, búsquedas:/);
  assert.deepEqual(tell('algo raro'), { text: 'No se han podido evaluar los informes: algo raro', periods: [] });
});

test('ningún mensaje del código del daemon se queda sin traducir', () => {
  const rust = read('crates/omabot-proto/src/search_report.rs').split('#[cfg(test)]\nmod tests')[0];
  const found = [...rust.matchAll(/CsvReportError\((?:format!\()?\s*"([^"]+)"/g)].map((match) => match[1])
    // `Archivo {source}: {}` envuelve a los que no dicen el archivo; «Falta la columna» no puede pasar tras reconocer la cabecera.
    .filter((message) => message !== 'Archivo {source}: {}' && !message.startsWith('Falta la columna'));
  assert.ok(found.length >= 12, `se han encontrado ${found.length}`);
  for (const template of found) {
    const named = template.replace('{source}', 'actual «x.csv»').replace('{line}', '3').replace('{row}', '3').replace('{name}', 'página')
      .replace('{column}', 'Clics').replace('{previous_label}', 'anterior «x.csv»').replace('{current_label}', 'actual «x.csv»')
      .replace('{before}', 'búsquedas').replace('{now}', 'páginas').replace('{}', 'clics');
    const message = /^(Archivo|Los dos archivos) /.test(named) ? named : `Archivo actual «x.csv»: ${named}`;
    assert.doesNotMatch(message, /[{}]/, `marca nueva sin sustituir: ${template}`);
    const { text, periods } = searchReportProblem(message);
    assert.doesNotMatch(text, /^No se han podido evaluar/, template);
    assert.ok(periods.length > 0, `no dice el archivo: ${template}`);
    // Sin traducir, el detalle saldría tal cual.
    const detail = /: (.+)$/.exec(message)?.[1];
    if (detail) assert.ok(!text.includes(detail), `sin traducir: ${template}`);
  }
});
