import '../../src/app.css';
import { mount } from 'svelte';
import PublishedWorkView from '../../src/lib/PublishedWorkView.svelte';
import { setLanguagePreference } from '../../src/lib/i18n';
import type { PublishedInbox, PublishedItem } from '../../src/lib/published-work';

setLanguagePreference('es');
const params = new URLSearchParams(location.search);
document.documentElement.dataset.skin = params.get('skin') ?? 'noche';
const real: Partial<PublishedItem>[] = [
  { title: 'Confirmar los precios de primavera', priority: 'high', group: 'Tienda', detail: 'Falta la respuesta del proveedor.', date: '2026-12-29' },
  { title: 'Preparar las fotos del catálogo', state: 'in_progress', group: 'Tienda' },
  { title: 'Pedir cita para la caldera', group: 'Casa', url: 'https://ejemplo.test/citas' },
  { title: 'Presupuesto del escaparate', state: 'waiting', group: 'Tienda', detail: 'Esperando a Ana.' },
];
const items = Array.from({ length: 63 }, (_, i): PublishedItem => ({
  id: `t${i}`, title: `Tarea de ejemplo ${i}`, state: 'pending', priority: i % 5 ? 'normal' : 'low', group: i % 2 ? 'Oficina' : 'Casa', ...real[i],
}));
const inbox: PublishedInbox = { bot_id: 'b', revision: 1, updated_at_ms: Date.UTC(2026, 11, 28, 14, 30), items,
  requests: [
    { item_id: 't2', action: 'done', requested_at_ms: 0 },
    { item_id: 't6', action: 'waiting', requested_at_ms: 0, failure: 'unfinished' },
    { item_id: 't8', action: 'done', requested_at_ms: 0, failure: 'interrupted' },
  ] };
mount(PublishedWorkView, { target: document.getElementById('app')!, props: { inbox, botName: 'Boss', onAsk: async () => {}, onTalk: () => {} } });
