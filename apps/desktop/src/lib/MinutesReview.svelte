<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './api';
  import { chooseMinutesEntry, parseTextMinutes, type MinutesDraft, type MinutesStatus } from './minutes';
  import { store } from './store.svelte';
  import './work-views.css';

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

<main class="minutes wv">
  <header>
    <div><h1>Revisar acta</h1><p>Importación local de texto. Solo se proponen como tareas los acuerdos que aceptes.</p></div>
    <button class="btn quiet" type="button" onclick={() => { store.view = { kind: 'tasks' }; }}>Volver al tablero</button>
  </header>

  {#if !draft}
    <label for="minute-source">Pegar texto del acta</label>
    <textarea bind:this={editor} bind:value={text} id="minute-source" rows="12" placeholder={'ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha'}></textarea>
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
        <article class={entry.status} class:current={active === index}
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
      <section class="proposal appear" aria-label="Propuestas preparadas">
        <h2>Confirma estas tareas</h2>
        {#each draft.entries.filter((entry) => entry.status === 'accepted' && entry.text.trim()) as entry}
          <p><strong>{entry.text}</strong> · línea {entry.line_start}{entry.owner ? ` · ${entry.owner}` : ' · responsable por confirmar'}{entry.due_date ? ` · ${entry.due_date}` : ' · fecha por confirmar'}</p>
        {/each}
      </section>
    {/if}
  {/if}
  {#if result}
    <div class="notice done appear" role="status">
      <p>{result.already_imported ? 'Esta versión ya estaba importada.' : `Importación: ${result.created} tareas nuevas y ${result.changes.length} diferencias.`}</p>
      {#each result.changes as change}
        <p>{change.previous_title ? `${change.previous_title} → ${change.title}` : `Nuevo: ${change.title}`}</p>
      {/each}
    </div>
  {/if}
  {#if error}<p class="notice bad" role="alert">{error}</p>{/if}
  <p class="help">El formato reconoce líneas <code>ACUERDO:</code> y <code>PENDIENTE:</code>. Flechas arriba/abajo seleccionan; Alt+A, Alt+P o Alt+R cambia el estado.</p>
</main>

<style>
  .minutes { min-width: 0; height: 100%; overflow: auto; padding: 34px clamp(12px, 3vw, 32px) 48px; font-weight: 500; }
  .minutes > :global(*) { max-width: 780px; margin-inline: auto; }
  header, .actions { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: 10px; }
  header { margin-bottom: 22px; }
  h1 { margin: 0; font-size: 28px; font-weight: 800; letter-spacing: -.01em; color: var(--text-strong); }
  h2 { margin: 0 0 8px; font-size: 16px; color: var(--text-strong); }
  p { margin: 0; overflow-wrap: anywhere; }
  header p, .citation, .help, .source { color: var(--muted); font-size: 13.5px; }
  .minutes > label { display: block; margin-bottom: 6px; font-size: 13.5px; color: var(--soft); }
  .minutes > textarea { display: block; width: 100%; padding: 18px 20px; border-radius: var(--r-2); }
  .minutes > .actions { margin-top: 14px; }
  .minutes > .help { margin-top: 20px; }
  .file-input { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
  article { display: grid; gap: 10px; margin-top: 10px; padding: 16px 18px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); transition: box-shadow var(--t-2), background-color var(--t-3); }
  article.current { box-shadow: 0 0 0 1px var(--control-line), var(--lift-2); }
  article.rejected { background: var(--neutral-wash); }
  .row { display: grid; grid-template-columns: 11rem minmax(0, 1fr); align-items: center; gap: 4px 12px; }
  .row label { font-size: 13px; color: var(--soft); }
  .row input { width: 100%; }
  .notice { margin-block: 12px; padding: 10px 14px; border-radius: var(--r-2); background: var(--warning-wash); color: var(--text-strong); font-size: 14px; }
  .notice.bad { background: var(--error-wash); }
  .notice.done { background: var(--success-wash); }
  .choices { display: flex; flex-wrap: wrap; gap: 2px; width: fit-content; padding: 3px; border-radius: 12px; background: var(--bg-dark); }
  .choices button { min-height: 34px; padding: 5px 16px; border: 0; border-radius: 9px; background: none; color: var(--muted); font-size: 13.5px; font-weight: 600; cursor: pointer; transition: background-color var(--t-2), color var(--t-1); }
  .choices button:hover { color: var(--text-strong); }
  .choices button[aria-pressed='true'] { background: var(--surface); color: var(--text-strong); box-shadow: var(--edge), var(--lift-1); }
  .choices button[aria-pressed='true']::before { content: ''; display: inline-block; width: 7px; height: 7px; margin-inline-end: 7px; border-radius: 50%; background: var(--yellow); vertical-align: 1px; }
  .accepted .choices button[aria-pressed='true']::before { background: var(--green); }
  .rejected .choices button[aria-pressed='true']::before { background: var(--muted); }
  .proposal { display: grid; gap: 6px; margin-top: 16px; padding: 16px 18px; border-radius: var(--r-3); background: var(--success-wash); font-size: 14px; }
  .proposal strong { color: var(--text-strong); }
  @media (max-width: 600px) { .row { grid-template-columns: minmax(0, 1fr); } }
</style>
