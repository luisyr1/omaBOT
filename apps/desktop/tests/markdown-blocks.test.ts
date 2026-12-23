// Citas, separadores y listas anidadas del Markdown. Todo pasa por el mismo escapado.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { renderMarkdown, renderPageMarkdown } from '../src/lib/markdown.ts';

test('una cita junta sus líneas y admite dentro lo mismo que un mensaje', () => {
  assert.equal(renderMarkdown('Dijo:\n> Uno\n> **dos**\nDespués'),
    '<p>Dijo:</p><blockquote><p>Uno<br><strong>dos</strong></p></blockquote><p>Después</p>');
  assert.equal(renderMarkdown('> a\n>\n> - x\n>> b'),
    '<blockquote><p>a</p><ul><li>x</li></ul><blockquote><p>b</p></blockquote></blockquote>');
  assert.equal(renderMarkdown('5 > 3 y a>b'), '<p>5 &gt; 3 y a&gt;b</p>');
  const code = renderMarkdown('> ```js\n> x > 1\n> ```', { chatCode: 'complete' });
  assert.match(code, /^<blockquote><div class="md-code-block">/);
  assert.match(code, /data-code="&quot;x &gt; 1\\n&quot;"/);
  assert.equal(renderMarkdown('```\n> literal\n---\n```'), '<pre><code>&gt; literal\n---</code></pre>');
});

test('tres guiones, asteriscos o subrayados separan; dos, no', () => {
  for (const rule of ['---', '***', '___', '- - -', '  -----  ']) {
    assert.equal(renderMarkdown(`a\n${rule}\nb`), '<p>a</p><hr><p>b</p>', rule);
  }
  assert.equal(renderMarkdown('- a\n* * *\n- b'), '<ul><li>a</li></ul><hr><ul><li>b</li></ul>');
  assert.equal(renderMarkdown('--'), '<p>--</p>');
  assert.equal(renderMarkdown('---x'), '<p>---x</p>');
  assert.match(renderMarkdown('| a | b |\n| --- | --- |\n| 1 | 2 |', { tables: true }), /<table>/);
});

test('las listas se anidan por su sangría, mezclan tipos y vuelven al nivel de arriba', () => {
  assert.equal(renderMarkdown('1. uno\n   - a\n     - b\n   - c\n2. dos'),
    '<ol><li>uno<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul></li><li>dos</li></ol>');
  assert.equal(renderMarkdown('- uno\n\n  3. tres\n  4. cuatro\n- dos'),
    '<ul><li>uno<ol start="3"><li>tres</li><li>cuatro</li></ol></li><li>dos</li></ul>');
  // Sin llegar a la columna del texto, es la misma lista.
  assert.equal(renderMarkdown('1. uno\n - a'), '<ol><li>uno</li><li>a</li></ol>');
  assert.match(renderMarkdown('- uno\n  ```sh\n  ls\n  ```\n  - a'), /<\/pre><ul><li>a<\/li><\/ul><\/li><\/ul>$/);
});

test('ni una cita ni una lista abren la puerta a HTML ni a enlaces no permitidos', () => {
  const attacks = ['<img src=x onerror=alert(1)>', '<script>alert(1)</script>', '</blockquote><iframe src=x>',
    '[x](javascript:alert(1))', '[x](data:text/html,<b>)', '![x](https://forja.example/x.png)', '&lt;b&gt;<b>', '" onclick="x'];
  for (const attack of attacks) {
    for (const src of [`> ${attack}`, `>> ${attack}`, `- a\n  - ${attack}`, `> - a\n>   1. ${attack}`, `---\n> ${attack}`]) {
      const html = renderMarkdown(src, { diagrams: true, tables: true, chatCode: 'complete' });
      for (const [tag, name, attributes] of html.matchAll(/<\/?([a-z0-9]+)([^>]*)>/g)) {
        assert.ok(['p', 'br', 'hr', 'ul', 'ol', 'li', 'blockquote'].includes(name), `${src}: ${tag}`);
        assert.equal(attributes, '', `${src}: ${tag}`);
      }
      assert.equal(html.split('<blockquote>').length, html.split('</blockquote>').length, src);
    }
  }
  // Las páginas siguen sin enlaces, también dentro de una cita o de una lista.
  assert.doesNotMatch(renderPageMarkdown('> https://ejemplo.test\n\n- a\n  - [x](https://ejemplo.test)'), /<a |href/);
  assert.match(renderMarkdown('> [x](https://ejemplo.test)'), /<blockquote><p><a class="md-link" href="https:\/\/ejemplo\.test"/);
});

test('una anidación hostil no agota la pila ni pierde texto', () => {
  const quotes = renderMarkdown('>'.repeat(50_000) + ' fondo');
  assert.ok(quotes.includes('fondo'));
  assert.ok(quotes.split('<blockquote>').length - 1 <= 8);
  const deep = Array.from({ length: 1500 }, (_, n) => `${' '.repeat(n * 2)}- P${n}-`).join('\n');
  const list = renderMarkdown(deep);
  assert.equal(list.split('<li>').length - 1, 1500);
  assert.ok(list.split('<ul>').length - 1 <= 9);
  assert.ok(renderMarkdown('-'.repeat(100_000) + ' '.repeat(100_000) + 'x').includes('x'));
});

test('mientras llega, cada corte enseña todo lo escrito', () => {
  const lines = ['> cita', '> - punto', '', '---', '1. uno', '   - dos', '     - tres', '2. cuatro'];
  for (let count = 1; count <= lines.length; count++) {
    const html = renderMarkdown(lines.slice(0, count).join('\n'), { chatCode: 'streaming' });
    for (const [word, at] of [['cita', 1], ['punto', 2], ['uno', 5], ['dos', 6], ['tres', 7], ['cuatro', 8]] as const) {
      assert.equal(html.split(word).length - 1, Number(at <= count), `${word}, corte ${count}`);
    }
  }
});

test('un importe o una versión no son un fichero que abrir', () => {
  assert.equal(renderMarkdown('Son 48.200 € en la 1.2.3', { filePaths: true }), '<p>Son 48.200 € en la 1.2.3</p>');
  assert.match(renderMarkdown('Mira ventas/2026.csv y 2026.csv', { filePaths: true }), /data-library-path="ventas\/2026\.csv".*data-library-path="2026\.csv"/);
});
