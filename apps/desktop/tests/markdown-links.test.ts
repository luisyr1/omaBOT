// Enlaces del Markdown (#529) y hora de los mensajes. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { messageTime, messageTimeFull } from '../src/lib/chat.ts';
import { linkParts, renderMarkdown, renderPageMarkdown } from '../src/lib/markdown.ts';

test('un enlace Markdown se pinta como enlace con su texto', () => {
  const html = renderMarkdown('Lupa revisó el PR #547 ([review-50](https://forja.example/o/r/pulls/547#pullrequestreview-50)).');
  assert.match(html, /<a class="md-link" href="https:\/\/forja\.example\/o\/r\/pulls\/547#pullrequestreview-50" [^>]*>review-50<\/a>\)\./);
  assert.doesNotMatch(html, /\]\(/);
});

test('enlaces dentro de listas y con negrita en el texto', () => {
  const html = renderMarkdown('- **Fondo fijo:** ver [la PR](https://forja.example/pulls/1)\n- otra');
  assert.match(html, /<li><strong>Fondo fijo:<\/strong> ver <a class="md-link" href="https:\/\/forja\.example\/pulls\/1"[^>]*>la PR<\/a><\/li>/);
});

test('las URL sueltas se enlazan sin la puntuación final', () => {
  assert.deepEqual(linkParts('mira https://forja.example/pulls/2.'), [
    { text: 'mira ' },
    { text: 'https://forja.example/pulls/2', url: 'https://forja.example/pulls/2' },
    { text: '.' },
  ]);
});

test('otros esquemas quedan como texto escapado', () => {
  for (const src of ['[x](javascript:alert(1))', '[x](data:text/html,<b>)', 'javascript:alert(1)']) {
    const html = renderMarkdown(src);
    assert.doesNotMatch(html, /<a /, src);
    assert.doesNotMatch(html, /<b>/, src);
  }
});

test('el texto y la URL del enlace se escapan', () => {
  const html = renderMarkdown('[<img src=x onerror=alert(1)>](https://forja.example/"onmouseover=x)');
  assert.doesNotMatch(html, /<img/);
  assert.doesNotMatch(html, /href="[^"]*"onmouseover/);
});

test('el código en línea no se convierte en enlace', () => {
  const html = renderMarkdown('`https://forja.example/x`');
  assert.match(html, /<code>https:\/\/forja\.example\/x<\/code>/);
  assert.doesNotMatch(html, /<a /);
});

test('la hora del mensaje según el día', () => {
  const now = new Date(2026, 11, 9, 18, 0).getTime();
  assert.equal(messageTime(new Date(2026, 11, 9, 14, 32).getTime(), now), '14:32');
  assert.equal(messageTime(new Date(2026, 11, 8, 9, 5).getTime(), now), 'ayer 09:05');
  assert.equal(messageTime(new Date(2026, 10, 3, 23, 59).getTime(), now), '3 nov 23:59');
  assert.equal(messageTime(new Date(2025, 11, 9, 8, 0).getTime(), now), '9 dic 2025 08:00');
  assert.equal(messageTimeFull(new Date(2026, 11, 9, 14, 32, 5).getTime()), '9 dic 2026, 14:32:05');
});

test('las imágenes no se enlazan ni se cargan', () => {
  const html = renderMarkdown('![foto](https://forja.example/foto.png)');
  assert.doesNotMatch(html, /<a |<img/);
});

test('la negrita abarca enlaces explícitos en el chat', () => {
  for (const [before, number, after] of [['', '589', ''], ['El ', '577', ' (Hermes) no está listo.']]) {
    const url = `https://ejemplo.test/${number}`;
    assert.equal(renderMarkdown(`**${before}[#${number}](${url})${after}**`),
      `<p><strong>${before}<a class="md-link" href="${url}" title="${url}">#${number}</a>${after}</strong></p>`);
  }
});

test('la negrita y la cursiva abarcan código, rutas y menciones sin tocar su contenido', () => {
  const options = { filePaths: true, mentions: ['Lupa'] };
  for (const [marker, tag] of [['**', 'strong'], ['*', 'em'], ['_', 'em']]) {
    assert.equal(renderMarkdown(`${marker}Mira \`a_*_b\` en src/demo.ts con @Lupa${marker}`, options),
      `<p><${tag}>Mira <code>a_*_b</code> en <button type="button" class="md-file" data-library-path="src/demo.ts">src/demo.ts</button> con <span class="mention-pill">@Lupa</span></${tag}></p>`);
  }
});

test('el énfasis queda anidado y los marcadores de la URL siguen literales', () => {
  assert.equal(renderMarkdown('**El *[texto](https://ejemplo.test/a_*_b)* <b>literal</b>**'),
    '<p><strong>El <em><a class="md-link" href="https://ejemplo.test/a_*_b" title="https://ejemplo.test/a_*_b">texto</a></em> &lt;b&gt;literal&lt;/b&gt;</strong></p>');
  assert.equal(renderMarkdown('https://ejemplo.test/a_*_b'),
    '<p><a class="md-link" href="https://ejemplo.test/a_*_b" title="https://ejemplo.test/a_*_b">https://ejemplo.test/a_*_b</a></p>');
});

test('las aperturas sin cierre quedan literales durante el streaming', () => {
  assert.equal(renderMarkdown('**Mira `x` y *esto*\nSiguiente'),
    '<p>**Mira <code>x</code> y <em>esto</em><br>Siguiente</p>');
  const stars = '*'.repeat(100_001);
  assert.equal(renderMarkdown(`Inicio ${stars} \`x\``), `<p>Inicio ${stars} <code>x</code></p>`);
});

test('una URL suelta solo cede el sufijo si cierra un énfasis abierto', () => {
  const url = 'https://ejemplo.test/a_*_b/';
  function anchor(value: string) {
    return `<a class="md-link" href="${value}" title="${value}">${value}</a>`;
  }
  assert.equal(renderMarkdown(`**${url}**.`), `<p><strong>${anchor(url)}</strong>.</p>`);
  assert.equal(renderMarkdown(`_${url}_`), `<p><em>${anchor(url)}</em></p>`);
  assert.equal(renderMarkdown(`${url}**`), `<p>${anchor(url + '**')}</p>`);
  assert.equal(renderMarkdown(`**[destino](${url}**) **`).includes(`href="${url}**"`), true);
});

test('el énfasis no inventa un destino a partir del sufijo de una ruta', () => {
  const html = renderMarkdown('**Consulta src/*uno*/dos.ts o src/real.ts**', { filePaths: true });
  assert.doesNotMatch(html, /data-library-path="\/dos\.ts"/);
  assert.match(html, /data-library-path="src\/real\.ts"/);
});

test('una ruta con asteriscos ambiguos se conserva entera y no se abre', () => {
  for (const path of ['src/a*b.ts', 'src/a.ts*literal']) {
    assert.equal(renderMarkdown(`**${path}**`, { filePaths: true }), `<p><strong>${path}</strong></p>`);
  }
  assert.equal(renderMarkdown('src/a.ts*', { filePaths: true }), '<p>src/a.ts*</p>');
  assert.match(renderMarkdown('**src/a.ts**', { filePaths: true }), /<strong><button[^>]+data-library-path="src\/a\.ts"/);
});

test('la puntuación tras el cierre no convierte la negrita del chat en una ruta (#760)', () => {
  const chat = { filePaths: true, diagrams: true, mentions: ['Coordi', 'todos'], tables: true, chatCode: 'complete' } as const;
  for (const end of ['.', ',', ':', '!', '?', ')', '.)']) {
    assert.equal(renderMarkdown(`Se lo encargo a **Redactor**${end}`, chat), `<p>Se lo encargo a <strong>Redactor</strong>${end}</p>`);
  }
  assert.equal(renderMarkdown('Mira **src/a*b.ts**.', { filePaths: true }), '<p>Mira <strong>src/a*b.ts</strong>.</p>');
  assert.match(renderMarkdown('Abre **src/a.ts**.', { filePaths: true }), /<strong><button[^>]+data-library-path="src\/a\.ts"[^<]+<\/button><\/strong>\.<\/p>/);
});

test('una URL suelta con un asterisco propio y un posible cierre queda sin enlace', () => {
  const raw = 'https://ejemplo.test/a***';
  assert.equal(renderMarkdown(`**${raw}`), `<p>**${raw}</p>`);
  assert.match(renderMarkdown(raw), /href="https:\/\/ejemplo\.test\/a\*\*\*"/);
});

test('una página con muchos corchetes abiertos queda literal y sin enlaces activos', () => {
  const brackets = '['.repeat(100_000);
  assert.equal(renderPageMarkdown(`${brackets} **sin cerrar https://ejemplo.test/a_*_b`),
    `<p>${brackets} **sin cerrar https://ejemplo.test/a_*_b</p>`);
});

// Sin plazo fijo: el tiempo absoluto depende de la carga del equipo. Se mide el crecimiento.
test('miles de aperturas de enlace sin cerrar no bloquean ni enlazan', () => {
  for (const [name, makeSource, smallSize] of [
    ['corchetes', (size: number) => '['.repeat(size), 25_000],
    ['corchetes con texto', (size: number) => '[a'.repeat(size), 12_500],
    ['destinos sin cerrar', (size: number) => '[a](https://'.repeat(size), 5_000],
    ['puntuación', (size: number) => `https://ejemplo.test/${'.'.repeat(size)}x`, 25_000],
  ] as const) {
    // La mejor de tres descarta las pausas de un equipo cargado.
    const render = (size: number) => {
      const source = makeSource(size);
      let elapsed = Infinity;
      let html = '';
      for (let i = 0; i < 3; i += 1) {
        const start = performance.now();
        html = renderMarkdown(source);
        elapsed = Math.min(elapsed, performance.now() - start);
      }
      return { elapsed, html };
    };
    const small = render(smallSize);
    const large = render(smallSize * 4);
    // Con cuatro veces más texto, un coste lineal se multiplica por 4 y uno cuadrático por 16.
    assert.ok(large.elapsed < small.elapsed * 10,
      `${name}: ${small.elapsed.toFixed(1)} ms y ${large.elapsed.toFixed(1)} ms con cuatro veces más texto`);
    for (const { html } of [small, large]) {
      assert.doesNotMatch(html, /href="https:\/\/"/, name);
    }
  }
  assert.match(renderMarkdown('[[nota](https://ejemplo.test/n)'), /^<p>\[<a class="md-link" href="https:\/\/ejemplo\.test\/n"[^>]*>nota<\/a><\/p>$/);
});
