// Evaluación de informes de búsqueda (#920). Las reglas son del daemon (`search_report_evaluate`,
// con omabot_proto::search_report): aquí solo se comprueba lo que se envía y se explica lo que
// devuelve, en palabras de quien lleva el marketing.

import { formatKiB, plural } from './contacts-review.ts';

/** `value`: hay cifra; `no_base`: no hay con qué comparar (antes era cero); `missing`: falta el dato. */
export type MetricValue = { estado: 'value'; valor: number } | { estado: 'no_base' } | { estado: 'missing' };

export interface PeriodMetrics {
  clicks: number | null;
  impressions: number | null;
  ctr: MetricValue;
  /** Filas del CSV de las que sale. Vacío: la combinación no está en ese archivo. */
  sources: { source: string; rows: number[] }[];
  duplicate_rows: number[];
}

/** Dispositivo y país; `null` si el CSV no trae esa columna. */
export interface SearchSegment { device: string | null; country: string | null }

export interface SearchComparison {
  /** `null`: el archivo no traía esa columna. Search Console descarga búsquedas y páginas por separado. */
  key: SearchSegment & { query: string | null; page: string | null };
  previous: PeriodMetrics;
  current: PeriodMetrics;
  ctr_change_points: MetricValue;
  clicks_change_relative: MetricValue;
  small_sample: boolean;
  high_volume_low_ctr: boolean;
  clicks_decline: boolean;
}

export interface QueryCompetition extends SearchSegment { query: string; pages: string[] }

export interface SearchEvaluation {
  report: {
    comparisons: SearchComparison[];
    /** Antes del recorte a 500. */
    total_comparisons: number;
    possible_internal_competition: QueryCompetition[];
    /** Solo se puede saber con búsquedas y páginas juntas. Un daemon anterior las exigía y no lo dice. */
    competition_available?: boolean;
  };
  unevaluated_segments: SearchSegment[];
}

export interface SearchReportInput {
  previous: { name: string; csv: string };
  current: { name: string; csv: string };
  smallSample: number;
  volume: number;
}

/** Petición del protocolo. */
export const searchReportRequest = (input: SearchReportInput) => ({
  type: 'search_report_evaluate',
  previous_name: input.previous.name,
  previous_csv: input.previous.csv,
  current_name: input.current.name,
  current_csv: input.current.csv,
  small_sample_threshold: input.smallSample,
  volume: input.volume,
});

/** Igual que `MAX_SEARCH_REPORT_BYTES` del daemon: los dos CSV juntos, en UTF-8. */
export const MAX_SEARCH_REPORT_BYTES = 512 * 1024;
/** Igual que `DECLINE_MIN_CLICKS` y `DECLINE_MIN_RELATIVE` del daemon. */
export const DECLINE_CLICKS = 5;
export const DECLINE_PERCENT = 20;

export const DEFAULT_SMALL_SAMPLE = 100;
export const DEFAULT_VOLUME = 1000;

/** Aviso si los dos juntos no caben; `null` si caben. */
export function searchSizeProblem(bytes: number): string | null {
  return bytes <= MAX_SEARCH_REPORT_BYTES ? null
    : `Los dos archivos juntos ocupan ${formatKiB(bytes)} y el máximo es ${formatKiB(MAX_SEARCH_REPORT_BYTES)}. `
      + 'Exporta un periodo más corto o menos filas.';
}

/** Aviso si un umbral no vale; `null` si vale. Un campo vacío llega como `null` o `undefined`. */
export function thresholdProblem(value: unknown): string | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? null
    : 'Escribe un número entero, sin decimales, de 0 en adelante.';
}

// ── Cifras ──

export const amount = (value: number) => value.toLocaleString('es-ES', { useGrouping: true });

const signed = (value: number, digits = 0) =>
  value.toLocaleString('es-ES', { maximumFractionDigits: digits, signDisplay: 'exceptZero' }).replace('-', '−');

/** ¿Está la combinación en ese archivo? */
export const inFile = (period: PeriodMetrics) => period.sources.length > 0;

/** Una cifra de un periodo. Lo que falta se dice: nunca se enseña como cero. */
export function figure(period: PeriodMetrics, value: number | null): string {
  if (!inFile(period)) return 'no aparece';
  return value === null ? 'sin dato' : amount(value);
}

/** Clics por cada 100 veces que se vio (el CTR, sin nombrarlo). */
export function clicksPerHundred(period: PeriodMetrics): string {
  if (!inFile(period)) return 'no aparece';
  switch (period.ctr.estado) {
    case 'value': return (period.ctr.valor * 100).toLocaleString('es-ES', { maximumFractionDigits: 1 });
    case 'no_base': return 'no se vio';
    case 'missing': return 'sin dato';
  }
}

/** Cuánto cambian los clics; vacío si la fila solo está en un archivo (ya se dice aparte). */
export function clicksChange(row: SearchComparison): string {
  if (!inFile(row.previous) || !inFile(row.current)) return '';
  const change = row.clicks_change_relative;
  if (change.estado === 'value') return `${signed(change.valor * 100)} %`;
  if (change.estado === 'no_base') return row.current.clicks ? 'antes no tenía clics' : 'sigue sin clics';
  return 'no se puede comparar';
}

/** «2 de cada 100», «4 de cada 1.000». */
export function oneIn(rate: number): string {
  if (rate <= 0) return 'ninguna';
  if (rate >= 0.01) return `${Math.round(rate * 100)} de cada 100`;
  if (rate >= 0.001) return `${Math.round(rate * 1000)} de cada 1.000`;
  return 'menos de 1 de cada 1.000';
}

// ── Qué le pasa a cada fila ──

export const flagged = (row: SearchComparison) => row.clicks_decline || row.high_volume_low_ctr;

export type Signal = { kind: 'decline' | 'ignored' | 'small' | 'only_one'; title: string; text: string };

/** Lo que le pasa a una fila, de más a menos importante; vacío si no hay nada que contar. */
export function signals(row: SearchComparison): Signal[] {
  const list: Signal[] = [];
  if (row.clicks_decline) {
    const lost = (row.previous.clicks ?? 0) - (row.current.clicks ?? 0);
    list.push({ kind: 'decline', title: 'Pierde clics', text: `${plural(lost, 'clic', 'clics')} menos que antes.` });
  }
  if (row.high_volume_low_ctr) {
    const rate = row.current.ctr.estado === 'value' ? oneIn(row.current.ctr.valor) : null;
    list.push({
      kind: 'ignored', title: 'Se ve mucho y se pulsa poco',
      text: rate === 'ninguna' ? 'No se ha pulsado ninguna de las veces que salió.' : rate ? `Se pulsa ${rate} veces que sale.` : 'Se pulsa menos de lo normal.',
    });
  }
  if (!inFile(row.previous) && inFile(row.current)) {
    list.push({ kind: 'only_one', title: 'Solo sale ahora', text: 'No está en el archivo anterior.' });
  } else if (inFile(row.previous) && !inFile(row.current)) {
    list.push({ kind: 'only_one', title: 'Solo salía antes', text: 'No está en el archivo actual: puede haber caído o estar recortada la exportación.' });
  }
  if (row.small_sample) list.push({ kind: 'small', title: 'Pocos datos', text: 'Se vio muy poco: el cambio puede ser casualidad.' });
  return list;
}

const DEVICES: Record<string, string> = { mobile: 'Móvil', desktop: 'Ordenador', tablet: 'Tableta' };

/** «Móvil · España»; vacío si el CSV no trae dispositivo ni país. */
export function segmentLabel(segment: SearchSegment): string {
  const device = segment.device === null ? null
    : segment.device ? DEVICES[segment.device.toLowerCase()] ?? segment.device : 'dispositivo sin indicar';
  const country = segment.country === null ? null : segment.country || 'país sin indicar';
  return [device, country].filter((part) => part !== null).join(' · ');
}

/** Qué trae el informe: solo búsquedas, solo páginas o las dos en cada fila. */
export type SearchContent = 'queries' | 'pages' | 'both';

export function reportContent(result: SearchEvaluation): SearchContent {
  const key = result.report.comparisons[0]?.key;
  if (!key || (key.query != null && key.page != null)) return 'both';
  return key.query != null ? 'queries' : 'pages';
}

export const CONTENT_TITLE: Record<SearchContent, string> = { queries: 'Búsquedas', pages: 'Páginas', both: 'Búsquedas y páginas' };
export const CONTENT_COLUMN: Record<SearchContent, string> = { queries: 'Búsqueda', pages: 'Página', both: 'Búsqueda y página' };

export const competitionKnown = (result: SearchEvaluation) => result.report.competition_available !== false;

/** Cómo se llama una fila y, si trae las dos cosas, su página debajo. */
export function rowName({ key }: SearchComparison): { title: string; page: string | null } {
  return key.query != null ? { title: key.query, page: key.page ?? null } : { title: key.page ?? '', page: null };
}

// ── Filtro y orden ──

export type SearchFilter = 'flagged' | 'decline' | 'ignored' | 'only_one' | 'small' | 'all';

export const SEARCH_FILTERS: { id: SearchFilter; label: string }[] = [
  { id: 'flagged', label: 'Para revisar' },
  { id: 'decline', label: 'Pierden clics' },
  { id: 'ignored', label: 'Se ven mucho y se pulsan poco' },
  { id: 'only_one', label: 'Solo en un periodo' },
  { id: 'small', label: 'Con pocos datos' },
  { id: 'all', label: 'Todas' },
];

export function filterComparisons(rows: readonly SearchComparison[], filter: SearchFilter): SearchComparison[] {
  return rows.filter((row) => {
    switch (filter) {
      case 'flagged': return flagged(row);
      case 'decline': return row.clicks_decline;
      case 'ignored': return row.high_volume_low_ctr;
      case 'only_one': return inFile(row.previous) !== inFile(row.current);
      case 'small': return row.small_sample;
      case 'all': return true;
    }
  });
}

export type SearchOrder = 'priority' | 'lost' | 'seen' | 'query';

export const SEARCH_ORDERS: { id: SearchOrder; label: string }[] = [
  { id: 'priority', label: 'Lo más importante primero' },
  { id: 'lost', label: 'Más clics perdidos' },
  { id: 'seen', label: 'Más vistas ahora' },
  { id: 'query', label: 'De la A a la Z' },
];

/** `null` va siempre al final: no saber no es cero. */
function descending(a: number | null, b: number | null) {
  if (a === null || b === null) return Number(a === null) - Number(b === null);
  return b - a;
}

/** «Lo más importante» es el orden del daemon, con las señaladas delante. */
export function orderComparisons(rows: readonly SearchComparison[], order: SearchOrder): SearchComparison[] {
  const lost = ({ previous, current }: SearchComparison) =>
    previous.clicks === null || current.clicks === null ? null : previous.clicks - current.clicks;
  return [...rows].sort((a, b) => {
    switch (order) {
      case 'priority': return Number(flagged(b)) - Number(flagged(a));
      case 'lost': return descending(lost(a), lost(b));
      case 'seen': return descending(a.current.impressions, b.current.impressions);
      case 'query': return (a.key.query ?? '').localeCompare(b.key.query ?? '', 'es') || (a.key.page ?? '').localeCompare(b.key.page ?? '', 'es');
    }
  });
}

/** Páginas que compiten por una búsqueda, juntando los dispositivos y países en los que pasa. */
export function groupCompetition(list: readonly QueryCompetition[]): { query: string; pages: string[]; segments: string[] }[] {
  const groups = new Map<string, { query: string; pages: string[]; segments: string[] }>();
  for (const item of list) {
    const key = JSON.stringify([item.query, item.pages]);
    const group = groups.get(key) ?? { query: item.query, pages: item.pages, segments: [] };
    const segment = segmentLabel(item);
    if (segment) group.segments.push(segment);
    groups.set(key, group);
  }
  return [...groups.values()];
}

/** Nombres separados por comas, con tope. */
export function shortList(names: readonly string[], max = 5): string {
  return names.length <= max ? names.join(', ') : `${names.slice(0, max).join(', ')} y ${names.length - max} más`;
}

/** Aviso de recorte del daemon; `null` si está todo. */
export function truncationNotice(result: SearchEvaluation): string | null {
  const { comparisons, total_comparisons: total } = result.report;
  if (total <= comparisons.length) return null;
  const what = { queries: 'búsquedas', pages: 'páginas', both: 'combinaciones de búsqueda y página' }[reportContent(result)];
  return `Hay ${amount(total)} ${what}, y aquí salen ${amount(comparisons.length)}: `
    + (comparisons.every(flagged)
      ? 'todas son para revisar y puede haber más. Compara un periodo más corto para verlas.'
      : 'están todas las que conviene revisar y, después, las que más cambian en clics.');
}

/** Resumen para anunciar al terminar. */
export function searchSummary(result: SearchEvaluation): string {
  const review = result.report.comparisons.filter(flagged).length;
  const compete = groupCompetition(result.report.possible_internal_competition).length;
  return `Listo: ${plural(review, 'fila para revisar', 'filas para revisar')} de ${amount(result.report.total_comparisons)}`
    + (competitionKnown(result) ? ` y ${plural(compete, 'búsqueda', 'búsquedas')} con varias páginas tuyas.`
      : '. Con estos archivos no se puede saber si varias páginas tuyas compiten.')
    + ' No se ha guardado nada.';
}

// ── Errores ──

export type SearchPeriod = 'previous' | 'current';
/** Qué pasa y en qué archivos; `periods` vacío si no es de ninguno en concreto. */
export interface SearchProblem { text: string; periods: SearchPeriod[] }

const COLUMNS_HELP = 'Usa «Consultas.csv» o «Páginas.csv» tal como salen de Search Console, sin quitar columnas.';

/** Lo que le pasa a un archivo, para seguir a «En el archivo del periodo …». */
function fileProblem(detail: string): string {
  const missing = /^Faltan columnas obligatorias: (.+)$/s.exec(detail);
  if (missing) return `falta esta información: ${missing[1]}. ${COLUMNS_HELP}`;
  const number = /^«(.+)» no es (entero|un porcentaje)/s.exec(detail);
  if (number?.[2] === 'entero') return `«${number[1]}» no es un número entero. Corrige esa casilla o vuelve a descargar el archivo.`;
  if (number) return `«${number[1]}» no es un porcentaje. Corrige esa casilla o vuelve a descargar el archivo.`;
  const empty = /^la (consulta|página) no puede estar vacía$/.exec(detail);
  if (empty) return `falta la ${empty[1] === 'consulta' ? 'búsqueda' : 'página'}.`;
  if (/número de columnas/.test(detail)) return 'hay más o menos columnas que en la cabecera. Vuelve a descargarlo y no lo edites.';
  if (/superan/.test(detail)) return 'hay más clics que apariciones, y eso no puede ser. Comprueba que las columnas no estén cambiadas.';
  if (/desbordamiento/.test(detail)) return 'hay cifras demasiado grandes para ser reales. Vuelve a descargarlo.';
  if (detail === 'CSV vacío') return 'no hay nada. Vuelve a descargarlo.';
  if (/comillas sin cerrar/.test(detail)) return 'hay unas comillas sin cerrar: está cortado o dañado. Vuelve a descargarlo.';
  const twice = /^Cabecera duplicada: (.+)$/s.exec(detail);
  if (twice) return `la columna «${twice[1]}» está dos veces. Deja solo una.`;
  return `${detail}.`;
}

/** Traduce el rechazo del daemon a qué pasa, dónde y qué hacer. Lo que no se conoce se enseña tal cual. */
export function searchReportProblem(reason: unknown): SearchProblem {
  const raw = (reason instanceof Error ? reason.message : String(reason)).replace(/^Error:\s*/, '').trim();
  const file = /^Archivo (anterior|actual)(?: «(.*?)»)?(?:, fila (\d+))?: (.+)$/s.exec(raw);
  if (file) {
    const [, period, name, row, detail] = file;
    return {
      text: `En el archivo del periodo ${period}${name ? ` («${name}»)` : ''}${row ? `, fila ${row}` : ''}, ${fileProblem(detail)}`,
      periods: [period === 'anterior' ? 'previous' : 'current'],
    };
  }
  const both: SearchPeriod[] = ['previous', 'current'];
  if (/^Los dos archivos deben traer lo mismo: /.test(raw)) {
    const content = '(búsquedas y páginas|búsquedas|páginas)';
    const found = new RegExp(` trae ${content} y el archivo actual.* trae ${content}$`, 's').exec(raw);
    return {
      text: `${found ? `El archivo del periodo anterior trae ${found[1]} y el del actual, ${found[2]}` : 'Cada archivo trae una cosa distinta'}: `
        + 'así no se pueden comparar. Elige el mismo de las dos descargas: «Consultas.csv» en los dos o «Páginas.csv» en los dos.',
      periods: both,
    };
  }
  if (/mismas columnas de dispositivo y país/.test(raw)) {
    return { text: 'Un archivo trae el dispositivo o el país y el otro no. Descarga los dos con las mismas columnas.', periods: both };
  }
  if (/límite conjunto/.test(raw)) return { text: `${raw}. Exporta un periodo más corto o menos filas.`, periods: [] };
  if (/unknown variant/.test(raw)) return { text: 'El servicio de omaBOT es anterior a esta pantalla. Actualízalo y vuelve a intentarlo.', periods: [] };
  return { text: `No se han podido evaluar los informes: ${raw}`, periods: [] };
}
