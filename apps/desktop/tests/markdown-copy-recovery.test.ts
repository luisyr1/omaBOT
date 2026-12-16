import assert from 'node:assert/strict';
import { test } from 'node:test';
import { installCodeCopyHandler, renderMarkdown } from '../src/lib/markdown.ts';

test('si falla la copia, explica cómo copiar a mano y permite reintentar el mismo bloque', async (t) => {
  const html = renderMarkdown('```sh\necho ejemplo\n```', { chatCode: 'complete' });
  const original = html.match(/data-code="([^"]+)"/)?.[1].replaceAll('&quot;', '"');
  assert.ok(original);
  const code = { textContent: html.match(/<code>(.*?)<\/code>/)?.[1].replace(/<[^>]+>/g, '') };
  const status = { textContent: '' };
  class CopyButton {
    closest(selector: string) { return selector === 'button.md-copy' ? this : null; }
    getAttribute(name: string) { return name === 'data-code' ? original : null; }
    parentElement = {
      querySelector: (selector: string) => selector === '[role="status"]' ? status : null,
      nextElementSibling: { querySelector: (selector: string) => selector === 'code' ? code : null },
    };
  }
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'Element');
  Object.defineProperty(globalThis, 'Element', { value: CopyButton, configurable: true });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'Element', previous);
    else Reflect.deleteProperty(globalThis, 'Element');
  });
  let click: (event: { target: CopyButton }) => Promise<void>;
  const root = { addEventListener: (_: string, listener: typeof click) => { click = listener; } };
  const attempts: string[] = [];
  installCodeCopyHandler(root as unknown as Document, async (value) => {
    attempts.push(value);
    if (attempts.length === 1) throw new Error('Copia rechazada');
  });

  const target = new CopyButton();
  await click!({ target });
  assert.match(status.textContent, /No se pudo copiar.*Selecciona el código.*Ctrl\+C/);
  assert.equal(code.textContent, 'echo ejemplo');
  await click!({ target });
  assert.deepEqual(attempts, ['echo ejemplo\n', 'echo ejemplo\n']);
  assert.equal(status.textContent, 'Código copiado');
  assert.equal(code.textContent, 'echo ejemplo');
});
