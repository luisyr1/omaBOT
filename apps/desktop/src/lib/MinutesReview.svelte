<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './api';
  import { chooseMinutesEntry, parseTextMinutes, type MinutesDraft, type MinutesStatus } from './minutes';
  import { store } from './store.svelte';

  let text = $state('');
  let source = $state('acta-pegada.txt');
  let draft = $state<MinutesDraft | undefined>(store.minutesDraft ?? undefined);
  let active = $state(0);
  let error = $state('');
  let busy = $state(false);
  let result = $state<{ created: number; changes: { title: string; previous_title?: string }[]; already_imported: boolean }>();
  let prepared = $state(false);
  let proposalId = $state<string>();
  let editor = $state<HTMLTextAreaElement>();
  let fileInput = $state<HTMLInputElement>();
  const statuses: { status: MinutesStatus; label: string }[] = [
    { status: 'accepted', label: 'Acuerdo' },
    { status: 'pending', label: 'Pendiente' },
    { status: 'rejected', label: 'Descartar' },
  ];

  async function readFile(file?: File) {
    if (!file) return;
    if (!file.name.toLowerCase().endsWith('.txt')) {
      error = 'Elige un fichero .txt.';
      return;
    }
    source = file.name;
    text = await file.text();
    draft = undefined;
    store.minutesDraft = null;
    result = undefined;
    error = '';
  }

  async function parse() {
    draft = await parseTextMinutes(source, text);
    store.minutesDraft = draft;
    active = 0;
    prepared = false;
    result = undefined;
    error = '';
  }

  function setStatus(index: number, status: MinutesStatus) {
    if (!draft) return;
    draft = { ...draft, entries: chooseMinutesEntry(draft.entries, index, status) };
    store.minutesDraft = draft;
    active = index;
    prepared = false;
    proposalId = undefined;
  }

  async function onReviewKey(event: KeyboardEvent) {
    if (!draft?.entries.length) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      active = (active + (event.key === 'ArrowDown' ? 1 : draft.entries.length - 1)) % draft.entries.length;
      await tick();
      document.getElementById(`minute-status-${active}`)?.focus();
    } else if (event.altKey && ['a', 'p', 'r'].includes(event.key.toLowerCase())) {
      event.preventDefault();
      const status = ({ a: 'accepted', p: 'pending', r: 'rejected' } as const)[event.key.toLowerCase() as 'a' | 'p' | 'r'];
      setStatus(active, status);
    }
  }

  async function propose() {
    if (!draft || busy || !proposalId) return;
    busy = true;
    error = '';
    try {
      const response = await api.confirmMinutes(proposalId);
      result = { created: response.created.length, changes: response.changes.map(({ title, previous_title }) => ({ title, previous_title })), already_imported: response.already_imported };
      proposalId = undefined;
    } catch (cause) {
      error = String(cause);
    } finally {
      busy = false;
    }
  }

  async function prepare() {
    if (!draft || busy) return;
    busy = true;
    error = '';
    try {
      proposalId = (await api.prepareMinutes(draft)).proposal_id;
      prepared = true;
    } catch (cause) {
      error = String(cause);
    } finally {
      busy = false;
    }
  }
</script>

<main class="minutes">
  <header>
    <div><h1>Revisar acta</h1><p>Importación local de texto. Solo se proponen como tareas los acuerdos que aceptes.</p></div>
    <button class="btn" type="button" onclick={() => { store.view = { kind: 'tasks' }; }}>Volver al tablero</button>
  </header>

  {#if !draft}
    <label for="minute-source">Pegar texto del acta</label>
    <textarea bind:this={editor} bind:value={text} id="minute-source" rows="12" placeholder="ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha"></textarea>
    <div class="actions">
      <button class="btn" type="button" onclick={() => fileInput?.click()}>Abrir TXT</button>
      <input bind:this={fileInput} class="file-input" aria-label="Elegir fichero TXT" type="file" accept=".txt,text/plain" onchange={(event) => void readFile(event.currentTarget.files?.[0])} />
      <button class="btn primary" type="button" onclick={parse}>Revisar texto</button>
    </div>
  {:else}
    <p class="source">Fuente: {draft.source} · versión {draft.version}</p>
    {#if draft.partial_transcript}<p class="notice" role="status">Entrada vacía o parcial. Confirma los campos que falten antes de continuar.</p>{/if}
    {#if !draft.entries.length}<p>No se encontraron líneas etiquetadas. Puedes volver y completar el texto; no se creará ninguna tarea.</p>{/if}
    <section aria-label="Acuerdos y pendientes">
      {#each draft.entries as entry, index (index)}
        <article class:current={active === index}
          onfocusin={() => { active = index; }}>
          <div class="row">
            <label for={`text-${index}`}>Texto</label>
          <input id={`text-${index}`} value={entry.text} oninput={(event) => { draft!.entries[index].text = event.currentTarget.value; store.minutesDraft = draft!; prepared = false; proposalId = undefined; }} />
          </div>
          <p class="citation">Línea {entry.line_start}: <q>{entry.excerpt}</q></p>
          <div class="row">
            <label for={`owner-${index}`}>Responsable (opcional)</label>
            <input id={`owner-${index}`} value={entry.owner ?? ''} placeholder="Por confirmar" oninput={(event) => { draft!.entries[index].owner = event.currentTarget.value || undefined; store.minutesDraft = draft!; prepared = false; proposalId = undefined; }} />
          </div>
          <div class="row">
            <label for={`date-${index}`}>Fecha (opcional)</label>
            <input id={`date-${index}`} value={entry.due_date ?? ''} placeholder="Por confirmar" oninput={(event) => { draft!.entries[index].due_date = event.currentTarget.value || undefined; store.minutesDraft = draft!; prepared = false; proposalId = undefined; }} />
          </div>
          <div class="choices" role="group" aria-label={`Estado de ${entry.text}`}>
            {#each statuses as choice}
              <button id={choice.status === 'accepted' ? `minute-status-${index}` : undefined}
                type="button" aria-pressed={entry.status === choice.status}
                onkeydown={onReviewKey} onclick={() => setStatus(index, choice.status)}>{choice.label}</button>
            {/each}
          </div>
        </article>
      {/each}
    </section>
    <div class="actions">
      <button class="btn" type="button" onclick={() => { text = draft!.source_text; source = draft!.source; draft = undefined; store.minutesDraft = null; result = undefined; }}>Corregir texto</button>
      {#if !prepared}
        <button class="btn primary" type="button" disabled={!draft.entries.some((entry) => entry.status === 'accepted' && entry.text.trim())}
          onclick={() => void prepare()}>{busy ? 'Validando…' : 'Preparar propuestas'}</button>
      {:else}
        <button class="btn primary" type="button" disabled={busy || !proposalId || !draft.entries.some((entry) => entry.status === 'accepted' && entry.text.trim())}
          onclick={() => void propose()}>{busy ? 'Guardando…' : `Confirmar y crear ${draft.entries.filter((entry) => entry.status === 'accepted' && entry.text.trim()).length} tareas`}</button>
      {/if}
    </div>
    {#if prepared}
      <section class="proposal" aria-label="Propuestas preparadas">
        <h2>Confirma estas tareas</h2>
        {#each draft.entries.filter((entry) => entry.status === 'accepted' && entry.text.trim()) as entry}
          <p><strong>{entry.text}</strong> · línea {entry.line_start}{entry.owner ? ` · ${entry.owner}` : ' · responsable por confirmar'}{entry.due_date ? ` · ${entry.due_date}` : ' · fecha por confirmar'}</p>
        {/each}
      </section>
    {/if}
  {/if}
  {#if result}
    <div role="status">
      <p>{result.already_imported ? 'Esta versión ya estaba importada.' : `Importación: ${result.created} tareas nuevas y ${result.changes.length} diferencias.`}</p>
      {#each result.changes as change}
        <p>{change.previous_title ? `${change.previous_title} → ${change.title}` : `Nuevo: ${change.title}`}</p>
      {/each}
    </div>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <p class="help">El formato reconoce líneas <code>ACUERDO:</code> y <code>PENDIENTE:</code>. Flechas arriba/abajo seleccionan; Alt+A, Alt+P o Alt+R cambia el estado.</p>
</main>

<style>
  .minutes { max-width: 900px; margin: auto; padding: 2rem; overflow: auto; height: 100%; }
  header, .actions, .row, .choices { display: flex; align-items: center; gap: .75rem; }
  header, .actions { justify-content: space-between; }
  textarea, input { box-sizing: border-box; width: 100%; padding: .65rem; }
  textarea { margin: .5rem 0 1rem; }
  .file-input { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
  article { border: 1px solid var(--border, #888); border-radius: .6rem; padding: 1rem; margin: .75rem 0; }
  article.current { outline: 2px solid var(--accent, #6477c8); }
  .row { margin: .5rem 0; }
  .row label { min-width: 12rem; }
  .citation, .help, .source { color: var(--muted, #777); }
  .notice { padding: .75rem; background: var(--surface-warn, #fff4d8); }
  .choices { flex-wrap: wrap; margin-top: .75rem; }
  button[aria-pressed="true"] { font-weight: 700; outline: 2px solid currentColor; }
</style>
