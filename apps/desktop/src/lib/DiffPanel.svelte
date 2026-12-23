<!--
  Cambios de una tarea (#229): lista de ficheros y diff de solo lectura contra su base.
  El botón «Notas» activa los comentarios por línea (#311); las notas
  pendientes se mandan juntas al bot programador de la tarea con «Enviar notas al bot» (un solo
  aviso que le lanza el turno). Las que ya no casan con su línea salen como desfasadas.
  Se recarga sola con `diff_notes_changed` y con «Recargar» (el diff no avisa al cambiar).
-->
<script lang="ts">
  import { selectedDiffFile } from './worktree-panel';
  import { api } from './api';
  import { store } from './store.svelte';
  import type { DiffFile, DiffNote, DiffSide, HunkLine, TaskDiff } from './types';

  interface Props {
    taskId: string;
  }
  let { taskId }: Props = $props();

  /** Lo mismo que MAX_DIFF_NOTE_CHARS y MAX_DIFF_EXTRA_CHARS del protocolo. */
  const MAX_NOTE_CHARS = 4000;

  let diff = $state<TaskDiff | null>(null);
  let notes = $state<DiffNote[]>([]);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let busy = $state(false);
  let sentMsg = $state<string | null>(null);
  /** Línea en la que se escribe una nota. */
  let target = $state<{ path: string; side: DiffSide; line: number; text: string } | null>(null);
  let draft = $state('');
  let extra = $state('');
  let selected = $state<string | null>(null);
  let annotating = $state(false);
  const file = $derived(selectedDiffFile(diff?.files ?? [], selected));

  const pending = $derived(notes.filter((n) => !n.sent_at_ms));

  $effect(() => {
    if (!annotating) return;
    void store.diffNotesVersion[taskId];
    void loadNotes();
  });
  $effect(() => {
    void taskId;
    void loadDiff();
  });

  async function loadDiff() {
    loading = true;
    try {
      diff = await api.taskDiff(taskId);
      error = null;
    } catch (err) {
      diff = null;
      error = String(err);
    } finally {
      loading = false;
    }
  }

  async function loadNotes() {
    try {
      notes = await api.listDiffNotes(taskId);
    } catch (err) {
      error = String(err);
    }
  }

  function reload() {
    void loadDiff();
    if (annotating) void loadNotes();
  }

  /** Lado y número por el que se comenta una línea: el nuevo si existe en él. */
  function anchor(file: DiffFile, l: HunkLine): { path: string; side: DiffSide; line: number } | null {
    if (l.new != null) return { path: file.path, side: 'new', line: l.new };
    if (l.old != null) return { path: file.old_path ?? file.path, side: 'old', line: l.old };
    return null;
  }

  function notesAt(file: DiffFile, l: HunkLine): DiffNote[] {
    return notes.filter(
      (n) =>
        (n.side === 'new' && l.new != null && n.path === file.path && n.line === l.new) ||
        (n.side === 'old' && l.old != null && n.path === (file.old_path ?? file.path) && n.line === l.old),
    );
  }

  function isTarget(file: DiffFile, l: HunkLine): boolean {
    const a = anchor(file, l);
    return !!a && !!target && a.path === target.path && a.side === target.side && a.line === target.line;
  }

  function pick(file: DiffFile, l: HunkLine) {
    const a = anchor(file, l);
    if (!a || busy) return;
    target = isTarget(file, l) ? null : { ...a, text: l.text };
    draft = '';
  }

  async function save() {
    if (!target || !draft.trim() || busy) return;
    busy = true;
    try {
      await api.addDiffNote(taskId, target.path, target.line, target.side, draft.trim());
      target = null;
      draft = '';
      error = null;
      await loadNotes();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  async function remove(n: DiffNote) {
    if (busy) return;
    busy = true;
    try {
      await api.deleteDiffNote(n.id);
      await loadNotes();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  async function send() {
    if (busy || (!pending.length && !extra.trim())) return;
    busy = true;
    sentMsg = null;
    try {
      const sent = await api.sendDiffNotes(taskId, extra.trim() || undefined);
      const who = store.botById(sent.bot_id)?.name ?? 'el bot';
      sentMsg = sent.notes.length === 1 ? `Enviada 1 nota a ${who}.` : `Enviadas ${sent.notes.length} notas a ${who}.`;
      extra = '';
      error = null;
      await loadNotes();
    } catch (err) {
      error = String(err);
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void save();
    } else if (e.key === 'Escape') {
      target = null;
    }
  }

  const STATUS: Record<DiffFile['status'], string> = { added: 'Nuevo', modified: 'Cambiado', deleted: 'Borrado', renamed: 'Movido' };
  const short = (sha: string) => sha.slice(0, 7);
</script>

{#snippet lineContent(l: HunkLine)}
  <span class="n">{l.old ?? ''}</span><span class="n">{l.new ?? ''}</span><span class="sign"
    >{l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : ' '}</span
  ><span class="code">{l.text}</span>
{/snippet}

<div class="diff">
  <div class="bar">
    {#if diff}
      <span class="meta">
        contra <b>{diff.base_ref}</b> ({short(diff.base_sha)}) · {diff.files.length} {diff.files.length === 1 ? 'fichero' : 'ficheros'}
        {#if diff.uncommitted}· {diff.uncommitted} sin confirmar{/if}
      </span>
    {/if}
    <button class="btn small" aria-pressed={annotating} onclick={() => {
      annotating = !annotating;
      target = null;
    }}>Notas</button>
    <button class="btn small" onclick={reload} disabled={loading || !store.connected}>Recargar</button>
  </div>

  {#if error}<p class="error">{error}</p>{/if}

  <div class="files">
    {#if loading && !diff}
      <p class="hint">Cargando los cambios…</p>
    {:else if diff && !diff.files.length}
      <p class="hint">Sin cambios respecto a la rama principal.</p>
    {:else if diff}
      <p class="hint">{annotating ? 'Pulsa una línea para dejarle una nota al bot.' : 'Solo lectura · selecciona un fichero para ver sus cambios.'}</p>
      <div class="file-list" role="group" aria-label="Ficheros con cambios">
        {#each diff.files as f (f.path)}
          <button class="fhead" onclick={() => { selected = f.path; target = null; }} aria-pressed={file?.path === f.path}>
            <span class="st {f.status}">{STATUS[f.status]}</span>
            <span class="path" title={f.path}>{f.old_path ? `${f.old_path} → ` : ''}{f.path}</span>
            <span class="nums"><span class="add">+{f.additions}</span> <span class="del">−{f.deletions}</span></span>
          </button>
        {/each}
      </div>
      {#if file}
        {@const f = file}
        {#key f.path}
          <section class="file patch" aria-label={`Diff de ${f.path}`}>
            {#if f.binary}
              <p class="hint pad">Fichero binario: no hay parche de texto.</p>
            {:else if f.truncated}
              <p class="hint pad">Demasiado grande para mostrarlo aquí.</p>
            {:else if !f.hunks?.length}
              <p class="hint pad">Cambio sin líneas de texto.</p>
            {:else}
              {#each f.hunks ?? [] as h, hi (hi)}
                <div class="hunk">{h.header}</div>
                {#each h.lines as l, li (li)}
                  {#if annotating}
                    <button class="line {l.kind}" class:picked={isTarget(f, l)} onclick={() => pick(f, l)}>
                      {@render lineContent(l)}
                    </button>
                  {:else}
                    <div class="line {l.kind}">{@render lineContent(l)}</div>
                  {/if}
                  {#if annotating}
                    {#each notesAt(f, l) as n (n.id)}
                      <div class="note" class:sent={!!n.sent_at_ms} class:stale={n.outdated}>
                        <span class="ntag">
                          {n.sent_at_ms ? 'enviada' : 'pendiente'}{n.outdated ? ' · desfasada' : ''}
                        </span>
                        <span class="nbody">{n.body}</span>
                        <button class="link" onclick={() => remove(n)} disabled={busy}>Borrar</button>
                      </div>
                    {/each}
                    {#if isTarget(f, l)}
                      <div class="compose">
                        <textarea
                          class="textarea"
                          rows="3"
                          maxlength={MAX_NOTE_CHARS}
                          placeholder="Nota para el bot sobre esta línea (Ctrl+Enter guarda)"
                          bind:value={draft}
                          onkeydown={onKey}
                        ></textarea>
                        <div class="row">
                          <button class="btn small" onclick={() => (target = null)}>Cancelar</button>
                          <button class="btn small primary" onclick={save} disabled={busy || !draft.trim()}>Guardar nota</button>
                        </div>
                      </div>
                    {/if}
                  {/if}
                {/each}
              {/each}
            {/if}
          </section>
        {/key}
      {/if}
      {#if diff.truncated}<p class="hint">Hay muchos cambios: algunos ficheros aparecen sin el detalle de sus líneas.</p>{/if}
    {/if}
  </div>

  {#if annotating}
    <div class="send">
      <textarea
        class="textarea"
        rows="2"
        maxlength={MAX_NOTE_CHARS}
        placeholder="Comentario general (opcional)"
        bind:value={extra}
      ></textarea>
      <div class="row">
        <span class="meta">{pending.length} {pending.length === 1 ? 'pendiente' : 'pendientes'}</span>
        <button
          class="btn small primary"
          onclick={send}
          disabled={busy || !store.connected || (!pending.length && !extra.trim())}>Enviar notas al bot</button
        >
      </div>
      {#if sentMsg}<p class="ok">{sentMsg}</p>{/if}
    </div>
  {/if}
</div>

<style>
  .diff {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
    min-height: 0;
    flex: 1;
  }
  .bar,
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .meta {
    font-size: 12.5px;
    color: var(--muted);
  }
  .meta b {
    color: var(--soft);
  }
  .btn.small {
    padding: 5px 12px;
    font-size: 13px;
  }
  .files {
    flex: 1;
    min-height: 0;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .bar .meta { margin-right: auto; }
  .file-list {
    flex: 0 0 auto;
    max-height: 32%;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--r-2);
  }
  .fhead:hover {
    background: var(--surface-2);
  }
  .fhead[aria-pressed='true'] {
    background: var(--neutral-wash);
    color: var(--text-strong);
    box-shadow: inset 3px 0 var(--blue);
  }
  .patch { flex: 0 1 auto; min-height: 6rem; overflow: auto; }
  .hint {
    margin: 0;
    font-size: 12.5px;
    color: var(--muted);
  }
  .hint.pad {
    padding: 6px 10px;
  }
  .error {
    margin: 0;
    color: var(--red);
    font-size: 13px;
  }
  .ok {
    margin: 0;
    color: var(--green);
    font-size: 13px;
  }
  .file {
    border: 1px solid var(--line);
    border-radius: var(--r-2);
    overflow: hidden;
    background: var(--surface-2);
  }
  .fhead {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    border: 0;
    background: var(--surface);
    min-height: 36px;
    padding: 6px 12px;
    cursor: pointer;
    text-align: left;
    transition: background var(--t-1);
  }
  .st {
    flex: 0 0 5.6em;
    font-size: 12px;
    font-weight: 800;
    color: var(--yellow);
  }
  .st.added {
    color: var(--green);
  }
  .st.deleted {
    color: var(--red);
  }
  .path {
    flex: 1;
    font-family: var(--mono);
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nums {
    font-family: var(--mono);
    font-size: 12px;
  }
  .add {
    color: var(--green);
  }
  .del {
    color: var(--red);
  }
  .hunk {
    font-family: var(--mono);
    font-size: 11.5px;
    color: var(--muted);
    padding: 5px 12px;
    background: var(--bg-dark);
  }
  .line {
    display: flex;
    width: 100%;
    border: 0;
    background: transparent;
    padding: 0;
    font-family: var(--mono);
    font-size: 12px;
    line-height: 1.6;
    color: var(--text);
    text-align: left;
  }
  button.line { cursor: pointer; }
  button.line:hover {
    background: var(--surface);
  }
  /* El color va en el signo y el fondo; el texto se lee como el resto. */
  .line.add .sign {
    color: var(--green);
  }
  .line.del .sign {
    color: var(--red);
  }
  .line.add {
    background: var(--success-wash);
  }
  .line.del {
    background: var(--error-wash);
  }
  .line.picked {
    outline: 2px solid var(--blue);
    outline-offset: -2px;
  }
  .n {
    flex: 0 0 3.2em;
    text-align: right;
    padding-right: 6px;
    color: var(--muted);
    user-select: none;
  }
  .sign {
    flex: 0 0 1.4em;
    text-align: center;
    color: var(--muted);
  }
  .code {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    flex: 1;
    min-width: 0;
  }
  .note {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 8px;
    margin: 4px 10px 6px 4.6em;
    padding: 6px 10px;
    border-left: 3px solid var(--blue);
    background: var(--bg-dark);
    border-radius: var(--r-1);
    font-size: 13px;
  }
  .note.sent {
    opacity: 0.7;
    border-left-color: var(--line);
  }
  .note.stale {
    border-left-color: var(--yellow);
  }
  .ntag {
    font-size: 11.5px;
    font-weight: 800;
    color: var(--muted);
  }
  .nbody {
    flex: 1 1 100%;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .compose {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 4px 10px 8px 4.6em;
  }
  .compose .textarea,
  .send .textarea {
    min-height: 0;
    font-size: 13.5px;
    padding: 8px 10px;
  }
  .compose .row {
    justify-content: flex-end;
  }
  .send {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-top: 1px solid var(--line);
    padding-top: 8px;
  }
  .link {
    border: 0;
    background: transparent;
    padding: 0;
    color: var(--blue);
    font-size: 12px;
    font-weight: 800;
    cursor: pointer;
  }
</style>
