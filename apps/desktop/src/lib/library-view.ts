/** Fichas y filtros de la biblioteca. Los caminos solo son referencias para el daemon. */
export type LibraryFileRef =
  | { source: 'workspace' | 'workdir'; path: string }
  | { source: 'attachment'; id: string }
  | { source: 'message_path'; message_id: string; path: string };

export interface LibraryFile {
  file: LibraryFileRef;
  name: string;
  size: number;
  message_id: string | null;
}

export interface LibraryLink {
  url: string;
  message_id: string;
}

export interface BotLibrary {
  files: LibraryFile[];
  links: LibraryLink[];
  limited: boolean;
}

const raster: Readonly<Record<string, string>> = {
  png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif',
  webp: 'image/webp', bmp: 'image/bmp', avif: 'image/avif',
};

export type FileKind = 'image' | 'html' | 'markdown' | 'code' | 'pdf' | 'mermaid' | 'text';
export type LibraryFilter = 'all' | 'links' | 'attachment' | 'workspace' | 'workdir' | FileKind;

export function extension(name: string): string {
  return name.match(/\.([^.]+)$/)?.[1]?.toLowerCase() ?? '';
}

export function imageMime(name: string): string | undefined {
  const ext = extension(name);
  return Object.hasOwn(raster, ext) ? raster[ext] : undefined;
}

export function fileKind(name: string): FileKind {
  const ext = extension(name);
  if (imageMime(name)) return 'image';
  if (/^html?$/.test(ext)) return 'html';
  if (/^(md|markdown)$/.test(ext)) return 'markdown';
  if (/^(mmd|mermaid)$/.test(ext)) return 'mermaid';
  if (ext === 'pdf') return 'pdf';
  if (/^(rs|ts|tsx|js|mjs|cjs|jsx|svelte|vue|css|scss|json|jsonc|xml|svg|toml|yaml|yml|py|rb|sh|bash|zsh|fish|go|c|h|cpp|hpp|cc|java|kt|php|sql|lua|swift|ini)$/.test(ext)) return 'code';
  if (/^(Makefile|Dockerfile)$/i.test(name)) return 'code';
  return 'text';
}

function comparable(value: string): string {
  return value.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

export function fileLabel(entry: LibraryFile): string {
  return 'path' in entry.file ? entry.file.path : entry.name;
}

export function filterLibrary(library: BotLibrary, search: string, filter: LibraryFilter) {
  const words = comparable(search).trim().split(/\s+/).filter(Boolean);
  const matches = (label: string) => {
    const value = comparable(label);
    return words.every((word) => value.includes(word));
  };
  return {
    files: filter === 'links' ? [] : library.files.filter((entry) =>
      (filter === 'all' || filter === entry.file.source || filter === fileKind(entry.name)) &&
      matches(fileLabel(entry)),
    ),
    links: filter === 'all' || filter === 'links' ? library.links.filter((link) => matches(link.url)) : [],
  };
}

export function fileKey(file: LibraryFileRef): string {
  return file.source === 'attachment' ? file.id : `${file.source}:${file.path}`;
}

export function decodeText(bytes: ArrayBuffer): string | null {
  try {
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    return /[\u0000-\u0008\u000e-\u001f]/.test(text) ? null : text;
  } catch {
    return null;
  }
}

/** Código entre acentos admite espacios. Las URL y el contenido de bloques quedan fuera. */
export function asFilePath(text: string, quoted = false): string | null {
  const path = text.replace(/:\d+(?::\d+)?$/, '');
  if (!path || path.length > 512 || /[\\<>\u0000-\u001f]/.test(path) ||
    /^(\/\/|[a-z][a-z0-9+.-]*:)/i.test(path)) return null;
  const relative = path.replace(/^\.?\//, '');
  if (relative.split('/').some((part) => !part || part.startsWith('.'))) return null;
  if (!quoted && /\s/.test(relative)) return null;
  if (/\.[\p{L}\p{N}]{1,14}$/u.test(relative) || path.includes('/') ||
    (quoted && /^(Makefile|Dockerfile)$/i.test(path))) return path;
  return null;
}

interface InlinePart {
  text: string;
  path?: string;
}

/** Contexto delimitado para no enlazar trozos de URLs, destinos Markdown ni nombres dentro de otro token. */
export function inlineFileParts(text: string): InlinePart[] {
  const candidate = /(?:[a-z][a-z0-9+.-]*:\/\/[^\s<>()]+)|(?<![\p{L}\p{N}_:/\\.@-])(?:(?:\.?\/)?(?:[\p{L}\p{N}_-][\p{L}\p{N}_.-]*\/)*[\p{L}\p{N}_-][\p{L}\p{N}_.-]*\.[\p{L}\p{N}]{1,14}|(?:\.?\/)(?:[\p{L}\p{N}_-][\p{L}\p{N}_.-]*\/)*[\p{L}\p{N}_-][\p{L}\p{N}_-]*)(?::\d+(?::\d+)?)?(?![\p{L}\p{N}_/\\-])/giu;
  const parts: InlinePart[] = [];
  let from = 0;
  for (const match of text.matchAll(candidate)) {
    const at = match.index;
    const path = asFilePath(match[0]);
    if (path === null) continue;
    if (from < at) parts.push({ text: text.slice(from, at) });
    parts.push({ text: match[0], path });
    from = at + match[0].length;
  }
  if (from < text.length) parts.push({ text: text.slice(from) });
  return parts;
}

export function filePathLinks(node: HTMLElement, open: (path: string) => void) {
  const click = (event: MouseEvent) => {
    if (!(event.target instanceof Element)) return;
    const button = event.target.closest<HTMLButtonElement>('button[data-library-path]');
    const path = button?.dataset.libraryPath;
    if (path && node.contains(button)) open(path);
  };
  node.addEventListener('click', click);
  return {
    update(next: typeof open) { open = next; },
    destroy() { node.removeEventListener('click', click); },
  };
}
