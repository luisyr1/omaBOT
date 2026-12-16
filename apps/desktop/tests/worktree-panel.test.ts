import test from 'node:test';
import assert from 'node:assert/strict';
import { fileTree, isCommandOutput, selectedDiffFile } from '../src/lib/worktree-panel.ts';
import type { DiffFile, TimelineEntry } from '../src/lib/types.ts';

test('el árbol agrupa carpetas por ruta y conserva los nombres de Git', () => {
  const tree = fileTree(['app/bin/main.rs', 'app/lib.rs', 'docs/guía local.md', 'app/bin/main.rs']);
  assert.deepEqual(tree.map(({ name }) => name), ['app', 'docs']);
  assert.deepEqual(tree[0].children.map(({ name }) => name), ['bin', 'lib.rs']);
  assert.deepEqual(tree[0].children[0].children[0], { name: 'main.rs', path: 'app/bin/main.rs', children: [] });
  assert.equal(tree[1].children[0].name, 'guía local.md');
});

test('la lista conserva la selección al recargar y vuelve al primer fichero si desaparece', () => {
  const first: DiffFile = { path: 'app/a.rs', status: 'modified', additions: 1, deletions: 1, binary: false, truncated: false, hunks: [] };
  const second: DiffFile = { ...first, path: 'docs/guía.md', status: 'added' };
  assert.equal(selectedDiffFile([first, second], null), first);
  assert.equal(selectedDiffFile([first, second], second.path), second);
  assert.equal(selectedDiffFile([first], second.path), first);
  assert.equal(selectedDiffFile([], first.path), undefined);
});

test('la terminal solo incluye eventos de órdenes que llegan del motor', () => {
  const tool = { id: 1, ts_ms: 0, kind: 'tool', source: 'engine', tool: 'Bash', args: 'pwd' } satisfies TimelineEntry;
  for (const name of ['Bash', 'shell', 'command_execution']) {
    assert.ok(isCommandOutput({ ...tool, tool: name }));
  }
  assert.equal(isCommandOutput({ ...tool, source: 'omabot', tool: 'Bash' }), false);
  assert.equal(isCommandOutput({ ...tool, tool: 'Read' }), false);
  assert.equal(isCommandOutput({ id: 2, ts_ms: 0, kind: 'error', message: 'No' }), false);
});

test('la plantilla de terminal no tiene entrada ni puente de teclado; solo traspaso por botón', async () => {
  const { readFile } = await import('node:fs/promises');
  const { parse } = await import('svelte/compiler');
  const source = await readFile(new URL('../src/lib/TerminalPanel.svelte', import.meta.url), 'utf8');
  const { fragment } = parse(source, { modern: true });
  const events: string[] = [];
  function visit(value: unknown): void {
    if (Array.isArray(value)) return value.forEach(visit);
    if (!value || typeof value !== 'object') return;
    if ('type' in value && 'name' in value && typeof value.name === 'string') {
      if (value.type === 'RegularElement') assert.ok(!['input', 'textarea', 'form'].includes(value.name));
      if (value.type === 'Attribute' || value.type === 'OnDirective') {
        assert.notEqual(value.name.toLowerCase(), 'contenteditable');
        if (value.type === 'OnDirective') events.push('on' + value.name);
        if (value.type === 'Attribute' && value.name.startsWith('on')) events.push(value.name);
      }
    }
    Object.values(value).forEach(visit);
  }
  visit(fragment);
  assert.deepEqual(events, ['onclick']);
});
