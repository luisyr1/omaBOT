import type { Plugin, PluginKind } from './types';

type Destination = { kind: PluginKind; base: string; name: string };
export interface ForgeGuideState {
  attempt?: { destination: Destination; known: string[]; phase: 'saving' | 'uncertain' };
}

export function forgeBase(kind: PluginKind, value: string): string | undefined {
  const raw = value.trim();
  if (!raw) return kind === 'github' ? '' : undefined;
  try {
    const url = new URL(raw);
    if (!/^https?:\/\//i.test(raw) || !url.hostname || url.username || url.password || /[?#]/.test(raw)) return undefined;
    return raw.replace(/\/+$/, '');
  } catch {
    return undefined;
  }
}

export async function saveThroughForgeGuide(
  state: ForgeGuideState, destination: Destination, plugins: Plugin[],
  send: () => Promise<Plugin | null>,
) {
  if (state.attempt) return { status: 'blocked' } as const;
  state.attempt = { destination, known: plugins.map(({ id }) => id), phase: 'saving' };
  try {
    const plugin = await send();
    state.attempt = undefined;
    return plugin ? { status: 'saved', plugin } as const : { status: 'rejected' } as const;
  } catch {
    if (state.attempt) state.attempt.phase = 'uncertain';
    return { status: 'uncertain' } as const;
  }
}

export function reconcileForgeGuide(state: ForgeGuideState, plugins: Plugin[]) {
  const attempt = state.attempt;
  if (attempt?.phase !== 'uncertain') return false;
  const { kind, base, name } = attempt.destination;
  const matches = plugins.filter((p) => !attempt.known.includes(p.id) && p.kind === kind &&
    (p.config.base_url ?? '') === base && (!name || p.display_name === name));
  if (matches.length !== 1) return false;
  state.attempt = undefined;
  return true;
}
