<script lang="ts">
  import ExamplePacks from '../../src/lib/ExamplePacks.svelte';
  import { sharing, type PackRemovalPreview } from '../../src/lib/sharing';
  import { store } from '../../src/lib/store.svelte';

  store.connection = { state: 'connected', socket: 'prueba', capabilities: [] };
  // Cualquier llamada que instale o cambie algo quedaría apuntada: consultar no debe hacer ninguna.
  const calls: string[] = [];
  /** Lo que falla la próxima vez, y si el paquete se ha quitado de verdad. */
  let next: unknown;
  let gone = false;
  const failing = () => { const error = next; next = undefined; if (error) throw error; };
  sharing.apply = async () => { calls.push('apply'); return { bots: [], warnings: [] }; };
  sharing.removePack = async (pack, previewId) => {
    calls.push(`remove:${pack}:${previewId}`);
    failing();
    return { pack, removed: [{ kind: 'bot', reference: 'ref-interna-1', name: 'Correo y agenda' }, { kind: 'channel', reference: 'ref-interna-3', name: '#preparar-manana' }] };
  };
  sharing.previewRemoval = async (pack): Promise<PackRemovalPreview> => {
    calls.push(`preview:${pack}`);
    failing();
    if (pack !== 'morning' || gone) throw `el paquete «${pack}» no tiene una instalación registrada`;
    return { pack, preview_id: 'vista-1', items: [
      { kind: 'bot', reference: 'ref-interna-1', name: 'Correo y agenda' },
      { kind: 'bot', reference: 'ref-interna-2', name: 'Resumen', retention: 'edited', retention_reason: 'Lo has cambiado desde que se instaló.' },
      { kind: 'channel', reference: 'ref-interna-3', name: '#preparar-manana' },
      { kind: 'skill', reference: 'ref-interna-4', name: 'preparar-manana', retention: 'shared', retention_reason: 'Lo usa otro paquete o un bot que no es de este.' },
      { kind: 'bot', reference: 'ref-interna-5', name: 'ref-interna-5', retention: 'missing', retention_reason: 'Ya no existe: lo has borrado o ha desaparecido.' },
    ] };
  };
  Object.assign(window, { __packRemovalTest: { calls, fail: (error: unknown, removed = false) => { next = error; gone = removed; }, connected: (on: boolean) => { store.connection = { ...store.connection, state: on ? 'connected' : 'disconnected' }; } } });
</script>

<div style="height:100vh;overflow:auto"><ExamplePacks /></div>
