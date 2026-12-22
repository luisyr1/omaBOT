<script lang="ts">
  import SpreadsheetDraft from '../../src/lib/SpreadsheetDraft.svelte';
  import { api } from '../../src/lib/api';
  import type { Accepted, ChannelPage } from '../../src/lib/types';

  const channelId = 'canal-hoja-fake';
  const twoColumns = new URLSearchParams(location.search).has('two-columns');
  const page: ChannelPage = {
    id: twoColumns ? 'hoja-prueba-dos-columnas' : 'hoja-prueba', title: 'Presupuesto de prueba', version: 3,
    markdown: twoColumns
      ? '## Presupuesto\n\n```csv\nConcepto,Coste\nServicio,10\n```'
      : '## Presupuesto\n\n```csv\nConcepto,Coste,Total\nServicio,10,=B2*2\n```',
  };
  const calls: { channel: string; text: string }[] = [];
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    return { message_id: `mensaje-fake-${calls.length}`, channel_id: channel, bot_id: 'bot-fake', delivery: 'started' };
  };
  Object.assign(window, { __spreadsheetDraftTest: { calls } });
</script>

<SpreadsheetDraft {page} {channelId} onclose={() => {}} />
