import '@fontsource/nunito/latin-500.css';
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-500.css';
import '@fontsource/jetbrains-mono/latin-700.css';
import './startup.css';
import {
  createWebTransport,
  invoke,
  isWeb,
  setTransport,
  takeWebToken,
  webSocketUrl,
  windowLabel,
} from './lib/transport';
import { initSkin } from './lib/skin';
import { initI18n, language, t } from './lib/i18n';
import { connectOmarchy } from './lib/omarchyBridge';
import { afterStartupFrame, renderStartup } from './lib/startup';

// Versión web local (#1232): el token llega en el fragmento y no se queda en la barra.
const web = isWeb();
const webAuth = web
  ? takeWebToken(location, sessionStorage, (url) => history.replaceState(null, '', url))
  : null;
if (web && webAuth) setTransport(createWebTransport({ url: webSocketUrl(location), auth: webAuth }));
document.documentElement.classList.toggle('web', web);

// La misma página sirve a la ventana principal y al chat rápido (#94), que es otra ventana.
const quick = windowLabel() === 'rapido';
initSkin();
initI18n();
connectOmarchy();
document.documentElement.classList.toggle('quick', quick);
// Cada vista con su propia función: con los dos `import()` en la misma condición, el minificador los
// junta en una sola precarga y el chat rápido sale sin sus estilos (#1668).
const loadQuickChat = () => import('./lib/QuickChat.svelte');
const loadApp = () => import('./App.svelte');
const target = document.getElementById('app')!;
const cached = renderStartup(target, quick);

void afterStartupFrame().then(async (reason) => {
  const frame = reason === 'frame' && !document.hidden;
  performance.mark(frame ? 'omabot:startup-frame' : 'omabot:startup-without-frame');
  if (web && !webAuth) throw new Error('sin token');
  // El primer fotograma solo lo mide la ventana de escritorio.
  if (!web) await invoke('startup_frame', { cached, frame });
  const [{ mount }, { default: View }, { api }, { installLinkHandler, installCodeCopyHandler }] = await Promise.all([
    import('svelte'),
    quick ? loadQuickChat() : loadApp(),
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
  if (status) {
    let activeLanguage: 'es' | 'en' = 'es';
    const unsubscribe = language.subscribe((value) => { activeLanguage = value; });
    unsubscribe();
    status.textContent = t(web ? 'startup.error.web' : 'startup.error.desktop', {}, activeLanguage);
  }
});
