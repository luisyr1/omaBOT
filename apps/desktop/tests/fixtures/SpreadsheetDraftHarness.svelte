<script lang="ts">
  import SpreadsheetDraft from '../../src/lib/SpreadsheetDraft.svelte';
  import { api } from '../../src/lib/api';
  import './skin-param';
  import type { Accepted, ChannelPage, Message } from '../../src/lib/types';

  const channelId = 'canal-hoja-fake';
  // `?version=` y `?hoja=` publican otra versión de la misma página.
  const params = new URLSearchParams(location.search);
  const twoColumns = params.has('two-columns');
  // `?caso=presupuesto` publica una hoja con más cuerpo y `?filas=`, una hoja larga.
  const long = Number(params.get('filas'));
  const csv = long ? ['Pedido,Cliente,Unidades,Precio,Total', ...Array.from({ length: long - 1 }, (_, i) => `P-${i + 1},Cliente ${i % 40},${i % 9 + 1},${i % 50 + 5},=C${i + 2}*D${i + 2}`)].join('\n')
    : params.get('caso') === 'presupuesto' ? 'Concepto,Proveedor,Unidades,Precio,Total\nSillas,Taller Norte,12,40,=C2*D2\nMesas,Taller Norte,4,150,=C3*D3\nLámparas,Luz Clara,6,35,=C4*D4\nAlfombra,Tejidos Sur,1,220,=C5*D5\nTransporte,Ruta Sur,1,90,=C6*D6\nTotal,,,,=SUM(E2:E6)'
      : params.get('hoja');
  const page: ChannelPage = {
    id: twoColumns ? 'hoja-prueba-dos-columnas' : 'hoja-prueba', title: 'Presupuesto de prueba', version: Number(params.get('version') ?? 3),
    markdown: csv ? `\`\`\`csv\n${csv}\n\`\`\`` : twoColumns
      ? '## Presupuesto\n\n```csv\nConcepto,Coste\nServicio,10\n```'
      : '## Presupuesto\n\n```csv\nConcepto,Coste,Total\nServicio,10,=B2*2\n```',
  };
  const calls: { channel: string; text: string }[] = [];
  api.sendMessage = async (channel, text): Promise<Accepted> => {
    calls.push({ channel, text });
    return { message_id: `mensaje-fake-${calls.length}`, channel_id: channel, bot_id: 'bot-fake', delivery: 'started', reply_id: `respuesta-fake-${calls.length}` } as Accepted;
  };
  /** Lo que contesta el bot al último envío; se ve al pulsar «Traer respuesta». */
  const replies: Message[] = [];
  const reply = (text: string) => void replies.push({ id: `respuesta-fake-${calls.length}`, channel_id: channelId, author: { kind: 'bot', bot_id: 'bot-fake' }, text } as unknown as Message);
  api.channelHistory = async () => ({ messages: replies }) as Awaited<ReturnType<typeof api.channelHistory>>;
  Object.assign(window, { __spreadsheetDraftTest: { calls, reply } });
  // Cerrar quita la vista, como en el canal; se puede volver a abrir sin recargar.
  let open = $state(true);
</script>

{#if open}<SpreadsheetDraft {page} {channelId} onclose={() => (open = false)} />{:else}<button type="button" onclick={() => (open = true)}>Volver a abrir</button>{/if}
