// No se entrega HTML arbitrario al iframe. Se parsea en una plantilla inerte y se
// reconstruye solo una gramática de etiquetas de presentación, sin atributos del bot.
const tags = new Set(('article aside blockquote br caption code dd details div dl dt em figcaption ' +
  'figure footer h1 h2 h3 h4 h5 h6 header hr kbd li main mark ol p pre s samp section small ' +
  'span strong sub summary sup table tbody td th thead tr u ul var').split(' '));
const drop = new Set(['base', 'embed', 'iframe', 'link', 'math', 'meta', 'noscript',
  'object', 'script', 'style', 'svg', 'template']);

function escapeText(text: string): string {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

/** La salida solo contiene etiquetas locales fijas y texto escapado. */
export function staticMarkup(parent: ParentNode, depth = 0): string {
  if (depth > 64) return '';
  const out: string[] = [];
  for (const child of parent.childNodes) {
    if (child.nodeType === 3) {
      out.push(escapeText(child.textContent ?? ''));
    } else if (child.nodeType === 1) {
      const element = child as Element;
      const tag = element.localName;
      if (element.namespaceURI !== 'http://www.w3.org/1999/xhtml' || drop.has(tag)) continue;
      if (tag === 'br' || tag === 'hr') out.push(`<${tag}>`);
      else {
        const content = staticMarkup(element, depth + 1);
        out.push(tags.has(tag) ? `<${tag}>${content}</${tag}>` : content);
      }
    }
  }
  return out.join('');
}

export const frameCsp = "default-src 'none'; script-src 'none'; connect-src 'none'; " +
  "base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'";

export function offlineDocument(parent: ParentNode): string {
  return `<!doctype html><html lang="es"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${frameCsp}">
<style>body{font:16px/1.5 system-ui,sans-serif;margin:1.2rem;overflow-wrap:anywhere}
pre{overflow:auto;background:#eee;padding:.75rem}table{border-collapse:collapse}
th,td{border:1px solid #bbb;padding:.3rem .6rem}blockquote{border-left:3px solid #bbb;padding-left:1rem}
</style></head><body>${staticMarkup(parent)}</body></html>`;
}

export function offlineHtml(source: string): string {
  const template = document.createElement('template');
  template.innerHTML = source;
  return offlineDocument(template.content);
}
