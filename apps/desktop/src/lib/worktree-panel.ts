import type { DiffFile, TimelineEntry } from './types';

export function selectedDiffFile(files: DiffFile[], selected: string | null): DiffFile | undefined {
  return files.find((file) => file.path === selected) ?? files[0];
}

export interface FileNode {
  name: string;
  path: string;
  children: FileNode[];
}

/** Forma el árbol con rutas Git, sin convertirlas en URL ni rutas del sistema. */
export function fileTree(paths: string[]): FileNode[] {
  const root: FileNode[] = [];
  const nodes = new Map<string, FileNode>();
  for (const path of paths) {
    let children = root;
    let prefix = '';
    for (const name of path.split('/')) {
      prefix = prefix ? `${prefix}/${name}` : name;
      let node = nodes.get(prefix);
      if (!node) {
        node = { name, path: prefix, children: [] };
        nodes.set(prefix, node);
        children.push(node);
      }
      children = node.children;
    }
  }
  return root;
}

const commandTools = new Set(['bash', 'shell', 'command_execution', 'exec_command', 'shell_command', 'run_command']);
export function isCommandOutput(entry: TimelineEntry): boolean {
  return entry.kind === 'tool' && entry.source === 'engine' && commandTools.has(entry.tool.toLowerCase());
}

/** Clave del borrador local de un Markdown de la tarea. */
export function markdownDraftKey(taskId: string, path: string): string {
  return `omabot-task-md:${taskId}:${path}`;
}

/**
 * Tras guardar, borra el borrador solo si sigue siendo exactamente lo enviado: si se editó
 * o se abrió otro fichero mientras la petición estaba pendiente, el borrador se conserva.
 */
export function clearSavedDraft(
  storage: Pick<Storage, 'getItem' | 'removeItem'> | undefined,
  key: string,
  sent: string,
): boolean {
  if (!storage || storage.getItem(key) !== sent) return false;
  storage.removeItem(key);
  return true;
}
