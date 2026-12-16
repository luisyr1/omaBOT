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
