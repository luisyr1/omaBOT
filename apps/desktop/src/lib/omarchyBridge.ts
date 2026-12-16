import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { omarchySession } from './omarchySession';
import { omarchyTheme } from './omarchyTheme';
import { skinState, updateOmarchyTheme } from './skin';

const apply = (value: unknown) => updateOmarchyTheme(omarchyTheme(value));
let tracking = false;
let probe = 0;

export async function detectOmarchy(): Promise<void> {
  if (!isTauri() || tracking) return;
  const id = ++probe;
  const theme = await invoke<unknown>('omarchy_theme').catch(() => null);
  if (id === probe && !tracking) apply(theme);
}

export function connectOmarchy(): void {
  if (!isTauri()) return;
  const epoch = invoke<number>('omarchy_epoch').catch(() => null);
  const session = omarchySession(
    async (receive) => {
      const current = await epoch;
      if (current === null) throw new Error('No se pudo iniciar el seguimiento de Omarchy');
      return listen<[number, number, unknown]>('omarchy-theme', ({ payload: [source, id, value] }) => {
        if (source === current) receive(id, value);
      });
    },
    async (active, session) => {
      const current = await epoch;
      if (current !== null) await invoke('omarchy_follow', { active, session, epoch: current });
    },
    apply,
  );
  const unsubscribe = skinState.subscribe(({ choice }) => {
    const active = choice === 'omarchy';
    if (active === tracking) return;
    tracking = active;
    probe++;
    void session(active);
    if (!active) void detectOmarchy();
  });
  window.addEventListener('pagehide', () => {
    unsubscribe();
    probe++;
    void session(false);
  }, { once: true });
}
