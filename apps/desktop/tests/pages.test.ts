import assert from 'node:assert/strict';
import { test } from 'node:test';
import { renderPageMarkdown } from '../src/lib/markdown.ts';
import { campaignChart } from '../src/lib/page-campaign.ts';
import { campaignPage } from './fixtures/page-campaign.ts';

test('la página solo genera etiquetas de presentación del renderizador Markdown', () => {
  const markup = renderPageMarkdown([
    '# **Resumen**',
    '- Antes <script>alert(1)</script>',
    '- <img src="https://ejemplo.invalid/pixel" onerror="alert(1)">',
    '- <svg onload="alert(1)"></svg>',
    '- &lt;iframe src=x&gt;',
    '- ![imagen](https://ejemplo.invalid/foto) [enlace](javascript:alert(1))',
    '- `README.md`',
    '```mermaid',
    'flowchart TD\nA-->B\n</code><script>alert(1)</script>',
    '```',
  ].join('\n'));
  assert.match(markup, /<p class="h"><strong>Resumen<\/strong><\/p>/);
  assert.match(markup, /&lt;img src=&quot;https:\/\/ejemplo\.invalid\/pixel/);
  assert.match(markup, /&amp;lt;iframe/);
  assert.match(markup, /<code>README.md<\/code>/);
  assert.match(markup, /<pre><code>flowchart TD/);
  assert.match(markup, /&lt;\/code&gt;&lt;script&gt;/);
  for (const [tag] of markup.matchAll(/<[^>]*>/g)) {
    assert.match(tag, /^(<\/?(?:p|strong|ul|li|pre|code)>|<p class="h">)$/, tag);
  }
});

const campaign = campaignPage('1.000', '50', '5');

test('la página muestra tablas de campaña accesibles sin dejar pasar HTML', () => {
  const markup = renderPageMarkdown(campaign);

  assert.match(markup, /Fuente: ventas\.csv, fila 2/);
  assert.match(markup, /role="region" aria-label="Tabla de la página" tabindex="0"/);
  assert.match(markup, /<th scope="col">Unidad<\/th>/);
  assert.match(markup, /<td>1\.000<\/td>/);
  assert.match(markup, /&lt;img src=x onerror=alert\(1\)&gt;/);
  assert.match(markup, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.doesNotMatch(markup, /<img|<script/);
});

test('el gráfico usa los recuentos de la tabla visible y conserva la procedencia', () => {
  const winter = renderPageMarkdown(campaignPage());
  assert.match(winter, /Fuente: ventas\.csv, fila 2\. Fecha: 2026-01-01/);
  assert.deepEqual(campaignChart(winter), { impressions: 1000, clicks: 40, rate: 4, label: '4,00 %' });
  const markup = renderPageMarkdown(campaign);
  assert.match(markup, /Fecha: 2026-01-01. Unidad: impresiones y clics/);
  assert.deepEqual(campaignChart(markup), { impressions: 1000, clicks: 50, rate: 5, label: '5 %' });
  const updated = campaignPage('1.000', '37', '3,7');
  assert.deepEqual(campaignChart(renderPageMarkdown(updated)),
    { impressions: 1000, clicks: 37, rate: 3.7, label: '3,7 %' });
});

test('el empate decimal de 107 clics sobre 4.000 impresiones redondea hacia arriba', () => {
  const chart = (rate: string) => campaignChart(renderPageMarkdown(campaignPage('4.000', '107', rate)));
  assert.equal(chart('2,68')?.label, '2,68 %');
  assert.equal(chart('2,67'), null);
});

test('cero clics tiene tasa cero solo si hay base', () => {
  const zero = campaignPage('1.000', '0', '0');
  assert.equal(campaignChart(renderPageMarkdown(zero))?.rate, 0);
  for (const base of ['0', '—', '']) {
    const source = campaignPage(base, '0', '—');
    const chart = campaignChart(renderPageMarkdown(source));
    assert.equal(chart?.rate, null);
    assert.equal(chart?.label, 'Sin dato');
    assert.equal(chart?.warning, null);
    const inconsistent = campaignChart(renderPageMarkdown(campaignPage(base, '0', '5')));
    assert.equal(inconsistent?.rate, null);
    assert.equal(inconsistent?.label, 'Sin dato');
    assert.match(inconsistent?.warning ?? '', /sin una base de impresiones/);
  }
});

test('el gráfico descarta ejemplos, datos ambiguos y contenido activo', () => {
  for (const source of [
    ['```', campaign, '```'].join('\n'),
    campaign + '\n\n' + campaign,
    campaign.replace('5 | %', '6 | %'),
    campaign.replace('1.000', '1.00'),
    campaign.replace('50 |', '50<img src="https://ejemplo.invalid/pixel"> |'),
    campaign.replace('50 |', '[50](file:///ejemplo) |'),
    campaign.replace('50 |', '1e500 |'),
    campaign.replace('50 |', '9007199254740992 |'),
  ]) {
    const markup = renderPageMarkdown(source);
    assert.equal(campaignChart(markup), null);
    assert.doesNotMatch(markup, /<(?:a |button|script|img|iframe|svg)/);
  }
});
