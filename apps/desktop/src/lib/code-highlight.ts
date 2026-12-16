// Resaltado léxico deliberadamente pequeño. Solo genera clases fijas y nunca HTML del autor.
export const MAX_HIGHLIGHT_LENGTH = 16_384;

const words = (value: string) => new Set(value.split(' '));
const languages = {
  rust: words('as async await break const continue crate dyn else enum false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while'),
  js: words('as async await break case catch class const continue default delete else export extends false finally for from function if import in instanceof let new null of return super switch this throw true try typeof undefined var void while yield interface type implements readonly public private enum'),
  python: words('and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return True try while with yield'),
  shell: words('case do done elif else esac export fi for function if in local readonly return select then until while'),
  sql: words('alter and as asc begin by case commit create delete desc distinct drop else end exists false from group having in index insert into is join left limit not null offset on or order outer primary references right rollback select set table then true union unique update values when where with'),
  data: words('true false null yes no on off'),
  css: words('important inherit initial unset revert none auto'),
  html: words(''),
};
type Language = keyof typeof languages | 'diff';

const aliases = new Map<string, Language>([
  ['rust', 'rust'], ['rs', 'rust'],
  ...['js', 'javascript', 'ts', 'typescript', 'jsx', 'tsx'].map((name): [string, Language] => [name, 'js']),
  ...['svelte', 'html', 'xml'].map((name): [string, Language] => [name, 'html']),
  ...['json', 'toml', 'yaml', 'yml'].map((name): [string, Language] => [name, 'data']),
  ...['bash', 'sh', 'shell'].map((name): [string, Language] => [name, 'shell']),
  ['py', 'python'], ['python', 'python'], ['css', 'css'], ['sql', 'sql'], ['diff', 'diff'], ['patch', 'diff'],
]);

const comments: Record<Exclude<Language, 'diff'>, string> = {
  rust: String.raw`\/\/[^\n]*`,
  js: String.raw`\/\/[^\n]*`,
  css: '',
  html: '',
  sql: String.raw`--[^\n]*`,
  python: String.raw`#[^\n]*`,
  shell: String.raw`#[^\n]*`,
  data: String.raw`#[^\n]*`,
};
function quotedEnd(body: string, from: number, quote: string): number {
  let at = from;
  while (at < body.length && body[at] !== '\n' && body[at] !== '\r') {
    const char = body[at++];
    if (char === quote) break;
    if (char === '\\' && at < body.length && body[at] !== '\n' && body[at] !== '\r') at++;
  }
  return at;
}

export function highlightCode(body: string, label: string, escape: (text: string) => string): string {
  const languageLabel = label.toLowerCase();
  const lang = aliases.get(languageLabel);
  if (!lang || body.length > MAX_HIGHLIGHT_LENGTH) return escape(body);
  if (lang === 'diff') {
    // Los signos del parche siguen visibles y se copian tal cual. Las cabeceras no son cambios.
    let before = 0;
    let after = 0;
    return body.split('\n').map((line) => {
      const inHunk = before > 0 || after > 0;
      const hunk = line.match(/^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/);
      if (hunk) {
        before = Number(hunk[1] ?? 1);
        after = Number(hunk[2] ?? 1);
      } else if (inHunk) {
        if (/^[- ]/.test(line)) before--;
        if (/^[+ ]/.test(line)) after--;
      }
      const meta = hunk || (!inHunk && /^(?:diff |index |@@|--- |\+\+\+ )/.test(line));
      const kind = meta ? 'meta'
        : line.startsWith('+') ? 'added' : line.startsWith('-') ? 'removed' : null;
      return kind ? `<span class="md-diff-${kind}">${escape(line)}</span>` : escape(line);
    }).join('\n');
  }
  const tag = lang === 'html' ? String.raw`(?<tag><\/?[\w:-]+(?=[\s/>])|\/?>)|` : '';
  const keys = lang === 'data' || lang === 'css';
  const word = keys ? String.raw`[\w-]+` : String.raw`[\w$]+`;
  const separator = /\s*[:=]/y;
  const lifetimeName = /[\p{ID_Start}_][\p{ID_Continue}_]*/uy;
  const tomlAssignment = /\s*=/y;
  const multiline = lang === 'html' ? '<!--' : ['rust', 'js', 'css', 'sql'].includes(lang) ? String.raw`\/\*` : '';
  const comment = comments[lang];
  const tokens = new RegExp(
    (multiline ? `(?<multiline>${multiline})|` : '') +
    (comment ? `(?<comment>${comment})|` : '') +
    `(?<quote>["'])|${tag}` +
    String.raw`(?<number>\b(?:0x[\da-fA-F]+|\d+(?:\.\d+)?)\b)|(?<word>${word})`,
    'g',
  );
  const parts: string[] = [];
  let from = 0;
  for (let match = tokens.exec(body); match; match = tokens.exec(body)) {
    const { 0: start, index, groups } = match;
    let value = start;
    let lifetime = false;
    if (groups?.multiline) {
      // Si no cierra, consume el resto una sola vez en vez de reintentar en cada apertura.
      const closer = lang === 'html' ? '-->' : '*/';
      const end = body.indexOf(closer, tokens.lastIndex);
      tokens.lastIndex = end < 0 ? body.length : end + closer.length;
      value = body.slice(index, tokens.lastIndex);
    } else if (groups?.quote) {
      if (lang === 'rust' && start === "'") {
        lifetimeName.lastIndex = tokens.lastIndex;
        // Una vida empieza por un identificador y no tiene apóstrofo de cierre.
        // Los caracteres escapados no empiezan por un identificador.
        lifetime = lifetimeName.test(body) && body[lifetimeName.lastIndex] !== "'";
        if (lifetime) tokens.lastIndex = lifetimeName.lastIndex;
      }
      if (!lifetime) tokens.lastIndex = quotedEnd(body, tokens.lastIndex, start);
      value = body.slice(index, tokens.lastIndex);
    }
    // Comprueba solo después del identificador completo, nunca en sus sufijos.
    separator.lastIndex = tokens.lastIndex;
    tomlAssignment.lastIndex = tokens.lastIndex;
    const key = (keys && groups?.word && separator.test(body)) ||
      (languageLabel === 'toml' && groups?.number && /^(?:\d+|0x[\da-fA-F]+)$/.test(value) && tomlAssignment.test(body));
    const type = groups?.comment || groups?.multiline ? 'comment' : groups?.quote && !lifetime ? 'string'
      : groups?.tag || key ? 'name' : groups?.number ? 'number'
        : languages[lang].has(lang === 'sql' ? value.toLowerCase() : value) ? 'keyword' : null;
    parts.push(escape(body.slice(from, index)));
    parts.push(type ? `<span class="md-code-${type}">${escape(value)}</span>` : escape(value));
    from = index + value.length;
  }
  parts.push(escape(body.slice(from)));
  return parts.join('');
}
