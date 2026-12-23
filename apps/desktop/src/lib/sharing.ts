import { invoke } from './transport.ts';

export type ShareSource =
  | { kind: 'bot'; id: string }
  | { kind: 'team'; channel: string | null }
  | { kind: 'development' };

export type ExternalAgentFormat = 'claude_code' | 'agents_md' | 'open_ai_assistant' | 'soul_md';

export interface ExternalAgent {
  format: ExternalAgentFormat;
  content: string;
  name?: string;
  skill?: string;
}

export interface ShareGrant {
  bot: number;
  capability: string;
}

export type PackRetention = 'missing' | 'edited' | 'shared' | 'has_deliveries' | 'protected' | 'other';

export interface PackRemovalItem {
  kind: string;
  reference: string;
  name: string;
  retention?: PackRetention | null;
  retention_reason?: string | null;
}

export interface PackRemovalPreview {
  pack: string;
  preview_id: string;
  items: PackRemovalItem[];
}

export interface PackRemoved {
  pack: string;
  removed: PackRemovalItem[];
  failed?: PackRemovalFailure[];
}

export interface PackRemovalFailure {
  kind: string;
  reference: string;
  name: string;
  reason: string;
}

export interface SharePreview {
  document: {
    team?: string;
    skills?: { name: string }[];
    bots: {
      name: string;
      template?: string;
      engine: string;
      capabilities?: string[];
      routines?: unknown[];
      skills?: string[];
    }[];
  };
  preview_id: string;
  warnings: string[];
  blocked: boolean;
}

export const MAX_SHARE_BYTES = 128 * 1024;

const REMOVAL_KINDS: Record<string, string> = { bot: 'Bot', channel: 'Canal', skill: 'Habilidad' };

/** Nombre del tipo de recurso para la persona; uno desconocido se muestra como «Elemento». */
export function removalKind(kind: string): string {
  return Object.hasOwn(REMOVAL_KINDS, kind) ? REMOVAL_KINDS[kind] : 'Elemento';
}

/** Por qué se conserva. Un daemon más nuevo puede mandar otro motivo con su propia frase. */
export function removalReason(item: PackRemovalItem): string {
  return item.retention_reason?.trim() || 'omaBOT no puede asegurar que sea solo de este paquete.';
}

/** Separa lo que se quitaría de lo que se conserva; lo que ya no existe solo se cuenta. */
export function splitRemoval(preview: PackRemovalPreview): { removed: PackRemovalItem[]; kept: PackRemovalItem[]; missing: number } {
  return {
    removed: preview.items.filter(item => !item.retention && !item.retention_reason),
    kept: preview.items.filter(item => item.retention !== 'missing' && !!(item.retention || item.retention_reason)),
    missing: preview.items.filter(item => item.retention === 'missing').length,
  };
}

/**
 * ¿Es seguro que una retirada fallida no tocó nada? Solo si omabotd la rechazó antes de empezar o si no
 * llegó a salir de aquí. Con la conexión cortada, sin respuesta o con un fallo interno no se sabe.
 */
export function removalUntouched(error: unknown): boolean {
  const { kind, code, message } = (typeof error === 'object' && error !== null ? error : {}) as { kind?: string; code?: string; message?: string };
  return kind === 'daemon' ? !!code && code !== 'internal' : kind === 'transport' && message === 'sin conexión con omabotd';
}

export const sharing = {
  save: (source: ShareSource) =>
    invoke<{ path: string; warnings: string[] }>('save_template', { source }),
  previewExternal: (source: ExternalAgent) =>
    invoke<SharePreview>('request', { req: { type: 'preview_external_agent', source } }),
  saveDraft: (source: ExternalAgent, previewId: string) =>
    invoke<{ path: string; warnings: string[] }>('save_external_draft', { source, previewId }),
  preview: (document: string) =>
    invoke<SharePreview>('request', { req: { type: 'preview_template', document } }),
  apply: (document: string, preview_id: string, grants: ShareGrant[], origin?: { pack: string; version: number }) =>
    invoke<{ bots: string[]; warnings: string[] }>('request', {
      req: { type: 'import_template', document, preview_id, grants, ...(origin ? { origin } : {}) },
    }),
  previewRemoval: (pack: string) =>
    invoke<PackRemovalPreview>('request', { req: { type: 'preview_pack_removal', pack } }),
  removePack: (pack: string, preview_id: string) =>
    invoke<PackRemoved>('request_structured', { req: { type: 'remove_pack', pack, preview_id } }),
};
