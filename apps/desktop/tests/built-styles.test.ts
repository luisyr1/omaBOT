// Cada vista que se carga aparte trae sus estilos (#1668). Se mira lo compilado: el minificador
// puede juntar dos `import()` de una misma condición en una sola precarga, y entonces una de las
// dos vistas sale sin su CSS. En desarrollo no se nota.
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { build, parseAst } from 'vite';

interface Chunk { file: string; css?: string[]; imports?: string[] }
type Node = { type: string; [key: string]: any };

function* walk(node: unknown): Generator<Node> {
  if (Array.isArray(node)) for (const child of node) yield* walk(child);
  else if (node && typeof node === 'object') {
    if (typeof (node as Node).type === 'string') yield node as Node;
    for (const child of Object.values(node)) yield* walk(child);
  }
}

test('lo compilado precarga los estilos de cada vista, también los del chat rápido', { timeout: 120_000 }, async () => {
  const outDir = mkdtempSync(join(tmpdir(), 'ob-dist-'));
  try {
    await build({
      root: fileURLToPath(new URL('..', import.meta.url)),
      logLevel: 'error',
      build: { outDir, emptyOutDir: true, reportCompressedSize: false },
    });
    const manifest: Record<string, Chunk> = JSON.parse(readFileSync(join(outDir, '.vite/manifest.json'), 'utf8'));
    const byFile = new Map(Object.values(manifest).map((chunk) => [basename(chunk.file), chunk]));
    const stylesOf = (chunk: Chunk, seen = new Set<Chunk>()): string[] => {
      if (seen.has(chunk)) return [];
      seen.add(chunk);
      return [...(chunk.css ?? []), ...(chunk.imports ?? []).flatMap((key) => stylesOf(manifest[key], seen))];
    };
    const checked = new Set<string>();

    for (const name of readdirSync(join(outDir, 'assets')).filter((file) => file.endsWith('.js'))) {
      // Los de la página y los de quien carga la vista ya están puestos.
      const importer = byFile.get(name);
      const present = new Set([...(manifest['index.html'].css ?? []), ...(importer ? stylesOf(importer) : [])]);
      const ast = [...walk(parseAst(readFileSync(join(outDir, 'assets', name), 'utf8')))];
      const table = ast.find((n) => n.type === 'VariableDeclarator' && n.id.name === '__vite__mapDeps');
      const files = [...walk(table)].filter((n) => n.type === 'Literal' && typeof n.value === 'string').map((n) => n.value as string);
      // La precarga más ajustada que envuelve cada `import()`, con los estilos que pide.
      for (const call of ast) {
        if (call.type !== 'CallExpression' || call.arguments.length < 2) continue;
        const deps = call.arguments[1];
        const mapped = deps.type === 'CallExpression' && deps.callee.name === '__vite__mapDeps';
        if (!mapped && !(deps.type === 'ArrayExpression' && !deps.elements.length)) continue;
        const loaded: string[] = mapped ? deps.arguments[0].elements.map((n: Node) => files[n.value]) : [];
        for (const imported of walk(call.arguments[0])) {
          if (imported.type !== 'ImportExpression') continue;
          const target = basename(String(imported.source.value));
          const chunk = byFile.get(target);
          assert.ok(chunk, `${target} está en el manifiesto`);
          const missing = stylesOf(chunk).filter((css) => !present.has(css) && !loaded.includes(css));
          assert.deepEqual(missing, [], `${name} carga ${target} sin sus estilos`);
          checked.add(target.replace(/-[\w-]{8}\.js$/, ''));
        }
      }
    }
    assert.ok(checked.has('QuickChat'), 'el chat rápido se ha comprobado');
    assert.ok(checked.has('App'), 'la ventana principal se ha comprobado');
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});
