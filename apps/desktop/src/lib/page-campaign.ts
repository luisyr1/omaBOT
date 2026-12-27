// Solo se reconocen tablas ya generadas por renderPageMarkdown. Así un ejemplo
// dentro de un bloque de código o una etiqueta escapada no crea un gráfico.
const HEADER = '<table><thead><tr><th scope="col">Métrica</th><th scope="col">Valor</th><th scope="col">Unidad</th></tr></thead><tbody>';

function count(text: string) {
  if (!/^(?:0|[1-9]\d*|[1-9]\d{0,2}(?:\.\d{3})+)$/.test(text)) return null;
  const value = Number(text.replaceAll('.', ''));
  return Number.isSafeInteger(value) ? value : null;
}

export function campaignChart(markup: string) {
  const start = markup.indexOf(HEADER);
  if (start < 0 || markup.indexOf('<table>') !== markup.lastIndexOf('<table>')) return null;
  const rows = markup.slice(start + HEADER.length, markup.indexOf('</tbody>', start));
  const metrics = new Map<string, string>();
  for (const row of rows.split('</tr>')) {
    if (!row) continue;
    const cells = row.match(/^<tr><td>([^<]*)<\/td><td>([^<]*)<\/td><td>([^<]*)<\/td>$/);
    if (!cells) return null;
    const [, name, value, unit] = cells;
    if (name !== 'Impresiones' && name !== 'Clics' && name !== 'Tasa de clics') continue;
    if (metrics.has(name) || unit !== (name === 'Tasa de clics' ? '%' : name.toLowerCase())) return null;
    metrics.set(name, value);
  }
  const clicks = count(metrics.get('Clics') ?? '');
  const base = metrics.get('Impresiones') ?? '';
  const impressions = count(base);
  if (clicks === null || (impressions === null && !['', '—', 'Sin dato'].includes(base))) return null;
  const reported = metrics.get('Tasa de clics');
  if (!impressions) {
    const warning = reported && !['—', 'Sin dato'].includes(reported)
      ? 'La tabla indica una tasa sin una base de impresiones válida.' : null;
    return { clicks, impressions, rate: null, label: 'Sin dato', warning };
  }
  if (clicks > impressions) return null;

  // Si el informe indica una tasa, respeta su precisión y evita contradecir la tabla.
  const rate = clicks * 100 / impressions;
  if (reported !== undefined) {
    if (!/^\d{1,3}(?:,\d{1,6})?$/.test(reported)) return null;
    // Redondea la fracción exacta a la escala publicada, con empates hacia arriba.
    const decimals = reported.split(',')[1]?.length ?? 0;
    const scaled = BigInt(clicks) * 100n * 10n ** BigInt(decimals);
    const denominator = BigInt(impressions);
    const rounded = (scaled + denominator / 2n) / denominator;
    if (BigInt(reported.replace(',', '')) !== rounded) return null;
  }
  const label = reported ?? rate.toLocaleString('es-ES', { maximumSignificantDigits: 6 });
  return { clicks, impressions, rate, label: label + ' %' };
}
