<!--
  Pestaña «Memoria» del editor de agentes (#152): las entradas de su MEMORY.md con fecha y
  origen, para verlas, buscarlas, editarlas, borrarlas (con confirmación aquí mismo) o
  apuntar otras a mano. Los cambios van al momento al daemon (list/add/update/forget/
  clear_memory), no con «Guardar cambios», y se recarga sola con cada `memory_changed`.

  Ordenado (#374): fijar entradas (el ordenado no las toca), caducidad («hasta»), el ordenado
  periódico (encendido, cada cuántos días y con qué motor), «Ordenar ahora» (la propuesta llega
  como tarjeta en «Ahora mismo») y «Deshacer» el último cambio automático.

  Vive dentro del <form> del editor: ningún botón es de envío y Enter en la búsqueda no
  envía el formulario.
-->
<script lang="ts">
  import { api } from './api';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';
  import {
    MAX_MEMORY_ENTRY_CHARS,
    MEMORY_TIDY_OUTCOME_LABELS,
    type BotMemory,
    type MemoryEntry,
    type MemoryTidyConfig,
    type MemoryTidyInfo,
  } from './types';

  interface Props {
    botId: string;
    botName: string;
    /** ¿Tiene la capacidad `memory` (en el formulario, aunque no esté guardada)? */
    canRemember: boolean;
    /** Activa la capacidad en el formulario (hay que guardar el agente después). */
    onEnable: () => void;
  }
  let { botId, botName, canRemember, onEnable }: Props = $props();

  let memory = $state<BotMemory | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let query = $state('');
  let draft = $state('');
  /** Entrada en edición y su texto. */
  let editing = $state<string | null>(null);
  let editText = $state('');
  /** Entrada pendiente de confirmar el borrado. */
  let confirming = $state<string | null>(null);
  let confirmingAll = $state(false);
  /** Caducidad de la entrada nueva (`AAAA-MM-DD`), opcional. */
  let draftUntil = $state('');
  /** Ordenado de la memoria: lo último que se sabe (petición o `memory_tidy_changed`). */
  let tidyLoaded = $state<MemoryTidyInfo | null>(null);
  const tidy = $derived(store.memoryTidy[botId] ?? tidyLoaded);
  let tidyError = $state<string | null>(null);
  let tidyEngine = $state('');
  const today = new Date().toISOString().slice(0, 10);

  const entries = $derived(memory?.entries ?? []);
  /** Las primeras `outside` (las más antiguas) no entran en su prompt. */
  const outside = $derived(memory ? Math.max(0, entries.length - memory.in_prompt) : 0);
  /** Las más recientes primero, con su posición en el fichero. */
  const shown = $derived(
    entries
      .map((e, i) => ({ e, i }))
      .filter(({ e }) => !query.trim() || e.text.toLowerCase().includes(query.trim().toLowerCase()))
      .reverse(),
  );
  const draftChars = $derived([...draft.trim()].length);
  const editChars = $derived([...editText.trim()].length);

  // Carga al abrir y cada vez que cambia (la persona desde aquí o el bot con memory_add).
  $effect(() => {
    void store.memoryVersion[botId];
    void load();
  });

  $effect(() => {
    void botId;
    void loadTidy();
  });

  async function loadTidy() {
    try {
      tidyLoaded = await api.getMemoryTidy(botId);
      tidyEngine = tidyLoaded.config.engine ?? '';
    } catch (err) {
      tidyError = `No se pudo leer el ordenado: ${err}`;
    }
  }

  async function tidyOp(op: () => Promise<MemoryTidyInfo | BotMemory>) {
    tidyError = null;
    try {
      const r = await op();
      if ('snapshots' in r) store.memoryTidy[botId] = r;
      else {
        memory = r;
        await loadTidy();
      }
    } catch (err) {
      tidyError = String(err);
    }
  }

  const setTidy = (patch: Partial<MemoryTidyConfig>) =>
    tidy && tidyOp(() => api.setMemoryTidy(botId, { ...tidy.config, ...patch }));

  function when(ms?: number): string {
    return ms ? new Date(ms).toLocaleString('es-ES', { dateStyle: 'medium', timeStyle: 'short' }) : '';
  }

  async function load() {
    try {
      memory = await api.listMemory(botId);
      error = null;
      // Si lo que se editaba o se iba a borrar ya no está igual, se suelta.
      if (editing && !memory.entries.some((e) => e.id === editing)) editing = null;
      if (confirming && !memory.entries.some((e) => e.id === confirming)) confirming = null;
    } catch (err) {
      error = `No se pudo leer su memoria: ${err}`;
    }
  }

  async function run(op: () => Promise<BotMemory>, after?: () => void) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      memory = await op();
      after?.();
    } catch (err) {
      error = String(err);
      // Si otro la cambió entre medias, se enseña como está ahora.
      void load();
    } finally {
      busy = false;
    }
  }

  const add = () =>
    run(
      () => api.addMemory(botId, draft, draftUntil || undefined),
      () => {
        draft = '';
        draftUntil = '';
      },
    );

  const pin = (e: MemoryEntry) => run(() => api.pinMemory(botId, e.id, !e.pinned));

  function startEdit(e: MemoryEntry) {
    confirming = null;
    editing = e.id;
    editText = e.text;
  }

  const saveEdit = (id: string) =>
    run(
      () => api.updateMemory(botId, id, editText),
      () => (editing = null),
    );

  const forget = (id: string) =>
    run(
      () => api.forgetMemory(botId, id),
      () => (confirming = null),
    );

  const clearAll = () =>
    run(
      () => api.clearMemory(botId),
      () => (confirmingAll = false),
    );

  function origin(e: MemoryEntry): string {
    if (e.origin === 'bot') return `Lo apuntó ${botName}`;
    if (e.origin === 'person') return 'Lo apuntaste tú';
    return 'Escrito a mano';
  }

  /** Ctrl+Enter (o Cmd+Enter) confirma; Enter solo es un salto de línea. */
  function submitOnCtrlEnter(ev: KeyboardEvent, action: () => void) {
    if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) {
      ev.preventDefault();
      action();
    }
  }
</script>

<section class="card">
  <SectionHead title="Lo que recuerda {botName}"
    hint="Entra en su prompt en cada mensaje, después de lo que sabe de ti. Los cambios de esta pestaña se guardan al momento.">
    {#if memory}
      <span class="pill" class:warn={memory.bytes > memory.max_bytes * 0.9}>
        {entries.length}
        {entries.length === 1 ? 'entrada' : 'entradas'} · {(memory.bytes / 1024).toFixed(1)} de {memory.max_bytes / 1024} KiB
      </span>
    {/if}
  </SectionHead>

  {#if !canRemember}
    <p class="hint notice">
      {botName} no puede apuntar nada por su cuenta: solo ve lo que escribas aquí.
      <button type="button" class="link" onclick={onEnable}>Darle «Recordar cosas»</button>
      (y guarda el agente).
    </p>
  {/if}
  {#if outside > 0 && memory}
    <p class="result warn" role="status">
      Solo las {memory.in_prompt} entradas más recientes caben en su prompt ({memory.prompt_limit_chars} caracteres); {outside === 1 ? 'la más antigua no la ve' : `las ${outside} más antiguas no las ve`}. Borra o resume las que ya no sirvan.
    </p>
  {/if}

  <div class="add">
    <textarea
      class="textarea"
      rows="2"
      bind:value={draft}
      placeholder="Algo que quieres que recuerde: «Los lunes trabajo desde casa»…"
      aria-label="Nueva entrada"
      onkeydown={(ev) => submitOnCtrlEnter(ev, () => draft.trim() && void add())}
    ></textarea>
    <div class="row">
      <small class:over={draftChars > MAX_MEMORY_ENTRY_CHARS}>{draftChars} de {MAX_MEMORY_ENTRY_CHARS} caracteres · Ctrl+Enter</small>
      <span class="spacer"></span>
      <label class="until" title="Si es temporal, el último día que vale: al siguiente pasa al archivo">
        Hasta <input class="input" type="date" min={today} bind:value={draftUntil} aria-label="Caduca el" />
      </label>
      <button
        type="button"
        class="btn primary"
        disabled={busy || !draft.trim() || draftChars > MAX_MEMORY_ENTRY_CHARS || !store.connected}
        onclick={add}>Apuntar</button
      >
    </div>
  </div>
</section>

<section class="card">
  {#if entries.length > 3}
    <input
      class="input search"
      type="search"
      bind:value={query}
      placeholder="Buscar en su memoria…"
      aria-label="Buscar en su memoria"
      onkeydown={(ev) => ev.key === 'Enter' && ev.preventDefault()}
    />
  {/if}

  {#if !memory}
    {#if !error}<p class="blank" role="status">Leyendo su memoria…</p>{/if}
  {:else if !entries.length}
    <p class="blank">Todavía no recuerda nada.</p>
  {:else if !shown.length}
    <p class="blank">Nada contiene «{query.trim()}».</p>
  {:else}
    <ul class="entries">
      {#each shown as { e, i } (e.id)}
        <li class:faded={i < outside}>
          <div class="meta">
            {#if e.date}<span class="date">{e.date}</span>{/if}
            <span class="who" class:bot={e.origin === 'bot'}>{origin(e)}</span>
            {#if e.pinned}<span class="pinned">fijada</span>{/if}
            {#if e.until}<span class="out">hasta {e.until}</span>{/if}
            {#if e.protected && !e.pinned}<span class="safe" title="El ordenado no puede borrarla ni reescribirla">protegida</span>{/if}
            {#if i < outside}<span class="out">el bot no la recibe</span>{/if}
          </div>
          {#if editing === e.id}
            <!-- svelte-ignore a11y_autofocus -->
            <textarea
              class="textarea"
              rows="3"
              bind:value={editText}
              aria-label="Editar entrada"
              autofocus
              onkeydown={(ev) => submitOnCtrlEnter(ev, () => void saveEdit(e.id))}
            ></textarea>
            <div class="row">
              <small class:over={editChars > MAX_MEMORY_ENTRY_CHARS}>{editChars} de {MAX_MEMORY_ENTRY_CHARS} caracteres</small>
              <span class="spacer"></span>
              <button type="button" class="btn" onclick={() => (editing = null)}>Cancelar</button>
              <button
                type="button"
                class="btn primary"
                disabled={busy || !editText.trim() || editChars > MAX_MEMORY_ENTRY_CHARS}
                onclick={() => saveEdit(e.id)}>Guardar</button
              >
            </div>
          {:else}
            <p class="text">{e.text}</p>
            {#if confirming === e.id}
              <div class="row confirm" role="alert">
                <span>¿Borrar esta entrada? {botName} dejará de recordarla.</span>
                <span class="spacer"></span>
                <button type="button" class="btn" onclick={() => (confirming = null)}>Cancelar</button>
                <button type="button" class="btn danger armed" disabled={busy} onclick={() => forget(e.id)}>Borrar</button>
              </div>
            {:else}
              <div class="row actions">
                <button type="button" class="link" onclick={() => startEdit(e)}>Editar</button>
                <button
                  type="button"
                  class="link"
                  disabled={busy}
                  title="Una entrada fijada no la toca el ordenado de la memoria"
                  onclick={() => pin(e)}>{e.pinned ? 'Soltar' : 'Fijar'}</button
                >
                <button
                  type="button"
                  class="link danger"
                  onclick={() => {
                    editing = null;
                    confirming = e.id;
                  }}>Borrar</button
                >
              </div>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if error}
    <p class="result bad" role="alert">{error}</p>
  {/if}

  {#if entries.length}
    <div class="row clear">
      {#if confirmingAll}
        <span class="confirm-text" role="alert">
          Se borrarán las {entries.length} entradas y {botName} no recordará nada. No se puede deshacer.
        </span>
        <span class="spacer"></span>
        <button type="button" class="btn" onclick={() => (confirmingAll = false)}>Cancelar</button>
        <button type="button" class="btn danger armed" disabled={busy} onclick={clearAll}>Sí, borrar todo</button>
      {:else}
        <span class="spacer"></span>
        <button type="button" class="btn danger" onclick={() => (confirmingAll = true)}>Borrar toda la memoria</button>
      {/if}
    </div>
  {/if}
  {#if memory}
    <p class="hint path">En disco: <code>{memory.path}</code>. Una entrada por punto; si lo cambias a mano, vale desde su siguiente mensaje.</p>
  {/if}
</section>

<section class="card">
  <SectionHead title="Ordenado de la memoria" hint="Cada cierto tiempo, un modelo propone una versión ordenada y tú decides.">
    {#if tidy}<span class="pill {tidy.config.enabled ? 'ok' : 'off'}">{tidy.config.enabled ? `Cada ${tidy.config.every_days} días` : 'Apagado'}</span>{/if}
  </SectionHead>
  <details class="more">
    <summary>Cómo funciona</summary>
    <p class="hint">
      Cada cierto tiempo, omaBOT pide a un modelo, sin herramientas, una versión ordenada: fusiona lo repetido, saca al
      archivo lo que ya no sirve y señala lo que se contradice. Llega como una tarjeta en «Ahora mismo» que aceptas o
      descartas; lo tuyo, lo fijado y tus decisiones no se tocan. Lo caducado («hasta») sale solo cada día, sin modelo.
    </p>
  </details>
  {#if tidy}
    <div class="row tidy">
      <label class="check">
        <input class="toggle-switch" type="checkbox" checked={tidy.config.enabled} onchange={(ev) => setTidy({ enabled: ev.currentTarget.checked })} />
        Ordenar cada
      </label>
      <input
        class="input days"
        type="number"
        min="1"
        max="90"
        value={tidy.config.every_days}
        aria-label="Días entre ordenados"
        onchange={(ev) => setTidy({ every_days: Number(ev.currentTarget.value) || 7 })}
      />
      <span>días, con</span>
      <input
        class="input engine"
        bind:value={tidyEngine}
        placeholder="su motor"
        aria-label="Motor para ordenar (p. ej. ollama:qwen3)"
        title="Un motor más barato para esto, como ollama:qwen3; vacío, el del bot"
        onkeydown={(ev) => ev.key === 'Enter' && ev.preventDefault()}
        onchange={() => setTidy({ engine: tidyEngine.trim() || undefined })}
      />
    </div>
    <p class="hint">
      {#if tidy.last_outcome && tidy.last_run_ms}
        Último: {when(tidy.last_run_ms)} · {MEMORY_TIDY_OUTCOME_LABELS[tidy.last_outcome]}{tidy.last_note ? ` · ${tidy.last_note}` : ''}.
      {:else}
        Todavía no se ha ordenado.
      {/if}
      {#if tidy.config.enabled && tidy.next_run_ms}Próximo: {when(tidy.next_run_ms)}.{/if}
      {#if tidy.pending}Hay una propuesta sin decidir en «Ahora mismo».{/if}
    </p>
    <div class="row">
      <span class="spacer"></span>
      <button
        type="button"
        class="btn"
        disabled={!store.connected || !tidy.snapshots.length}
        title={tidy.snapshots.length
          ? `Vuelve a como estaba antes del último cambio automático (${tidy.snapshots[0].reason}, ${when(tidy.snapshots[0].created_at_ms)})`
          : 'Nada que deshacer'}
        onclick={() => tidyOp(() => api.undoMemory(botId))}>Deshacer{tidy.snapshots.length ? ` (${tidy.snapshots.length})` : ''}</button
      >
      <button
        type="button"
        class="btn primary"
        disabled={!store.connected || tidy.last_outcome === 'running' || !!tidy.pending || !entries.length}
        onclick={() => tidyOp(() => api.runMemoryTidy(botId))}>Ordenar ahora</button
      >
    </div>
  {/if}
  {#if tidyError}
    <p class="result bad" role="alert">{tidyError}</p>
  {/if}
</section>

<section class="card about">
  <div>
    <h2>Sobre ti</h2>
    <p class="hint">
      Lo que todos tus agentes saben de ti (nombre, idioma, cómo prefieres que te hablen) va aparte, en tu
      <code>USER.md</code>, compartido por todo el equipo.
    </p>
  </div>
  <button type="button" class="btn" onclick={() => (store.view = { kind: 'user' })}>Abrir «Sobre ti»</button>
</section>

<style>
  .notice {
    margin: 10px 0 0;
  }
  .result.warn {
    color: var(--yellow);
    margin: 10px 0 0;
  }
  .add {
    margin-top: 12px;
  }
  .add textarea,
  .entries textarea {
    width: 100%;
    min-height: 0;
  }
  .row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 8px;
  }
  .spacer {
    flex: 1;
  }
  .over {
    color: var(--red);
  }
  .search {
    width: 100%;
    margin-bottom: 10px;
  }
  .entries {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  h2 {
    margin: 0;
    font-size: 17px;
    color: var(--text-strong);
  }
  .entries li {
    padding: 14px 0;
    border-bottom: 1px solid var(--line);
  }
  .entries li:last-child {
    border-bottom: 0;
  }
  .entries li.faded .text {
    opacity: 0.6;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    font-size: 12px;
    font-weight: 800;
    color: var(--muted);
  }
  .date {
    font-family: var(--mono);
  }
  .who.bot {
    color: var(--cyan);
  }
  .pinned {
    color: var(--blue);
  }
  .safe {
    color: var(--green);
  }
  .until {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    font-weight: 700;
    color: var(--muted);
  }
  .tidy {
    flex-wrap: wrap;
  }
  .tidy .days {
    width: 70px;
  }
  .tidy .engine {
    width: 160px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .out {
    color: var(--yellow);
  }
  .text {
    margin: 4px 0 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text);
  }
  .actions {
    gap: 14px;
    margin-top: 4px;
  }
  .confirm,
  .confirm-text {
    font-weight: 700;
    color: var(--red);
  }
  .clear {
    margin-top: 12px;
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
  .path code,
  .about code {
    word-break: break-all;
  }
  .about {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }
  .about p {
    margin: 4px 0 0;
  }
</style>
