<script lang="ts">
  import ContactsReview from '../../src/lib/ContactsReview.svelte';
  import { api } from '../../src/lib/api';
  import type { ContactsCsvReview } from '../../src/lib/contacts-review';
  import { contactsSession, pendingContacts } from '../../src/lib/contacts-session';
  import { bigCsv, daemonReview } from './contacts-daemon';
  import '../../src/lib/work-views.css';

  // Puente de prueba: devuelve una revisión fija, como la que daría el daemon para el CSV
  // ficticio de la prueba. Las reglas no se repiten aquí: solo se comprueba la pantalla.
  const requests: string[] = [];
  const downloads: { name: string; text: string }[] = [];
  const sent: string[] = [];
  const review: ContactsCsvReview = {
    rows: [
      { row: 2, class: 'unique', class_label: 'Única o primera aparición', eligible: true, exclusion_cause: null, reason: 'El archivo indica permiso y no consta baja.', position: 1 },
      { row: 3, class: 'exact_duplicate', class_label: 'Duplicado exacto', eligible: true, exclusion_cause: null, reason: 'El archivo indica permiso y no consta baja. Repite una fila anterior: es el mismo contacto.', position: 1 },
      { row: 4, class: 'uncertain_match', class_label: 'Coincidencia dudosa', eligible: true, exclusion_cause: null, reason: 'El archivo indica permiso y no consta baja. Otra fila tiene el mismo correo y datos distintos: revísalas.', position: 2 },
      { row: 5, class: 'uncertain_match', class_label: 'Coincidencia dudosa', eligible: true, exclusion_cause: null, reason: 'El archivo indica permiso y no consta baja. Otra fila tiene el mismo correo y datos distintos: revísalas.', position: 2 },
      { row: 6, class: 'unique', class_label: 'Única o primera aparición', eligible: false, exclusion_cause: 'unsubscribed', reason: 'Consta una baja en esta fila o en otra con el mismo correo.', position: null },
    ],
    missing_columns: [],
    unique_contacts: 3,
    exact_duplicates: 1,
    uncertain_rows: 2,
    excluded_rows: 1,
    eligible_contacts: 2,
    ranking: 'Orden de los aptos: orden de fila, porque no hay columnas de interés ni de fecha.',
    possible_matches: [],
    possible_matches_truncated: false,
    eligible_csv: 'Correo,Nombre,Empresa,Baja,Permiso\r\nana@example.com,Ana,Sur,no,si\r\nleo@example.com,Leo,Norte,no,si\r\n',
  };
  const SIMPLE = 'Correo,Nombre,Empresa,Baja,Permiso\n'
    + 'ana@example.com,Ana,Sur,no,si\nana@example.com,Ana,Sur,no,si\nleo@example.com,Leo,Norte,no,si\n'
    + 'leo@example.com,Leonardo,Norte,no,si\nmar@example.com,Mar,Este,si,si\n';
  // `holdNext()` deja la siguiente respuesta pendiente hasta `release()`, para editar mientras tanto.
  let held: Promise<void> | null = null;
  let release = () => {};
  const holdNext = () => { held = new Promise<void>((resolve) => { release = resolve; }); };
  api.reviewContactsCsv = async (csv) => {
    requests.push(csv);
    if (held) { const wait = held; held = null; await wait; }
    if (csv.startsWith('roto')) throw new Error('CSV con comillas sin cerrar');
    return csv.replaceAll('\r', '') === SIMPLE ? review : daemonReview(csv);
  };
  api.sendMessage = async (_channel, text) => { sent.push(text); throw new Error('no se envía nada en esta prueba'); };
  // La descarga no llega al disco: se guarda el archivo que se habría bajado.
  const blobs = new Map<string, Blob>();
  const createObjectURL = URL.createObjectURL.bind(URL);
  URL.createObjectURL = (blob: Blob | MediaSource) => {
    const url = createObjectURL(blob);
    if (blob instanceof Blob) blobs.set(url, blob);
    return url;
  };
  const click = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function (this: HTMLAnchorElement) {
    const blob = blobs.get(this.href);
    if (!this.download || !blob) { click.call(this); return; }
    const name = this.download;
    void blob.text().then((text) => downloads.push({ name, text }));
  };
  let open = $state(true);
  let channel = $state('uno');
  const go = (id: string) => { channel = id; open = true; };
  Object.assign(window, { __contactsReviewTest: { requests, downloads, sent, holdNext, release: () => release(), go, bigCsv, contactsSession, pendingContacts } });
</script>

<div class="wv" id="vista">
  {#if open}
    {#key channel}<ContactsReview channelId={channel} onclose={() => (open = false)} />{/key}
  {:else}
    <p id="contacts-closed">Revisión cerrada.</p>
  {/if}
</div>

<style>
  /* Como `.pages`: la vista se desplaza por dentro. */
  #vista { height: 100vh; box-sizing: border-box; overflow: auto; padding: 1.25rem; overflow-wrap: anywhere; }
</style>
