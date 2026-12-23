<script lang="ts">
  import DocumentDraft from '../../src/lib/DocumentDraft.svelte';
  import { api } from '../../src/lib/api';
  import { store } from '../../src/lib/store.svelte';
  import type { Accepted, ChannelPage, Message } from '../../src/lib/types';

  const channelId = 'canal-origen';
  // `?version=` y `?texto=` publican otra versión de la misma página.
  const params = new URLSearchParams(location.search);
  const page: ChannelPage = { id: 'documento-prueba', title: 'Documento de prueba', version: Number(params.get('version') ?? 5), markdown: params.get('texto') ?? 'Intro alfa beta [^1].\n\n[^1]: https://ejemplo.test/fuente\n' };
  const calls: { channel: string; text: string }[] = [];
  const exports: { format: string; input: unknown }[] = [];
  let failPdf = false;
  const replies: Message[] = [];
  // Estado de la Biblioteca fake: solo consta lo que una exportación ha guardado de verdad.
  const library: string[] = [];
  const saveToLibrary = (path: string) => { if (!library.includes(path)) library.push(path); };

  // `?grupo`: canal con varios bots, sin uno que sea el del documento.
  const group = params.has('grupo');
  const answerTo = (id: string, text: string, by = 'bot-fake') => {
    replies.push({ id: `bot-${replies.length}`, channel_id: channelId, author: { kind: 'bot', bot_id: by }, text, in_reply_to: id, created_at_ms: replies.length });
  };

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
  let slow = 0;
  api.channelHistory = async (channel) => {
    if (slow) await new Promise((resolve) => setTimeout(resolve, slow));
    return { messages: replies.filter((reply) => reply.channel_id === channel) };
  };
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
    chat: () => store.draftOf(channelId)?.text ?? '',
    // La persona envía desde el chat lo que hay escrito; el bot contesta a ese mensaje si se le da texto.
    sendChat: (answer?: string) => {
      const id = `humano-${replies.length}`;
      replies.push({ id, channel_id: channelId, author: { kind: 'human' }, text: store.draftOf(channelId)?.text ?? '', created_at_ms: replies.length });
      store.setDraft(channelId, '');
      if (answer !== undefined) answerTo(id, answer);
      return id;
    },
    answerTo,
    // Otro mensaje de la persona en el mismo canal.
    say: (text: string) => {
      const id = `humano-${replies.length}`;
      replies.push({ id, channel_id: channelId, author: { kind: 'human' }, text, created_at_ms: replies.length });
      return id;
    },
    slow: (ms: number) => { slow = ms; },
    calls, exports, library, failPdf: () => { failPdf = true; }, clearLibrary: () => { library.splice(0); },
  } });
  // Cerrar quita la vista, como en el canal; se puede volver a abrir sin recargar.
  let open = $state(true);
</script>

{#if open}<DocumentDraft {page} {channelId} botId={group ? undefined : 'bot-fake'} onclose={() => (open = false)} />{:else}<button type="button" onclick={() => (open = true)}>Volver a abrir</button>{/if}
