import { Channel, invoke } from '@tauri-apps/api/core';
import { createUpdateNotice, readOnlyNotice } from './update.ts';
import { cliAdapter } from './updateCli.ts';

type Storage = Parameters<typeof cliAdapter>[1];

export async function tauriUpdateNotice(storage: Storage = localStorage) {
  const profile = await invoke<string>('update_profile');
  return createUpdateNotice(cliAdapter(profile, storage, (operation, report) => {
    const progress = new Channel<unknown>();
    if (report) progress.onmessage = report;
    return invoke('run_update', { operation, progress });
  }));
}

// Sin el puente de instalación (otra plataforma o binario antiguo) se conserva
// el aviso informativo de la consulta de solo lectura.
export async function desktopUpdateNotice(storage: Storage = localStorage) {
  try {
    return await tauriUpdateNotice(storage);
  } catch {
    return readOnlyNotice(() => invoke('check_update'));
  }
}
