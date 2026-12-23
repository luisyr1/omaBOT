<script lang="ts">
  import SearchReportReview from '../../src/lib/SearchReportReview.svelte';
  import { api } from '../../src/lib/api';
  import type { MetricValue, PeriodMetrics, SearchComparison, SearchEvaluation, SearchReportInput } from '../../src/lib/search-report';

  // Puente de prueba con datos ficticios: respuestas fijas con la forma de `search_report_evaluated`.
  // Las reglas son del daemon y no se repiten aquí: las marcas van puestas a mano.
  const site = 'https://tienda.example';
  const period = (source: string, clicks: number | null, impressions: number | null): PeriodMetrics => ({
    clicks, impressions, sources: [{ source, rows: [2] }], duplicate_rows: [],
    ctr: clicks === null || impressions === null ? { estado: 'missing' }
      : impressions === 0 ? { estado: 'no_base' } : { estado: 'value', valor: clicks / impressions },
  });
  const absent: PeriodMetrics = { clicks: null, impressions: null, sources: [], duplicate_rows: [], ctr: { estado: 'missing' } };
  type Pair = [number | null, number | null] | null;
  function row(query: string, page: string, before: Pair, after: Pair, extra: Partial<SearchComparison> = {}, device = 'MOBILE'): SearchComparison {
    const previous = before ? period('antes.csv', ...before) : absent;
    const current = after ? period('ahora.csv', ...after) : absent;
    const change: MetricValue = previous.clicks === null || current.clicks === null ? { estado: 'missing' }
      : previous.clicks === 0 ? { estado: 'no_base' } : { estado: 'value', valor: (current.clicks - previous.clicks) / previous.clicks };
    const points: MetricValue = previous.ctr.estado === 'value' && current.ctr.estado === 'value'
      ? { estado: 'value', valor: (current.ctr.valor - previous.ctr.valor) * 100 } : { estado: 'missing' };
    return { key: { query, page: site + page, device, country: 'España' }, previous, current, ctr_change_points: points,
      clicks_change_relative: change, small_sample: false, high_volume_low_ctr: false, clicks_decline: false, ...extra };
  }
  const base: SearchEvaluation = {
    report: {
      comparisons: [
        row('zapatillas de correr', '/correr', [420, 9800], [260, 9400], { clicks_decline: true }),
        row('regalos originales', '/blog/ideas-de-regalo-para-todo-el-ano', [31, 12400], [28, 14200], { high_volume_low_ctr: true }),
        row('botas de montaña', '/montana/botas', [90, 2600], [40, 5100], { clicks_decline: true, high_volume_low_ctr: true }, 'DESKTOP'),
        row('mochila ligera', '/mochilas', [55, 1800], [88, 2300]),
        row('calcetines térmicos', '/calcetines', null, [12, 640]),
        row('gorra azul', '/gorras/azul', [9, 300], null),
        row('cordones', '/cordones', [2, 60], [1, 40], { small_sample: true }),
        row('bastones', '/bastones', [0, 500], [14, 700]),
        row('plantillas', '/plantillas', [null, 800], [6, 900]),
        row('envíos', '/envios', [0, 0], [0, 0], { small_sample: true }),
      ],
      total_comparisons: 10,
      competition_available: true,
      possible_internal_competition: [
        { query: 'botas de montaña', device: 'MOBILE', country: 'España', pages: [`${site}/montana/botas`, `${site}/blog/elegir-botas`] },
        { query: 'botas de montaña', device: 'DESKTOP', country: 'España', pages: [`${site}/montana/botas`, `${site}/blog/elegir-botas`] },
      ],
    },
    unevaluated_segments: [{ device: 'TABLET', country: 'España' }],
  };
  const plain: SearchEvaluation = { report: { ...base.report, comparisons: base.report.comparisons.slice(3, 5), total_comparisons: 2, possible_internal_competition: [] }, unevaluated_segments: [] };
  const many: SearchEvaluation = { report: { total_comparisons: 1240, possible_internal_competition: Array.from({ length: 8 }, (_, i) => ({ query: `búsqueda ${i}`, device: null, country: null, pages: [`${site}/a${i}`, `${site}/b${i}`] })),
    comparisons: Array.from({ length: 500 }, (_, i) => row(`búsqueda ${i}`, `/pagina-${i}`, [40, 900], [i < 3 ? 10 : 38, 900], { clicks_decline: i < 3 })) }, unevaluated_segments: [] };

  // Lo que devuelve la descarga normal de Search Console: solo búsquedas o solo páginas, sin dispositivo ni país.
  const single = (kind: 'query' | 'page'): SearchEvaluation => {
    const comparisons = base.report.comparisons.map((item) => ({ ...item, key: {
      query: kind === 'query' ? item.key.query : null, page: kind === 'page' ? item.key.page : null, device: null, country: null,
    } }));
    return { report: { comparisons, total_comparisons: comparisons.length, possible_internal_competition: [], competition_available: false }, unevaluated_segments: [] };
  };
  const replies = { base, plain, many, queries: single('query'), pages: single('page') };

  const requests: SearchReportInput[] = [];
  const sent: string[] = [];
  let reply = base;
  let failure: string | null = null;
  const waiting: (() => void)[] = [];
  let hold = false;
  api.evaluateSearchReport = async (input) => {
    requests.push(input);
    const answer = reply;
    const rejected = failure;
    if (hold) await new Promise<void>((resolve) => waiting.push(resolve));
    if (rejected) throw rejected;
    return answer;
  };
  api.sendMessage = async (_channel, text) => { sent.push(text); throw new Error('no se envía nada en esta prueba'); };
  let open = $state(true);
  Object.assign(window, { __searchTest: {
    requests, sent,
    use(name: keyof typeof replies) { reply = replies[name]; failure = null; },
    fail(message: string) { failure = message; },
    hold(on: boolean) { hold = on; },
    /** Suelta la respuesta más antigua que esté esperando. */
    release() { waiting.shift()?.(); },
  } });
</script>

<!-- Como en Páginas: la app no desplaza el documento, sino su panel. -->
<div style="height: 100vh; overflow: auto; padding: 0 20px;">
  {#if open}<SearchReportReview onclose={() => (open = false)} />{:else}<p id="search-closed">Cerrado.</p>{/if}
</div>
