/** Chat rápido real con un puente Tauri ficticio (#128). Sin daemon, red ni cuota.
 * `?destinos=1`: solo el principal (Faro); `?destinos=2`: además el último bot de la app (Nube). */
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '../src/startup.css';
import { mount } from 'svelte';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import QuickChat from '../src/lib/QuickChat.svelte';
import { api } from '../src/lib/api';
import { LAST_BOT_KEY } from '../src/lib/quick';

const query = new URLSearchParams(location.search);
const twoTargets = query.get('destinos') === '2';
const mascot = { kind: 'gota', material: 'mixto', eyes: 'pastillas', gaze: 'frente', color: '#7aa2f7' };
const front = { id: 'bot-faro', name: 'Faro', is_front: true, channel_id: 'canal-faro', mascot };
const direct = { id: 'bot-nube', name: 'Nube', is_front: false, channel_id: 'canal-nube', mascot };
const sends: { channel: string; text: string; clientId: string }[] = [];

try {
  if (twoTargets) localStorage.setItem(LAST_BOT_KEY, direct.id);
  else localStorage.removeItem(LAST_BOT_KEY);
} catch { /* Sin almacenamiento: queda solo el principal. */ }

mockWindows('rapido');
mockIPC(() => null, { shouldMockEvents: true });
Object.assign(api, {
  connection: async () => ({ state: 'connected', socket: 'simulado' }),
  listBots: async () => (twoTargets ? [front, direct] : [front]),
  listChannels: async () => [{ id: 'canal-general', name: 'general' }, { id: 'canal-nube', name: 'nube' }],
  botStates: async () => [],
  listQuestions: async () => [],
  listTemplates: async () => ({ templates: [], groups: [] }),
  quickTake: async () => null,
  listMessages: async () => [],
  quickHide: async () => {},
  quickOpenInApp: async () => {},
  async sendMessage(channel: string, text: string, _files: unknown, _mode: unknown, { clientId }: { clientId: string }) {
    sends.push({ channel, text, clientId });
    // El acuse tarda un poco, como el daemon: deja ver el botón desactivado mientras tanto.
    await new Promise((resolve) => setTimeout(resolve, 150));
    return { delivery: 'queued' };
  },
});

Object.assign(window, { __quick: { sends } });

const target = document.querySelector<HTMLElement>('#app');
if (!target) throw new Error('Falta el contenedor de la galería');
mount(QuickChat, { target });

// Lista cuando el editor está conectado y tiene el foco que le da el propio componente.
const deadline = Date.now() + 5000;
const waitReady = () => {
  const input = document.querySelector('textarea');
  if (input && !input.disabled && document.activeElement === input && input.placeholder.startsWith('Escribe a')) {
    document.documentElement.dataset.galleryReady = 'true';
  } else if (Date.now() < deadline) setTimeout(waitReady, 20);
};
waitReady();
