<script lang="ts">
  import PresentationDraft from '../../src/lib/PresentationDraft.svelte';
  import { api } from '../../src/lib/api';
  import './skin-param';
  import type { Accepted, Message } from '../../src/lib/types';

  const channelId = 'canal-presentacion-fake';
  const calls: { channel: string; text: string }[] = [];
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    return { message_id: `mensaje-fake-${calls.length}`, channel_id: channel, bot_id: 'bot-fake', delivery: 'started', reply_id: `respuesta-fake-${calls.length}` } as Accepted;
  };
  /** Lo que contesta el bot al último envío; se ve al pulsar «Traer respuesta». */
  const replies: Message[] = [];
  const reply = (text: string) => void replies.push({ id: `respuesta-fake-${calls.length}`, channel_id: channelId, author: { kind: 'bot', bot_id: 'bot-fake' }, text } as unknown as Message);
  api.channelHistory = async () => ({ messages: replies }) as Awaited<ReturnType<typeof api.channelHistory>>;
  Object.assign(window, { __presentationDraftTest: { calls, reply } });
  // Cerrar quita la vista, como en el canal; se puede volver a abrir sin recargar.
  let open = $state(true);
</script>

<div style="height:100vh;overflow:auto">
  {#if open}<PresentationDraft {channelId} onclose={() => (open = false)} />{:else}<button type="button" onclick={() => (open = true)}>Volver a abrir</button>{/if}
</div>
