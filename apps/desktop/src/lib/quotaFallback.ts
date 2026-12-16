import type { EngineEntry, FallbackConfig } from './types';

/** No cambiar la política de una lista ya configurada ni ofrecerla a un daemon anterior. */
export function quotaMode(config: FallbackConfig): boolean {
  return config.quota_only === true ||
    (config.quota_only === false && !config.engines.length && !config.wait_for_reset);
}

export function quotaCandidates(entries: EngineEntry[], primary: string): EngineEntry[] {
  return entries.filter(({ id, kind }) =>
    id !== primary &&
    !(primary === 'codex' && id === 'codex-app') &&
    (kind === 'api' || id === 'claude' || id === 'codex-app' || id === 'fake'));
}

export function fallbackSettings(quota: boolean, auxiliary: string, text: string, wait: boolean): FallbackConfig {
  if (quota) return { quota_only: true, engines: auxiliary ? [auxiliary] : [], wait_for_reset: false };
  return { quota_only: false, engines: text.split(/[,\s]+/).filter(Boolean), wait_for_reset: wait };
}
