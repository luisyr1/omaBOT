import assert from 'node:assert/strict';
import { test } from 'node:test';
import { renderMarkdown, renderPageMarkdown, installCodeCopyHandler } from '../src/lib/markdown.ts';
import { highlightCode, MAX_HIGHLIGHT_LENGTH } from '../src/lib/code-highlight.ts';

const block = (language: string, code: string) => '\x60\x60\x60' + language + '\n' + code + '\n\x60\x60\x60';
const complete = { chatCode: 'complete' } as const;

function assertStreamingPrefixes(source: string, tokens: readonly string[], label: string) {
  const lines = source.split('\n');
  for (let count = 1; count <= lines.length; count++) {
    const partial = renderMarkdown(lines.slice(0, count).join('\n'), { chatCode: 'streaming' });
    for (const token of tokens) {
      const sourceAt = lines.findIndex((line) => line.includes(token));
      if (sourceAt < count) assert.ok(partial.includes(token), `${label}, corte ${count}: ${token}`);
    }
  }
}

test('una valla larga conserva las vallas interiores cortas y deja prosa después del cierre', () => {
  const source = '\x60\x60\x60\x60js\nconst x = 1;\n\x60\x60\x60\nconst y = 2;\n\x60\x60\x60\x60\nDespués.';
  assert.equal(renderPageMarkdown(source), '<pre><code>const x = 1;\n\x60\x60\x60\nconst y = 2;</code></pre><p>Después.</p>');
  const chat = renderMarkdown(source, complete);
  assert.match(chat, /md-code-keyword">const<\/span> y/);
  assert.ok(chat.endsWith('<p>Después.</p>'));
});

test('una valla sangrada y su párrafo siguen dentro del punto, y la lista conserva su inicio', () => {
  const source = [
    '4. Para omaBOT del todo.',
    '5. Desde la carpeta del proyecto, guarda la copia:',
    '   ```sh',
    '      python3 scripts/base-datos.py guardar --datos "$PWD/data/dev/state" --destino "$HOME/omabot-respaldo-v49"',
    '   ```',
    '   La carpeta de destino no debe existir antes. Si tus datos no están en data/dev/state, cambia esa ruta.',
    '6. Solo si termina sin errores, arranca omaBOT como siempre.',
  ].join('\n');
  const html = renderMarkdown(source, { tables: true, chatCode: 'complete' });
  const secondItem = html.indexOf('<li>Desde la carpeta del proyecto');
  const block = html.indexOf('<div class="md-code-block">', secondItem);
  const paragraph = html.indexOf('<p>La carpeta de destino', block);
  const thirdItem = html.indexOf('<li>Solo si termina', paragraph);
  assert.match(html, /^<ol start="4">/);
  assert.ok(secondItem >= 0 && block > secondItem && paragraph > block && thirdItem > paragraph);
  assert.match(html.slice(secondItem, thirdItem), /<pre tabindex="0" aria-label="Bloque de código"><code>\s+python3 scripts\/base-datos\.py/);
  const copyAttribute = html.slice(block, paragraph).match(/data-code="([^"]*)"/)?.[1];
  assert.ok(copyAttribute);
  const decodedCopy = copyAttribute.replace(/&(quot|lt|gt|amp);/g, (_, key) => ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot']!);
  assert.equal(JSON.parse(decodedCopy), '   python3 scripts/base-datos.py guardar --datos "$PWD/data/dev/state" --destino "$HOME/omabot-respaldo-v49"\n');
  assert.match(html, /<li>Solo si termina sin errores, arranca omaBOT como siempre\.<\/li><\/ol>$/);
  assert.equal((html.match(/<ol\b/g) ?? []).length, 1);
});

test('una lista admite varios bloques en un punto y un bloque streaming sin cierre', () => {
  const source = '9. Pasos:\n   ```txt\n   primero\n   ```\n   ```txt\n   <seguro>\n   ```';
  const html = renderMarkdown(source, { chatCode: 'complete' });
  assert.match(html, /^<ol start="9"><li>Pasos:<div class="md-code-block">/);
  assert.equal((html.match(/class="md-code-block"/g) ?? []).length, 2);
  assert.doesNotMatch(html, /<seguro>/);
  assert.match(html, /&lt;seguro&gt;/);
  assert.ok(html.endsWith('</li></ol>'));

  const streaming = renderMarkdown('5. Ejecuta:\n   ```sh\n      echo <seguro>', { chatCode: 'streaming' });
  assert.match(streaming, /^<ol start="5"><li>Ejecuta:<pre tabindex="0" aria-label="Bloque de código"><code>\s+echo &lt;seguro&gt;<\/code><\/pre><\/li><\/ol>$/);
  assert.doesNotMatch(streaming, /md-copy|<seguro>/);

  const nextItem = renderMarkdown('5. Ejecuta:\n   ```sh\n      echo parcial\n6. Punto exterior.', { chatCode: 'streaming' });
  assert.match(nextItem, /<pre[^>]*><code>\s+echo parcial<\/code><\/pre><\/li><li>Punto exterior\.<\/li><\/ol>$/);
  assert.doesNotMatch(nextItem.match(/<pre[^>]*>[\s\S]*?<\/pre>/)?.[0] ?? '', /Punto exterior/);

  const nextParagraph = renderMarkdown('5. Ejecuta:\n   ```sh\n      echo parcial\nPárrafo exterior.', { chatCode: 'streaming' });
  assert.match(nextParagraph, /<pre[^>]*><code>\s+echo parcial<\/code><\/pre><\/li><\/ol><p>Párrafo exterior\.<\/p>$/);
  assert.doesNotMatch(nextParagraph.match(/<pre[^>]*>[\s\S]*?<\/pre>/)?.[0] ?? '', /Párrafo exterior/);

  const mixedIndent = renderMarkdown('5. Ejecuta:\n   ```sh\n  echo dos espacios\n   ```\n6. Punto siguiente.', { chatCode: 'complete' });
  assert.match(mixedIndent, /<pre[^>]*><code>  echo dos espacios<\/code><\/pre>/);
  assert.match(mixedIndent, /<button[^>]*data-code="([^"]*)"/);
  const mixedCopy = mixedIndent.match(/data-code="([^"]*)"/)?.[1];
  assert.ok(mixedCopy);
  const mixedCopyDecoded = mixedCopy.replace(/&(quot|lt|gt|amp);/g, (_, key) => ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot']!);
  assert.equal(JSON.parse(mixedCopyDecoded), '  echo dos espacios\n');
  assert.match(mixedIndent, /<\/li><li>Punto siguiente\.<\/li><\/ol>$/);
});

test('sin bloques dentro de listas, el HTML coincide con main', () => {
  // Salidas de main para mensajes sin bloques de código dentro de listas.
  const baseline = [
    ['1. primero\n2. segundo', '<ol><li>primero</li><li>segundo</li></ol>', ['primero', 'segundo']],
    ['- padre\n  - hijo\n    - nieto', '<ul><li>padre</li><li>hijo</li><li>nieto</li></ul>', ['padre', 'hijo', 'nieto']],
    ['\t- hijo\n- padre\n\t- nieto', '<ul><li>hijo</li><li>padre</li><li>nieto</li></ul>', ['hijo', 'padre', 'nieto']],
    ['- punto\n\ttexto normal\n\n\totro párrafo', '<ul><li>punto</li></ul><p>\ttexto normal</p><p>\totro párrafo</p>', ['punto', 'texto normal', 'otro párrafo']],
    ['texto normal\ncontinúa aquí', '<p>texto normal<br>continúa aquí</p>', ['texto normal', 'continúa aquí']],
    ['```txt\nbloque suelto\n```', '<div class="md-code-block"><div class="md-code-tools"><button type="button" class="md-copy" data-code="&quot;bloque suelto\\n&quot;" aria-label="Copiar código">Copiar</button><span role="status"></span></div><pre tabindex="0" aria-label="Bloque de código"><code>bloque suelto</code></pre></div>', ['bloque suelto']],
  ] as const;
  for (const [source, expected, tokens] of baseline) {
    assert.equal(renderMarkdown(source, complete), expected, source);
    assertStreamingPrefixes(source, tokens, source);
  }
});

test('las vallas en listas miden tabuladores por columnas y copian el código sin perder sangría', () => {
  const examples = [
    {
      label: 'tabulador',
      source: '-\tTabulador\n\t```sh\n\t\tCONTENIDO-TAB\n\t```\n  - Siguiente',
      code: '\tCONTENIDO-TAB\n',
      tokens: ['Tabulador', 'CONTENIDO-TAB', 'Siguiente'],
    },
    {
      label: 'dos espacios',
      source: '- Dos espacios\n  ```sh\n  CONTENIDO-DOS\n  ```\n  - Siguiente',
      code: 'CONTENIDO-DOS\n',
      tokens: ['Dos espacios', 'CONTENIDO-DOS', 'Siguiente'],
    },
    {
      label: 'tres espacios',
      source: '5. Tres espacios\n   ```sh\n   CONTENIDO-TRES\n   ```\n6. Siguiente',
      code: 'CONTENIDO-TRES\n',
      tokens: ['Tres espacios', 'CONTENIDO-TRES', 'Siguiente'],
    },
    {
      label: 'cuatro espacios',
      source: '5. Cuatro espacios\n    ```sh\n    CONTENIDO-CUATRO\n    ```\n6. Siguiente',
      code: ' CONTENIDO-CUATRO\n',
      tokens: ['Cuatro espacios', 'CONTENIDO-CUATRO', 'Siguiente'],
    },
  ] as const;

  for (const example of examples) {
    const html = renderMarkdown(example.source, complete);
    assert.match(html, /<pre[^>]*><code>[\s\S]*CONTENIDO-/, example.label);
    const encoded = html.match(/data-code="([^"]*)"/)?.[1];
    assert.ok(encoded, example.label);
    const decoded = encoded.replace(/&(quot|lt|gt|amp);/g, (_, key) => ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot']!);
    assert.equal(JSON.parse(decoded), example.code, example.label);

    assertStreamingPrefixes(example.source, example.tokens, example.label);
  }
});

test('una valla abierta no toma el cierre de una viñeta siguiente más sangrada', () => {
  const source = [
    '5. Primer punto:',
    '   ```sh',
    '      CODIGO-PRIMERO',
    '  - Segundo punto:',
    '    ```sh',
    '      CODIGO-SEGUNDO',
    '    ```',
  ].join('\n');
  const html = renderMarkdown(source, complete);
  const firstItem = html.indexOf('<li>Primer punto:');
  const firstBlock = html.indexOf('<pre tabindex="0"', firstItem);
  const secondItem = html.indexOf('<li>Segundo punto:');
  const secondBlock = html.indexOf('<div class="md-code-block">', secondItem);
  const secondPre = html.indexOf('<pre tabindex="0"', secondBlock);
  assert.ok(firstItem >= 0 && firstBlock > firstItem && secondItem > firstBlock && secondBlock > secondItem && secondPre > secondBlock);
  assert.match(html.slice(firstBlock, secondItem), /<code>   CODIGO-PRIMERO<\/code><\/pre><\/li>/);
  assert.match(html.slice(secondBlock, html.length), /<code>  CODIGO-SEGUNDO<\/code><\/pre><\/div><\/li><\/ol>$/);
  const encoded = html.slice(secondBlock).match(/data-code="([^"]*)"/)?.[1];
  assert.ok(encoded);
  const decoded = encoded.replace(/&(quot|lt|gt|amp);/g, (_, key) => ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot']!);
  assert.equal(JSON.parse(decoded), '  CODIGO-SEGUNDO\n');
  assert.equal((html.match(/data-code=/g) ?? []).length, 1);
});

const decodeHtml = (html: string) => html.replace(/&(quot|lt|gt|amp);/g, (_, key) =>
  ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot' | 'lt' | 'gt' | 'amp']);

test('cada prefijo conserva el orden, la pertenencia y la copia exacta de varias vallas', () => {
  for (const [offset, indent] of ['', ' ', '  ', '   ', '    ', '\t'].entries()) {
    const lines: string[] = [];
    const points = [false, true, false, true].map((closed, n) => {
      const markerIndent = n % 2 === 0 ? '' : indent;
      const padding = markerIndent + '   ';
      const title = `PUNTO-${n}-FIN`;
      const code = `CODIGO-${n}-FIN <x> &lt; "`;
      const paragraph = `PARRAFO-${n}-FIN`;
      const bodyIndent = n === 3 ? indent : padding;
      const copied = n === 3 ? indent + code : code;
      lines.push(`${markerIndent}${5 + n}. ${title}`, padding + (n === 0 ? '````txt' : n === 1 ? '```' : '```txt'), bodyIndent + code);
      const codeAt = lines.length;
      if (closed) lines.push(padding + '```', padding + paragraph);
      return { title, code, copied, paragraph, codeAt, closeAt: closed ? codeAt + 1 : Infinity };
    });
    lines.push('TEXTO-EXTERIOR');

    for (let count = 0; count <= lines.length; count++) {
      for (const chatCode of ['streaming', 'complete'] as const) {
        const label = `${offset}/${count}/${chatCode}`;
        const source = lines.slice(0, count).join('\r\n');
        const html = renderMarkdown(source, { chatCode });
        const visibleHtml = html.replace(/ data-code="[^"]*"/g, '');
        const items = [...html.matchAll(/<li>([\s\S]*?)<\/li>/g)].map((match) => match[1]);
        const present = points.filter(({ codeAt }) => codeAt - 2 <= count);
        assert.equal(items.length, present.length, label);
        if (count) assert.match(html, /^<ol start="5">/, label);
        let expectedCopies = 0;
        for (const [index, point] of present.entries()) {
          const item = items[index];
          assert.ok(item.startsWith(point.title), label);
          const code = item.match(/<code>([\s\S]*?)<\/code>/)?.[1];
          if (count >= point.codeAt) {
            assert.equal(visibleHtml.split(point.code.split(' ')[0]).length - 1, 1, label);
            // Una línea corta sin cierre todavía se muestra como prosa, sin duplicarla.
            if (count >= point.closeAt || index !== 3) assert.equal(decodeHtml(code ?? ''), point.copied, label);
          }
          const attribute = item.match(/data-code="([^"]*)"/)?.[1];
          if (chatCode === 'complete' && count >= point.closeAt) {
            expectedCopies++;
            assert.equal(JSON.parse(decodeHtml(attribute ?? 'null')), `${point.copied}\r\n`, label);
          } else assert.equal(attribute, undefined, label);
          if (count > point.closeAt) assert.ok(item.endsWith(`<p>${point.paragraph}</p>`), label);
        }
        assert.equal((html.match(/data-code=/g) ?? []).length, expectedCopies, label);
        assert.equal(html.endsWith('<p>TEXTO-EXTERIOR</p>'), count === lines.length, label);
      }
    }
  }
});

test('una viñeta literal dentro de una valla cerrada no altera la copia', () => {
  for (const [body, closing] of [['  - literal\n  7. literal', '  ```'], ['  - literal', '    ```']]) {
    const html = renderMarkdown(`- Punto\n  \x60\x60\x60txt\n${body}\n${closing}\n- Siguiente`, complete);
    assert.match(html, /^<ul><li>Punto<div class="md-code-block">[\s\S]*<\/pre><\/div><\/li><li>Siguiente<\/li><\/ul>$/);
    assert.equal((html.match(/<li>/g) ?? []).length, 2);
    const attribute = html.match(/data-code="([^"]*)"/)?.[1];
    assert.equal(JSON.parse(decodeHtml(attribute ?? 'null')), body.replace(/^  /gm, '') + '\n');
  }
});

test('una valla desnuda ambigua solo abre el siguiente bloque si tiene cierre propio', () => {
  const lines = ['- Primero', '  ```txt', '  CODIGO-UNO', '  - Segundo', '    ```', '    CODIGO-DOS', '    ```'];
  const html = renderMarkdown(lines.join('\n'), complete);
  assert.match(html, /<li>Primero<pre[^>]*><code>CODIGO-UNO<\/code><\/pre><\/li><li>Segundo<div class="md-code-block">/);
  assert.match(html, /<code>CODIGO-DOS<\/code><\/pre><\/div><\/li><\/ul>$/);
  const copies = [...html.matchAll(/data-code="([^"]*)"/g)];
  assert.deepEqual(copies.map((match) => JSON.parse(decodeHtml(match[1]))), ['CODIGO-DOS\n']);
  for (let count = 0; count <= lines.length; count++) {
    const prefix = renderMarkdown(lines.slice(0, count).join('\n'), { chatCode: 'streaming' });
    for (const [token, at] of [['CODIGO-UNO', 3], ['Segundo', 4], ['CODIGO-DOS', 6]] as const) {
      assert.equal(prefix.split(token).length - 1, Number(at <= count), `${token}, corte ${count}`);
    }
  }
});

test('miles de puntos con vallas abiertas y sangría corta no consumen el punto siguiente', () => {
  const source = Array.from({ length: 4000 }, (_, at) => `- PUNTO-${at}\n  \x60\x60\x60txt\n x-${at}`).join('\n');
  const html = renderMarkdown(source, complete);
  assert.equal((html.match(/<li>/g) ?? []).length, 4000);
  assert.equal((html.match(/<pre\b/g) ?? []).length, 4000);
  assert.equal((html.match(/x-\d+/g) ?? []).length, 4000);
  assert.doesNotMatch(html, /data-code=/);
});

test('un comentario multilínea sin cerrar abarca el resto en un solo token', () => {
  for (const [language, opener, closer] of [['js', '/*', '*/'], ['html', '<!--', '-->']]) {
    const tail = (opener + ' <img onerror=x>\n').repeat(500);
    const html = renderMarkdown(block(language, opener + ' cerrado ' + closer + '\n' + tail), complete);
    assert.equal(html.match(/class="md-code-comment"/g)?.length, 2);
    assert.match(html, /&lt;img onerror=x&gt;\n<\/span><\/code>/);
    assert.doesNotMatch(html, /<img/);
  }
});

test('una cadena abierta consume sus comillas escapadas y acaba en el salto de línea', () => {
  const open = '"' + '\\"'.repeat(7000) + '<img>';
  const html = renderMarkdown(block('js', open + '\nconst x = "cerrada";'), complete);
  assert.equal(html.match(/class="md-code-string"/g)?.length, 2);
  assert.match(html, /&lt;img&gt;<\/span>\n<span class="md-code-keyword">const<\/span>/);
  assert.doesNotMatch(html, /<img>/);
});

test('CSS y datos pasan una tirada sin separador a un solo token, sin confundirla con una clave', () => {
  const run = '-'.repeat(15_000);
  for (const [language, tail] of [['css', 'font-size : 1px'], ['toml', 'some-key = true'], ['yaml', 'some-key : true']]) {
    const chunks: string[] = [];
    const html = highlightCode(run + '\n!\n' + tail, language, (part) => {
      chunks.push(part);
      return part;
    });
    assert.ok(chunks.includes(run), language);
    assert.match(html, /^-+\n!\n<span class="md-code-name">[\w-]+<\/span>/, language);
  }
});

test('Rust no confunde las vidas con caracteres normales o escapados', () => {
  const code = String.raw`fn inspect<'a>(a: &'a str, b: &'static str) -> bool { 'x' != '\'' && true }`;
  const html = renderMarkdown(block('rust', code), complete);
  assert.match(html, /&amp;'a str, b: &amp;'static str/);
  assert.equal(html.match(/class="md-code-string"/g)?.length, 2);
  assert.match(html, /md-code-string">'x'<\/span>/);
  assert.ok(html.includes(String.raw`class="md-code-string">'\''</span>`));
  assert.match(html, /md-code-keyword">true<\/span>/);
});

test('TOML distingue una clave numérica de un valor numérico', () => {
  const html = renderMarkdown(block('toml', '123 = 456'), complete);
  assert.match(html, /md-code-name">123<\/span> = <span class="md-code-number">456<\/span>/);
});

test('resalta los lenguajes conocidos solo con cierre y fuera del streaming', () => {
  for (const [language, code] of [
    ['rust', 'let x = 1;'], ['ts', 'const x = 1;'], ['js', 'function f() {}'],
    ['svelte', '<div>'], ['html', '<p>'], ['css', 'color: red;'], ['json', '{"x": 1}'],
    ['toml', 'enabled = true'], ['yaml', 'enabled: true'], ['bash', 'if true'], ['python', 'def f():'],
    ['sql', 'SELECT x'],
  ]) {
    const source = block(language, code);
    assert.match(renderMarkdown(source, complete), /class="md-code-(keyword|name|string|number)"/, language);
    assert.doesNotMatch(renderMarkdown(source, { chatCode: 'streaming' }), /md-code-|md-copy/, language);
    assert.doesNotMatch(renderMarkdown(source.slice(0, -3), complete), /md-code-|md-copy/, language);
  }
});

test('texto plano sin lenguaje, con lenguaje desconocido o por encima del límite', () => {
  for (const [language, code] of [['', 'const'], ['ruby', 'const'], ['js', 'const ' + 'x'.repeat(MAX_HIGHLIGHT_LENGTH)]]) {
    const html = renderMarkdown(block(language, code), complete);
    assert.ok(html.includes('<code>' + code + '</code>'));
    assert.match(html, /aria-label="Copiar código"/);
  }
});

test('etiquetas, atributos y entidades entran como texto, incluso en el valor de copia', () => {
  const attack = '<img src=x onerror="alert(1)"><script>const x = "&lt;";</script>';
  for (const language of ['html', '', 'diff']) {
    const html = renderMarkdown(block(language, attack), complete);
    assert.doesNotMatch(html, /<(img|script)| onerror="| src="x"/);
    assert.match(html, /&lt;/);
    assert.match(html, /&amp;lt;/);
  }
});

test('el diff mantiene signos visibles, con estilos separados de la cabecera', () => {
  const html = renderMarkdown(block('diff', '--- a/file\n+++ b/file\n@@ -1 +1 @@\n-<viejo>\n+<nuevo>'), complete);
  assert.match(html, /md-diff-meta">\+\+\+ b\/file/);
  assert.match(html, /md-diff-removed">-&lt;viejo&gt;/);
  assert.match(html, /md-diff-added">\+&lt;nuevo&gt;/);
  const nested = renderMarkdown(block('diff', '@@ -1 +1 @@\n--- viejo\n+++ nuevo'), complete);
  assert.match(nested, /md-diff-removed">--- viejo/);
  assert.match(nested, /md-diff-added">\+\+\+ nuevo/);
});

test('copiar entrega el original con CRLF, sangría y signos, y anuncia el resultado', async (t) => {
  const original = '  -<viejo>\r\n\t+&lt;"nuevo"\r\n\r\n';
  const html = renderMarkdown('\x60\x60\x60diff\r\n' + original + '\x60\x60\x60', complete);
  const attribute = html.match(/data-code="([^"]*)"/)?.[1];
  assert.ok(attribute);
  const decoded = attribute.replace(/&(quot|lt|gt|amp);/g, (_, key) => ({ quot: '"', lt: '<', gt: '>', amp: '&' })[key as 'quot']!);
  const status = { textContent: '' };
  class ClickTarget {
    closest(selector: string) {
      assert.equal(selector, 'button.md-copy');
      return {
        getAttribute: () => decoded,
        parentElement: { querySelector: () => status },
      };
    }
  }
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'Element');
  Object.defineProperty(globalThis, 'Element', { value: ClickTarget, configurable: true });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'Element', previous);
    else Reflect.deleteProperty(globalThis, 'Element');
  });
  let click: (event: { target: ClickTarget }) => Promise<void> = async () => assert.fail('sin listener');
  const root = { addEventListener: (_: string, listener: typeof click) => { click = listener; } };
  let copied = '';
  installCodeCopyHandler(root as unknown as Document, async (value) => { copied = value; });
  await click({ target: new ClickTarget() });
  assert.equal(copied, original);
  assert.equal(status.textContent, 'Código copiado');
  installCodeCopyHandler(root as unknown as Document, async () => { throw new Error('portapapeles no disponible'); });
  await click({ target: new ClickTarget() });
  assert.equal(status.textContent, 'No se pudo copiar');
});
