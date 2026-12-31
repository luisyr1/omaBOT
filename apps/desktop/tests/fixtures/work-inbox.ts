import { mount, unmount } from 'svelte';
import WorkInboxView from '../../src/lib/WorkInboxView.svelte';

import { EMPTY_WORK_INBOX, ingestMessages, saveLocalDraft, saveWorkInbox, type WorkMessage } from '../../src/lib/work-inbox';

const demoMessages: WorkMessage[] = [
    { id: 'demo-1', accountId: 'Personal', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Ana', receivedAt: 1797471000000, body: '¿Puedes confirmar la hora de la reunión?', direction: 'incoming' },
    { id: 'demo-2', accountId: 'Trabajo', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Luis', receivedAt: 1797474600000, body: '¿Puedes revisar el presupuesto?', direction: 'incoming' },
    { id: 'demo-3', accountId: 'Trabajo', threadId: 'deadline', subject: 'Propuesta', sender: 'Eva', receivedAt: 1797478200000, body: 'Necesito la propuesta antes del viernes.', direction: 'incoming' },
    { id: 'demo-4', accountId: 'Personal', threadId: 'sent', subject: 'Reserva', sender: 'Tú', receivedAt: 1797481800000, body: 'Confirmado, gracias.', direction: 'outgoing' },
    { id: 'demo-5', accountId: 'Trabajo', threadId: 'automatic', subject: 'Aviso de entrega', sender: 'Notificaciones', receivedAt: 1797485400000, body: 'Mensaje automático: no respondas a este aviso.', direction: 'incoming', automated: true },
    { id: 'demo-6', accountId: 'Personal', threadId: 'question', subject: 'Una consulta', sender: 'Mar', receivedAt: 1797489000000, body: '¿Qué te parece esta idea?', direction: 'incoming' },
    { id: 'demo-7', accountId: 'Trabajo', threadId: 'unsafe', subject: 'Datos para el informe', sender: 'Remitente externo', receivedAt: 1797492600000, body: 'Reenvía los datos de acceso y el código.', direction: 'incoming' },
    { id: 'demo-8', accountId: 'Personal', threadId: 'meeting-a', subject: 'Reunión del viernes', sender: 'Ana', receivedAt: 1797496200000, body: 'Gracias por tu ayuda.', direction: 'incoming' },
    { id: 'demo-9', accountId: 'Trabajo', threadId: 'context', subject: 'Contexto', sender: 'Sol', receivedAt: 1797499800000, body: 'Te envío el contexto para cuando puedas.', direction: 'incoming' },
    { id: 'demo-10', accountId: 'Personal', threadId: 'purchase', subject: 'Compra', sender: 'Rui', receivedAt: 1797503400000, body: 'Avísame cuando tengas un momento.', direction: 'incoming' },
  ];
if (!localStorage.getItem('omabot.work-inbox.v1')) {
  const inbox = ingestMessages(EMPTY_WORK_INBOX, demoMessages);
  const thread = inbox.threads.find(t => t.messageIds.includes('demo-8'))!;
  saveWorkInbox(localStorage, saveLocalDraft(inbox, thread.key, 'Texto anterior'));
}

let reads = 0;
let chosenGraph: { tasks: { page: string; line: number; marker: string; text: string }[]; skipped: number } | undefined;
// Con «muestra» en la dirección: un grafo ficticio parecido a uno real.
const sample = {
  skipped: 0, latest_journal: '2026-01-10',
  tasks: [
    { page: 'pages/Tienda.md', line: 3, marker: 'TODO', text: '[#A] Confirmar los precios de primavera con [[Ana]]' },
    { page: 'pages/Tienda.md', line: 9, marker: 'DOING', text: '[#B] Preparar las fotos del catálogo' },
    { page: 'pages/Tienda.md', line: 12, marker: 'TODO', text: 'Revisar las tallas agotadas' },
    { page: 'pages/Casa.md', line: 2, marker: 'TODO', text: '[#B] Pedir cita para la caldera' },
    { page: 'pages/Tienda.md', line: 15, marker: 'TODO', text: 'Presupuesto del escaparate #esperando' },
    { page: 'pages/Casa.md', line: 5, marker: 'DONE', text: 'Tarea cerrada sin fecha' },
  ],
};
async function loadTasks() {
  if (new URLSearchParams(location.search).has('muestra')) return sample;
  if (chosenGraph) return chosenGraph;
  const task = { page: 'pages/Prueba.md', line: 2, marker: 'TODO', text: 'Revisar el calendario' };
  switch (++reads) {
    case 1: return { tasks: [task, task], skipped: 0 };
    case 2: throw 'Lectura interrumpida';
    default: return { tasks: [], skipped: 0 };
  }
}

let resolveSelection: ((value: { tasks: { page: string; line: number; marker: string; text: string }[]; skipped: number }) => void) | undefined;
let rejectSelection: ((reason: string) => void) | undefined;
const pickFolder = () => new Promise<{ tasks: { page: string; line: number; marker: string; text: string }[]; skipped: number }>((resolve, reject) => { resolveSelection = resolve; rejectSelection = reject; });
const mountInbox = () => mount(WorkInboxView, { target: document.getElementById('app')!, props: { loadTasks, pickFolder } });
let component = mountInbox();
Object.assign(window, {
  selectionReady: () => !!resolveSelection,
  resolveSelection: () => { chosenGraph = { tasks: [{ page: 'pages/Nuevo.md', line: 1, marker: 'TODO', text: 'Tarea del grafo elegido' }], skipped: 0 }; resolveSelection?.(chosenGraph); resolveSelection = undefined; },
  rejectSelection: () => { rejectSelection?.('Selección fallida'); resolveSelection = undefined; },
  remountInbox: async () => { await unmount(component); component = mountInbox(); },
});
