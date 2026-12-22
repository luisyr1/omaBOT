<script lang="ts">
  import DocumentDraft from '../../src/lib/DocumentDraft.svelte';
  import { api } from '../../src/lib/api';
  import type { Accepted, ChannelPage, Message } from '../../src/lib/types';

  const channelId = 'canal-origen';
  const page: ChannelPage = { id: 'documento-prueba', title: 'Documento de prueba', version: 5, markdown: 'Intro alfa beta [^1].\n\n[^1]: https://ejemplo.test/fuente\n' };
  const calls: { channel: string; text: string }[] = [];
  const exports: { format: string; input: unknown }[] = [];
  let failPdf = false;
  const replies: Message[] = [];
  // Estado de la Biblioteca fake: solo consta lo que una exportación ha guardado de verdad.
  const library: string[] = [];
  const saveToLibrary = (path: string) => { if (!library.includes(path)) library.push(path); };

  // Puente de prueba: representa al motor fake, que responde con un eco del mensaje.
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    const replyId = `respuesta-fake-${calls.length}`;
    const payload = JSON.parse(text) as { edited_text?: string };
    const replyText = payload.edited_text
      ? JSON.stringify({ ...payload, edited_text: payload.edited_text
        .replace('Intro alfa beta', 'Inicio alfa beta')
        .replace('fuente\n', 'fuente-revisada\n') })
      : text;
    replies.push({
      id: replyId, channel_id: channel, author: { kind: 'bot', bot_id: 'bot-fake' },
      text: replyText, created_at_ms: calls.length,
    });
    return {
      message_id: `mensaje-${calls.length}`, channel_id: channel, bot_id: 'bot-fake',
      reply_id: replyId, delivery: 'started',
    };
  };
  api.channelHistory = async (channel) => ({ messages: replies.filter((reply) => reply.channel_id === channel) });
  api.exportOfficeReportDocx = async (input) => {
    exports.push({ format: 'DOCX', input });
    const path = '/biblioteca/informe.docx';
    saveToLibrary(path);
    return { file: { source: 'workspace', path }, name: 'informe.docx', size: 10, warnings: [] };
  };
  api.exportOfficeReportPdf = async (input) => {
    exports.push({ format: 'PDF', input });
    if (failPdf) throw new Error('fallo fake de PDF');
    const path = '/biblioteca/informe.pdf';
    saveToLibrary(path);
    return { file: { source: 'workspace', path }, name: 'informe.pdf', size: 10, warnings: [] };
  };
  api.exportOfficeReportTemplate = async (input) => {
    exports.push({ format: 'TEMPLATE', input });
    const docx = '/biblioteca/plantilla.docx';
    const pdf = '/biblioteca/plantilla.pdf';
    saveToLibrary(docx);
    saveToLibrary(pdf);
    return { docx: { source: 'workspace', path: docx }, pdf: { source: 'workspace', path: pdf }, warnings: [] };
  };
  Object.assign(window, { __documentDraftTest: {
    calls, exports, library, failPdf: () => { failPdf = true; }, clearLibrary: () => { library.splice(0); },
  } });
</script>

<DocumentDraft {page} {channelId} botId="bot-fake" onclose={() => {}} />
