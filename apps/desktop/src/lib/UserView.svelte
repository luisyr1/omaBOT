<!--
  Ajustes → Sobre ti: el USER.md común a todos los agentes (quién eres, cómo te gusta que te
  hablen, contexto que deben conocer). Lo escribes tú; los agentes lo leen en cada mensaje.

  Encima, las propuestas de los agentes para mejorarlo (#218, `user_profile_propose`): cada
  una se acepta tal cual, se edita y se acepta, o se rechaza (con confirmación aquí mismo).
  Aceptar añade el texto al final de USER.md en el daemon; mientras el editor tenga cambios
  sin guardar no se puede aceptar, para no pisar ni lo uno ni lo otro.
-->
<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api } from './api';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';
  import { MAX_PROFILE_PROPOSAL_CHARS, byteLength, type IdentityFile, type ProfileProposal } from './types';

  let file = $state<IdentityFile | null>(null);
  let content = $state('');
  let saving = $state(false);
  let error = $state<string | null>(null);
  let saved = $state(false);

  /** Propuesta en edición antes de aceptarla, y su texto. */
  let editing = $state<string | null>(null);
  let editText = $state('');
  /** Propuesta pendiente de confirmar el rechazo. */
  let confirming = $state<string | null>(null);
  let deciding = $state(false);
  let proposalError = $state<string | null>(null);
  /** Lo último aceptado, para decir qué ha entrado en USER.md. */
  let accepted = $state<string | null>(null);

  const bytes = $derived(byteLength(content));
  const limit = $derived(file?.max_bytes ?? 16 * 1024);
  const dirty = $derived(!!file && content !== file.content);
  const proposals = $derived(store.profileProposals);
  const editChars = $derived([...editText.trim()].length);

  onMount(() => {
    void load();
  });

  // Cuando se acepta una propuesta (aquí o en otra ventana), USER.md cambia: se recarga si
  // no hay nada sin guardar en el editor.
  let firstRun = true;
  $effect(() => {
    void store.userFileVersion;
    if (firstRun) {
      firstRun = false;
      return;
    }
    if (untrack(() => !dirty)) void load();
  });

  async function load() {
    try {
      const f = await api.getUserFile();
      file = f;
      content = f.content;
    } catch (err) {
      error = `No se pudo leer USER.md: ${err}`;
    }
  }

  async function save(e: Event) {
    e.preventDefault();
    if (saving || bytes > limit) return;
    saving = true;
    error = null;
    saved = false;
    accepted = null;
    try {
      file = await api.putUserFile(content);
      content = file.content;
      saved = true;
    } catch (err) {
      error = String(err);
    } finally {
      saving = false;
    }
  }

  function who(p: ProfileProposal): string {
    return store.botById(p.bot_id)?.name ?? 'Un agente retirado';
  }

  function when(ms: number): string {
    return new Date(ms).toLocaleString('es', { dateStyle: 'medium', timeStyle: 'short' });
  }

  /** Quita la propuesta de la lista sin esperar al evento (que llega igual). */
  function drop(id: string) {
    store.profileProposals = store.profileProposals.filter((p) => p.id !== id);
  }

  async function decide(op: () => Promise<void>) {
    if (deciding) return;
    deciding = true;
    proposalError = null;
    try {
      await op();
    } catch (err) {
      proposalError = String(err);
      // Puede que ya estuviera decidida (otra ventana): se vuelve a pedir la lista.
      store.profileProposals = await api.listProfileProposals().catch(() => store.profileProposals);
    } finally {
      deciding = false;
    }
  }

  const accept = (p: ProfileProposal, edited?: string) =>
    decide(async () => {
      const res = await api.acceptProfileProposal(p.id, edited);
      drop(p.id);
      file = res.file;
      content = res.file.content;
      saved = false;
      editing = null;
      accepted = res.proposal.accepted_text ?? res.proposal.text;
    });

  const reject = (p: ProfileProposal) =>
    decide(async () => {
      await api.rejectProfileProposal(p.id);
      drop(p.id);
      confirming = null;
    });

  function startEdit(p: ProfileProposal) {
    confirming = null;
    editing = p.id;
    editText = p.text;
  }

  /** Ctrl+Enter (o Cmd+Enter) confirma; Enter solo es un salto de línea. */
  function submitOnCtrlEnter(ev: KeyboardEvent, action: () => void) {
    if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) {
      ev.preventDefault();
      action();
    }
  }
</script>

<form class="page" onsubmit={save}>
  <div class="page-inner">
    <header>
      <h1>Sobre ti</h1>
      <p class="lede">
        Lo que todos tus agentes deben saber de ti: quién eres, a qué te dedicas, cómo prefieres que te hablen.
        Lo leen en cada mensaje, junto a su alma y sus instrucciones.
      </p>
    </header>

    {#if proposals.length}
      <section class="card proposals" aria-labelledby="proposals-title">
        <SectionHead id="proposals-title" title="Propuestas de tus agentes"
          hint="Tus agentes no pueden cambiar USER.md: te proponen qué añadir y tú decides. Lo que aceptes se añade al final y lo ven todos desde su siguiente mensaje.">
          <span class="pill warn">{proposals.length} {proposals.length === 1 ? 'pendiente' : 'pendientes'}</span>
        </SectionHead>
        {#if dirty}
          <p class="result warn" role="status">Guarda o deshaz tus cambios en USER.md antes de aceptar una propuesta.</p>
        {/if}
        <ul class="list">
          {#each proposals as p (p.id)}
            <li>
              <div class="meta">
                <span class="who">{who(p)}</span>
                <span class="date">{when(p.created_at_ms)}</span>
              </div>
              {#if editing === p.id}
                <!-- svelte-ignore a11y_autofocus -->
                <textarea
                  class="textarea"
                  rows="3"
                  bind:value={editText}
                  aria-label="Editar la propuesta antes de aceptarla"
                  autofocus
                  onkeydown={(ev) =>
                    submitOnCtrlEnter(ev, () => {
                      if (!dirty && editText.trim()) void accept(p, editText);
                    })}
                ></textarea>
                <div class="row">
                  <small class:over={editChars > MAX_PROFILE_PROPOSAL_CHARS}
                    >{editChars} de {MAX_PROFILE_PROPOSAL_CHARS} caracteres · Ctrl+Enter</small
                  >
                  <span class="spacer"></span>
                  <button type="button" class="btn" onclick={() => (editing = null)}>Cancelar</button>
                  <button
                    type="button"
                    class="btn primary"
                    disabled={deciding ||
                      dirty ||
                      !editText.trim() ||
                      editChars > MAX_PROFILE_PROPOSAL_CHARS ||
                      !store.connected}
                    onclick={() => accept(p, editText)}>Aceptar</button
                  >
                </div>
              {:else}
                <p class="text">{p.text}</p>
                {#if p.reason}<p class="reason"><span>Por qué:</span> {p.reason}</p>{/if}
                {#if confirming === p.id}
                  <div class="row confirm" role="alert">
                    <span>¿Rechazar esta propuesta? No se añadirá a USER.md.</span>
                    <span class="spacer"></span>
                    <button type="button" class="btn" onclick={() => (confirming = null)}>Cancelar</button>
                    <button type="button" class="btn danger armed" disabled={deciding} onclick={() => reject(p)}
                      >Rechazar</button
                    >
                  </div>
                {:else}
                  <div class="row">
                    <button
                      type="button"
                      class="btn primary"
                      disabled={deciding || dirty || !store.connected}
                      onclick={() => accept(p)}>Aceptar</button
                    >
                    <button type="button" class="btn" disabled={deciding} onclick={() => startEdit(p)}
                      >Editar y aceptar</button
                    >
                    <span class="spacer"></span>
                    <button
                      type="button"
                      class="link danger"
                      onclick={() => {
                        editing = null;
                        confirming = p.id;
                      }}>Rechazar</button
                    >
                  </div>
                {/if}
              {/if}
            </li>
          {/each}
        </ul>
        {#if proposalError}
          <p class="result bad" role="alert">{proposalError}</p>
        {/if}
      </section>
    {/if}

    <section class="card">
      <SectionHead title="Lo que saben de ti" hint="Escríbelo como se lo contarías a alguien que empieza a trabajar contigo.">
        {#if file}<span class="pill {dirty ? 'warn' : content.trim() ? 'ok' : 'off'}" role="status">{dirty ? 'Sin guardar' : content.trim() ? 'Guardado' : 'Vacío'}</span>{/if}
      </SectionHead>
      <label class="field">
        <span>USER.md</span>
        <textarea
          class="textarea"
          rows="14"
          bind:value={content}
          disabled={!file}
          placeholder={'Me llamo…\nTrabajo en…\nPrefiero respuestas cortas y en español.'}
        ></textarea>
        <small class:over={bytes > limit}>Markdown libre · {(bytes / 1024).toFixed(1)} de {limit / 1024} KiB</small>
      </label>
      {#if file}
        <p class="hint">
          En disco: <code>{file.path}</code>. Si lo cambias a mano, vale desde el siguiente mensaje. No pongas aquí
          contraseñas ni claves.
        </p>
      {/if}
    </section>

    {#if error}
      <p class="result bad" role="alert">{error}</p>
    {:else if saved && !dirty}
      <p class="result ok" role="status">Guardado.</p>
    {:else if accepted && !dirty}
      <p class="result ok">Añadido a USER.md: «{accepted}».</p>
    {/if}

    <div class="actions">
      <span class="spacer"></span>
      <button type="submit" class="btn primary" disabled={saving || !dirty || bytes > limit || !store.connected}>
        {saving ? 'Guardando…' : 'Guardar'}
      </button>
    </div>
  </div>
</form>

<style>
  textarea {
    font-family: var(--mono);
    font-size: 13px;
    line-height: 1.5;
  }
  .over {
    color: var(--red);
  }
  code {
    word-break: break-all;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .spacer {
    flex: 1;
  }
  .result.warn {
    color: var(--yellow);
    margin: 10px 0 0;
  }
  .list {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .list li {
    padding: 14px 0;
    border-bottom: 1px solid var(--line);
  }
  .list li:last-child {
    border-bottom: 0;
  }
  .list textarea {
    width: 100%;
    min-height: 0;
    margin-top: 6px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
    font-weight: 800;
    color: var(--muted);
  }
  .who {
    color: var(--cyan);
  }
  .text {
    margin: 4px 0 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text);
  }
  .reason {
    margin: 4px 0 0;
    font-size: 13px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .reason span {
    font-weight: 800;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 10px;
    flex-wrap: wrap;
  }
  .confirm {
    font-weight: 700;
    color: var(--red);
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--blue);
    font-weight: 800;
    cursor: pointer;
    font-size: 13px;
  }
  .link.danger {
    color: var(--red);
  }
</style>
