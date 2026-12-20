import assert from 'node:assert/strict';
import { test } from 'node:test';
import { renderPageMarkdown } from '../src/lib/markdown.ts';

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

test('la página muestra tablas de campaña accesibles sin dejar pasar HTML', () => {
  const markup = renderPageMarkdown([
    '# Campaña de ejemplo',
    'Fuente: CSV sintético de #917, filas 1–2. Fecha: 2026-01-01. Unidad: impresiones y clics.',
    '',
    '| Métrica | Valor | Unidad |',
    '| --- | ---: | --- |',
    '| Impresiones | 1.000 | impresiones |',
    '| Clics | 50 | clics |',
    '| Tasa de clics | 5 | % |',
    '| Dato hostil | <img src=x onerror=alert(1)> | texto |',
    '',
    '<script>alert(1)</script>',
  ].join('\n'));

  assert.match(markup, /Fuente: CSV sintético de #917, filas 1–2/);
  assert.match(markup, /role="region" aria-label="Tabla de la página" tabindex="0"/);
  assert.match(markup, /<th scope="col">Unidad<\/th>/);
  assert.match(markup, /<td>1\.000<\/td>/);
  assert.match(markup, /&lt;img src=x onerror=alert\(1\)&gt;/);
  assert.match(markup, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.doesNotMatch(markup, /<img|<script/);
});
