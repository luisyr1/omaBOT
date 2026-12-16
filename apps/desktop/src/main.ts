import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-500.css';
import '@fontsource/jetbrains-mono/latin-700.css';
import './startup.css';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { initSkin } from './lib/skin';
import { connectOmarchy } from './lib/omarchyBridge';
import { afterStartupFrame, renderStartup } from './lib/startup';

// La misma página sirve a la ventana principal y al chat rápido (#94), que es otra ventana.
const quick = getCurrentWindow().label === 'rapido';
initSkin();
connectOmarchy();
document.documentElement.classList.toggle('quick', quick);
const target = document.getElementById('app')!;
const cached = renderStartup(target, quick);

void afterStartupFrame().then(async (reason) => {
  const frame = reason === 'frame' && !document.hidden;
  performance.mark(frame ? 'omabot:startup-frame' : 'omabot:startup-without-frame');
  await invoke('startup_frame', { cached, frame });
  const [{ mount }, { default: View }, { api }, { installLinkHandler, installCodeCopyHandler }] = await Promise.all([
    import('svelte'),
    quick ? import('./lib/QuickChat.svelte') : import('./App.svelte'),
    import('./lib/api'),
    import('./lib/markdown'),
  ]);
  // Los enlaces de los mensajes se abren fuera, nunca dentro de la ventana (#529).
  installLinkHandler((url) => { api.openUrl(url).catch(() => {}); });
  installCodeCopyHandler();
  target.replaceChildren();
  mount(View, { target });
}).catch(() => {
  const status = target.querySelector('[role="status"]');
  if (status) status.textContent = 'No se pudo abrir omaBOT. Cierra la ventana y vuelve a intentarlo.';
});
