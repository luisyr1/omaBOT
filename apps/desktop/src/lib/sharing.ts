import { invoke } from '@tauri-apps/api/core';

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

export const sharing = {
  save: (source: ShareSource) =>
    invoke<{ path: string; warnings: string[] }>('save_template', { source }),
  previewExternal: (source: ExternalAgent) =>
    invoke<SharePreview>('request', { req: { type: 'preview_external_agent', source } }),
  saveDraft: (source: ExternalAgent, previewId: string) =>
    invoke<{ path: string; warnings: string[] }>('save_external_draft', { source, previewId }),
  preview: (document: string) =>
    invoke<SharePreview>('request', { req: { type: 'preview_template', document } }),
  apply: (document: string, preview_id: string, grants: ShareGrant[]) =>
    invoke<{ bots: string[]; warnings: string[] }>('request', {
      req: { type: 'import_template', document, preview_id, grants },
    }),
};
