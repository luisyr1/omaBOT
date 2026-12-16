/** Resaltado léxico local. Svelte escapa siempre el texto de cada token. */
export function highlight(text: string) {
  const tokens: { value: string; tone?: 'comment' | 'string' | 'number' | 'keyword' | 'tag' }[] = [];
  const pattern = /(?<comment>\/\*[\s\S]*?\*\/|\/\/[^\n]*|^[\t ]*#[^\n]*)|(?<string>"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\\n])*`)|(?<number>\b(?:0x[\da-fA-F]+|\d+(?:\.\d+)?)\b)|(?<keyword>\b(?:async|await|break|case|catch|class|const|continue|def|else|enum|export|false|fn|for|from|function|if|impl|import|in|let|match|mod|mut|new|null|pub|return|self|struct|super|throw|trait|true|try|type|use|var|while|with|yield)\b)|(?<tag><\/?[A-Za-z][\w:-]*)/gm;
  let from = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > from) tokens.push({ value: text.slice(from, match.index) });
    const tone = Object.keys(match.groups ?? {}).find((key) => match.groups?.[key] !== undefined);
    tokens.push({ value: match[0], tone: tone as (typeof tokens)[number]['tone'] });
    from = match.index + match[0].length;
  }
  if (from < text.length) tokens.push({ value: text.slice(from) });
  return tokens;
}
