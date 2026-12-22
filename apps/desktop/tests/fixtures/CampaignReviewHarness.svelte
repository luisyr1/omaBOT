<script lang="ts">
  import CampaignReview from '../../src/lib/CampaignReview.svelte';
  import { api } from '../../src/lib/api';
  import type { Accepted } from '../../src/lib/types';

  const channelId = 'canal-campana-fake';
  const sent: { channel: string; text: string }[] = [];
  const copied: string[] = [];
  // Cualquier envío al chat quedaría registrado aquí: la pantalla no debe enviar nada.
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    sent.push({ channel, text });
    return { message_id: `mensaje-fake-${sent.length}`, channel_id: channel, bot_id: 'bot-fake', delivery: 'started' };
  };
  const copyText = async (text: string) => { copied.push(text); };
  Object.assign(window, { __campaignReviewTest: { sent, copied } });
</script>

<div style="height:100vh;overflow:auto">
  <CampaignReview {channelId} {copyText} onclose={() => {}} />
</div>
