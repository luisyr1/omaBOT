// Subconjunto local de Mermaid. No evalúa directivas, enlaces ni HTML y no descarga nada.
// Los diagramas con otra sintaxis quedan como código fuente.

const nodePattern = String.raw`([\w-]+)(?:\[([^\[\]<>]{1,60})\]|\(([^()<>]{1,60})\)|\{([^{}<>]{1,60})\})?`;
const arrow = new RegExp(`^${nodePattern}\\s*-->\\s*${nodePattern}$`);
const alone = new RegExp(`^${nodePattern}$`);
const escape = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

export function flowchartSvg(source: string): string | null {
  if (source.length > 10_000) return null;
  const lines = source.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const direction = lines.shift()?.match(/^(?:flowchart|graph)\s+(TD|TB|LR)$/)?.[1];
  if (!direction || lines.length > 60) return null;
  const edges: [string, string][] = [];
  const nodes = new Map<string, { label: string; rank: number; x: number; y: number }>();
  const add = (id: string, label?: string) => {
    const node = nodes.get(id);
    if (!node) nodes.set(id, { label: (label ?? id).slice(0, 60), rank: 0, x: 0, y: 0 });
    else if (label) node.label = label;
  };
  for (const raw of lines) {
    if (raw.startsWith('%%') && !raw.startsWith('%%{')) continue;
    const line = raw.replace(/;$/, '');
    const edge = line.match(arrow);
    if (edge) {
      add(edge[1], edge[2] ?? edge[3] ?? edge[4]);
      add(edge[5], edge[6] ?? edge[7] ?? edge[8]);
      edges.push([edge[1], edge[5]]);
    } else {
      const match = line.match(alone);
      if (!match) return null;
      add(match[1], match[2] ?? match[3] ?? match[4]);
    }
  }
  if (!nodes.size || nodes.size > 24) return null;
  // Orden topológico para que las ramas paralelas compartan fila o columna.
  const degrees = new Map([...nodes.keys()].map((id) => [id, 0]));
  for (const [, to] of edges) degrees.set(to, degrees.get(to)! + 1);
  const queue = [...degrees].filter(([, degree]) => degree === 0).map(([id]) => id);
  for (let i = 0; i < queue.length; i++) {
    for (const [from, to] of edges) {
      if (from !== queue[i]) continue;
      const next = nodes.get(to)!;
      next.rank = Math.max(next.rank, nodes.get(from)!.rank + 1);
      const degree = degrees.get(to)! - 1;
      degrees.set(to, degree);
      if (!degree) queue.push(to);
    }
  }
  if (queue.length !== nodes.size) return null; // Los ciclos quedan como fuente.
  const ranks = new Map<number, number>();
  const lr = direction === 'LR';
  let width = 0;
  let height = 0;
  for (const node of nodes.values()) {
    const slot = ranks.get(node.rank) ?? 0;
    ranks.set(node.rank, slot + 1);
    node.x = 12 + (lr ? node.rank : slot) * 208;
    node.y = 12 + (lr ? slot : node.rank) * 90;
    width = Math.max(width, node.x + 192);
    height = Math.max(height, node.y + 62);
  }
  const linesSvg = edges.map(([from, to]) => {
    const a = nodes.get(from)!;
    const b = nodes.get(to)!;
    const x = b.x + (lr ? 0 : 90);
    const y = b.y + (lr ? 25 : 0);
    const path = lr
      ? `M${a.x + 180},${a.y + 25} H${x - 14} V${y} H${x}`
      : `M${a.x + 90},${a.y + 50} V${y - 14} H${x} V${y}`;
    const tip = lr ? `M${x - 6},${y - 4} L${x},${y} L${x - 6},${y + 4}`
      : `M${x - 4},${y - 6} L${x},${y} L${x + 4},${y - 6}`;
    return `<path d="${path} ${tip}" fill="none" stroke="currentColor"/>`;
  }).join('');
  const boxes = [...nodes.values()].map(({ label, x, y }) => {
    const short = label.length > 22 ? `${label.slice(0, 21)}…` : label;
    return `<g><title>${escape(label)}</title><rect x="${x}" y="${y}" width="180" height="50" rx="8"
fill="none" stroke="currentColor"/><text x="${x + 90}" y="${y + 30}" text-anchor="middle" fill="currentColor">${escape(short)}</text></g>`;
  }).join('');
  return `<svg role="img" aria-label="Diagrama Mermaid" width="${width}" height="${height}" xmlns="http://www.w3.org/2000/svg">${linesSvg}${boxes}</svg>`;
}
