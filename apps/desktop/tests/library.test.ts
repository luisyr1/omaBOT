import assert from 'node:assert/strict';
import { test } from 'node:test';
import { flowchartSvg } from '../src/lib/library-mermaid.ts';
import {
  asFilePath, decodeText, fileKind, filterLibrary, imageMime, inlineFileParts, type BotLibrary,
} from '../src/lib/library-view.ts';
import { highlight } from '../src/lib/library-highlight.ts';
import { renderMarkdown } from '../src/lib/markdown.ts';
import { frameCsp, offlineDocument, staticMarkup } from '../src/lib/static-html.ts';

const sample: BotLibrary = {
  files: [
    { file: { source: 'workspace', path: 'informes/Edición final.md' }, name: 'Edición final.md', size: 12, message_id: null },
    { file: { source: 'attachment', id: 'a' }, name: 'diseño.PNG', size: 22, message_id: 'm' },
    { file: { source: 'workdir', path: 'web/índice.HTML' }, name: 'índice.HTML', size: 20, message_id: null },
  ],
  links: [{ url: 'https://ejemplo.invalid/informes', message_id: 'm' }],
  limited: false,
};

test('busca en rutas, nombres y enlaces sin distinguir mayúsculas ni tildes', () => {
  assert.deepEqual(filterLibrary(sample, 'informes EDICION', 'all').files, [sample.files[0]]);
  assert.deepEqual(filterLibrary(sample, 'INDICE', 'html').files, [sample.files[2]]);
  assert.deepEqual(filterLibrary(sample, 'DISEÑO', 'attachment').files, [sample.files[1]]);
  assert.deepEqual(filterLibrary(sample, 'informes', 'links'), { files: [], links: sample.links });
  assert.equal(filterLibrary(sample, 'no existe', 'all').files.length, 0);
});

test('detecta formatos y no trata SVG arbitrario ni propiedades heredadas como imagen', () => {
  assert.equal(imageMime('diseño.PNG'), 'image/png');
  assert.equal(imageMime('icono.svg'), undefined);
  assert.equal(imageMime('x.constructor'), undefined);
  assert.equal(fileKind('guía.markdown'), 'markdown');
  assert.equal(fileKind('main.rs'), 'code');
  assert.equal(fileKind('informe.pdf'), 'pdf');
  assert.equal(fileKind('diagrama.mmd'), 'mermaid');
  assert.equal(decodeText(new Uint8Array([0x00]).buffer), null);
  assert.equal(decodeText(new Uint8Array([0xff]).buffer), null);
  assert.equal(decodeText(new TextEncoder().encode('á\n').buffer), 'á\n');
});

test('las referencias clicables no se forman a partir de URL, traversal ni bloques de código', () => {
  const parts = inlineFileParts('Ver ./salida/datos.csv:34, README.md y https://ejemplo.invalid/a.md');
  assert.deepEqual(parts.flatMap((p) => p.path ?? []), ['./salida/datos.csv', 'README.md']);
  assert.deepEqual(inlineFileParts('bajar ../prohibido.md, /var/../x.md y {//servidor/x.md}').flatMap((p) => p.path ?? []), []);
  assert.equal(asFilePath('carpeta con espacio/nota final.txt', true), 'carpeta con espacio/nota final.txt');
  assert.equal(asFilePath('file:///etc/hosts', true), null);
  const html = renderMarkdown('Abre `carpeta con espacio/nota final.txt` y <img src=x>.\n\n```sh\ncat x.md\n```', { filePaths: true });
  assert.match(html, /data-library-path="carpeta con espacio\/nota final.txt"/);
  assert.match(html, /&lt;img src=x&gt;/);
  assert.match(html, /<pre><code>cat x\.md<\/code><\/pre>/);
  assert.doesNotMatch(html, /data-library-path="x.md"/);
  assert.doesNotMatch(renderMarkdown('Abre README.md'), /<button/);
});

test('resalta sin convertir el contenido en HTML ni alterar el código', () => {
  const source = 'const msg = "<img>"; // nota\nreturn 42;';
  const tokens = highlight(source);
  assert.equal(tokens.map((t) => t.value).join(''), source);
  assert.deepEqual(tokens.filter((t) => t.tone).map((t) => t.tone), ['keyword', 'string', 'comment', 'keyword', 'number']);
});

const text = (value: string) => ({ nodeType: 3, textContent: value });
const node = (localName: string, childNodes: unknown[], extra: Record<string, unknown> = {}) =>
  ({ nodeType: 1, localName, childNodes, namespaceURI: 'http://www.w3.org/1999/xhtml', ...extra });

test('HTML sin red conserva contenido pero nunca atributos, navegación ni recursos activos', () => {
  const document = { childNodes: [
    node('h1', [text('Informe <confirmado>')], { attributes: { onclick: 'alert(1)' } }),
    node('script', [text('fetch("/dato")')]), node('style', [text('@import "x"')]),
    node('a', [text('Enlace')], { href: 'https://ejemplo.invalid' }),
    node('img', [], { src: 'https://ejemplo.invalid' }),
    node('form', [node('input', [])], { action: '/enviar' }),
    node('meta', [], { 'http-equiv': 'refresh' }), node('iframe', []), node('link', []),
    node('svg', [node('p', [text('oculto')])], { namespaceURI: 'http://www.w3.org/2000/svg' }),
    node('p', [text('</body><script>')]),
  ] } as unknown as ParentNode;
  assert.equal(staticMarkup(document), '<h1>Informe &lt;confirmado&gt;</h1>Enlace<p>&lt;/body&gt;&lt;script&gt;</p>');
  const html = offlineDocument(document);
  assert.ok(html.indexOf(frameCsp) < html.indexOf('<h1>'));
  assert.doesNotMatch(html, /onclick|<script|<iframe|<img|<form|<input|<a[ >]|refresh|ejemplo\.invalid|@import/);
  assert.match(frameCsp, /default-src 'none'.*connect-src 'none'.*form-action 'none'/);
});

test('Mermaid local dibuja un flujo acíclico y rechaza directivas y HTML', () => {
  const flow = 'flowchart TD\nA[Uno & otro] --> B[Final]\nA --> C[Alternativa]';
  assert.match(flowchartSvg(flow) ?? '', /<svg[\s\S]*Uno &amp; otro[\s\S]*Alternativa/);
  assert.match(renderMarkdown('```mermaid\n' + flow + '\n```', { diagrams: true }), /md-diagram/);
  assert.equal(flowchartSvg('flowchart LR\nA --> B\nB --> A'), null);
  assert.equal(flowchartSvg('flowchart TD\n%%{init:{}}%%\nA --> B'), null);
  assert.equal(flowchartSvg('flowchart TD\nA[<script>] --> B'), null);
});
