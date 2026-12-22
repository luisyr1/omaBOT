<script lang="ts">
  import PresentationDraft from '../../src/lib/PresentationDraft.svelte';
  import { api } from '../../src/lib/api';
  import type { Accepted } from '../../src/lib/types';

  const channelId = 'canal-presentacion-fake';
  const calls: { channel: string; text: string }[] = [];
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    return { message_id: `mensaje-fake-${calls.length}`, channel_id: channel, bot_id: 'bot-fake', delivery: 'started' };
  };
  Object.assign(window, { __presentationDraftTest: { calls } });
</script>

<div style="height:100vh;overflow:auto">
  <PresentationDraft {channelId} onclose={() => {}} />
</div>
