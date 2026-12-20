<script lang="ts">
  import DocumentDraft from '../../src/lib/DocumentDraft.svelte';
  import { api } from '../../src/lib/api';
  import type { Accepted, ChannelPage, Message } from '../../src/lib/types';

  const channelId = 'canal-origen';
  const page: ChannelPage = { id: 'documento-prueba', title: 'Documento de prueba', version: 5, markdown: 'Intro alfa beta.\n' };
  const calls: { channel: string; text: string }[] = [];
  const replies: Message[] = [];

  // Puente de prueba: representa al motor fake, que responde con un eco del mensaje.
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    const replyId = `respuesta-fake-${calls.length}`;
    replies.push({
      id: replyId, channel_id: channel, author: { kind: 'bot', bot_id: 'bot-fake' },
      text, created_at_ms: calls.length,
    });
    return {
      message_id: `mensaje-${calls.length}`, channel_id: channel, bot_id: 'bot-fake',
      reply_id: replyId, delivery: 'started',
    };
  };
  api.channelHistory = async (channel) => ({ messages: replies.filter((reply) => reply.channel_id === channel) });
  Object.assign(window, { __documentDraftTest: { calls } });
</script>

<DocumentDraft {page} {channelId} onclose={() => {}} />
