<!--
  Pestaña «Skills» del editor de agentes (#190): la biblioteca de skills (SKILL.md) con las
  activas de este agente marcadas, para activarlas o desactivarlas, verlas, crear una, importar
  una carpeta (de Hermes, de ~/.claude/skills…) o borrarla. Encima, las skills que propone el
  agente (`skill_propose`), que solo se guardan si las aceptas. Los cambios van al momento al
  daemon (list/set_bot/create/import/delete_skill), no con «Guardar cambios», y se recarga sola
  con cada `skills_changed`.

  Vive dentro del <form> del editor: ningún botón es de envío y Enter en los campos no envía el
  formulario.
-->
<script lang="ts">
  import SkillProposal from './SkillProposal.svelte';
  import { api } from './api';
  import { checkSkillFileReply } from './skill-file';
  import SectionHead from './SectionHead.svelte';
  import { store } from './store.svelte';
  import { MAX_SKILL_DESCRIPTION_CHARS, type SkillDetail, type SkillInfo } from './types';

  interface Props {
    botId: string;
    botName: string;
    /** ¿Tiene la capacidad `skills` (en el formulario, aunque no esté guardada)? */
    canRead: boolean;
    /** Activa la capacidad en el formulario (hay que guardar el agente después). */
    onEnable: () => void;
  }
  let { botId, botName, canRead, onEnable }: Props = $props();

  let skills = $state<SkillInfo[] | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  /** Skill desplegada y su contenido. */
  let open = $state<string | null>(null);
  let detail = $state<SkillDetail | null>(null);
  let confirming = $state<string | null>(null);
  let creating = $state(false);
  let newName = $state('');
  let newDesc = $state('');
  let newBody = $state('');
  let importPath = $state('');
  let query = $state('');
  let readingFile = $state<string | null>(null);
  let fileError = $state<string | null>(null);

  const active = $derived((skills ?? []).filter((s) => s.active).map((s) => s.name));
  const visibleSkills = $derived((skills ?? []).filter((s) =>
    `${s.name} ${s.description}`.toLowerCase().includes(query.trim().toLowerCase()),
  ));
  const proposals = $derived(store.suggestions.filter((s) => s.kind === 'skill' && s.bot_id === botId));
  const nameOk = $derived(/^[a-z0-9]+(-[a-z0-9]+)*$/.test(newName) && newName.length <= 64);
  const descChars = $derived([...newDesc.trim()].length);

  $effect(() => {
    void store.skillsVersion;
    void load();
  });

  async function load() {
    try {
      skills = await api.listSkills(botId);
      error = null;
    } catch (err) {
      error = `No se pudieron leer las skills: ${err}`;
    }
  }

  async function run(op: () => Promise<unknown>, after?: () => void) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await op();
      after?.();
      await load();
    } catch (err) {
      error = String(err);
      void load();
    } finally {
      busy = false;
    }
  }

  const toggle = (name: string) =>
    run(() => api.setBotSkills(botId, active.includes(name) ? active.filter((a) => a !== name) : [...active, name]));

  async function show(name: string) {
    if (open === name) {
      open = null;
      readingFile = null;
      return;
    }
    open = name;
    detail = null;
    readingFile = null;
    fileError = null;
    try {
      detail = await api.getSkill(name);
    } catch (err) {
      error = String(err);
    }
  }

  async function showFile(name: string, file: string) {
    readingFile = file;
    fileError = null;
    try {
      const reply = checkSkillFileReply(await api.getSkill(name, file), file);
      if (open === name && readingFile === file) detail = reply;
    } catch (err) {
      if (open === name && readingFile === file) {
        fileError = err instanceof Error ? err.message : String(err);
      }
    }
  }

  const remove = (name: string) =>
    run(
      () => api.deleteSkill(name),
      () => {
        confirming = null;
        if (open === name) open = null;
      },
    );

  const create = () =>
    run(
      async () => {
        await api.createSkill(newName, newDesc, newBody);
        await api.setBotSkills(botId, [...active, newName]);
      },
      () => {
        creating = false;
        newName = newDesc = newBody = '';
      },
    );

  const importDir = () => run(() => api.importSkill(importPath.trim()), () => (importPath = ''));

  const noEnter = (ev: KeyboardEvent) => ev.key === 'Enter' && ev.preventDefault();
</script>

{#if proposals.length}
  <section class="card">
    <SectionHead title="Skills que propone {botName}" hint="No existen hasta que las aceptes: al aceptarla se guarda en la biblioteca y se le activa.">
      <span class="pill warn">{proposals.length} {proposals.length === 1 ? 'pendiente' : 'pendientes'}</span>
    </SectionHead>
    {#each proposals as p (p.id)}
      <div class="proposal">
        <div class="row">
          <strong class="mono">{p.skill?.name}</strong>
          {#if p.skill?.replaces}<span class="pill warn">sustituye a la que hay</span>{/if}
          <span class="spacer"></span>
          <button type="button" class="btn" disabled={!store.connected} onclick={() => store.decideSuggestion(p, false)}
            >Descartar</button
          >
          <button
            type="button"
            class="btn primary"
            disabled={!store.connected}
            onclick={() => store.decideSuggestion(p, true)}>Guardar skill</button
          >
        </div>
        {#if p.skill}<SkillProposal draft={p.skill} />{/if}
      </div>
    {/each}
  </section>
{/if}

<section class="card">
  <SectionHead title="Skills de {botName}" hint="Procedimientos guardados (SKILL.md) que puede usar cuando encajen. Son datos: nada de lo que traen se ejecuta solo.">
    {#if skills}<span class="pill {active.length ? 'ok' : 'off'}">{active.length} de {skills.length} activas</span>{/if}
  </SectionHead>
  <details class="more">
    <summary>Cómo las usa</summary>
    <p class="hint">
      Ve su nombre y descripción y carga el resto cuando la necesita; con Claude Code, las recibe de forma nativa. En el
      chat, <code>@nombre</code> le pasa una entera aunque no la tenga activa.
    </p>
  </details>

  {#if !canRead}
    <p class="hint notice">
      Sin «Usar skills», solo las ve con Claude Code o cuando las mencionas con @nombre.
      <button type="button" class="link" onclick={onEnable}>Darle «Usar skills»</button>
      (y guarda el agente).
    </p>
  {/if}

  {#if !skills}
    {#if !error}<p class="blank" role="status">Leyendo la biblioteca…</p>{/if}
  {:else if !skills.length}
    <p class="blank">La biblioteca está vacía. Crea una skill o importa una carpeta con SKILL.md.</p>
  {:else}
    <label class="field search">
      <span>Buscar por nombre o descripción</span>
      <input class="input" bind:value={query} type="search" aria-label="Buscar skills" onkeydown={noEnter} />
    </label>
    <ul class="entries">
      {#each visibleSkills as s (s.name)}
        <li>
          <div class="row">
            <label class="check">
              <input class="toggle-switch" type="checkbox" checked={!!s.active} disabled={busy || !store.connected} onchange={() => toggle(s.name)} />
              <span class="mono">{s.name}</span>
            </label>
            <span class="pill" title={s.path}>{s.source === 'external' ? 'Carpeta externa · solo lectura' : 'Biblioteca'}</span>
            {#if s.files?.length}<span class="pill">+{s.files.length} ficheros</span>{/if}
            {#if s.license}<span class="pill">{s.license}</span>{/if}
            <span class="spacer"></span>
            <button type="button" class="link" onclick={() => show(s.name)}>{open === s.name ? 'Ocultar' : 'Ver'}</button>
            {#if s.source === 'library'}
              <button type="button" class="link danger" onclick={() => (confirming = s.name)}>Borrar</button>
            {/if}
          </div>
          <p class="text">{s.description}</p>
          {#if confirming === s.name}
            <div class="row confirm" role="alert">
              <span>¿Borrar «{s.name}» de la biblioteca? Se desactiva en todos los agentes.</span>
              <span class="spacer"></span>
              <button type="button" class="btn" onclick={() => (confirming = null)}>Cancelar</button>
              <button type="button" class="btn danger armed" disabled={busy} onclick={() => remove(s.name)}>Borrar</button>
            </div>
          {/if}
          {#if open === s.name}
            {#if detail && detail.name === s.name}
              <h4>SKILL.md</h4>
              <pre class="body">{detail.body}</pre>
              {#if detail.files?.length}
                <p class="hint">Ficheros de apoyo · abrir para revisar. Los scripts se muestran como texto y no se ejecutan:</p>
                <ul class="support-files">
                  {#each detail.files as file (file)}
                    {@const script = file.startsWith('scripts/') || /\.(sh|bash|zsh|py|js|mjs|cjs|ts|ps1|bat|cmd)$/i.test(file)}
                    <li>
                      <button type="button" class="link mono" disabled={busy} onclick={() => showFile(s.name, file)}>
                        {file}{script ? ' · script' : ''}
                      </button>
                    </li>
                  {/each}
                </ul>
              {/if}
              {#if fileError}
                <p class="hint" role="alert">{fileError}</p>
              {:else if readingFile && detail.file === readingFile}
                <h4 class="file-title">{detail.file}</h4>
                <pre class="body">{detail.file_content}</pre>
              {:else if readingFile}
                <p class="hint">Leyendo fichero…</p>
              {/if}
              <p class="hint path"><code>{detail.path}</code></p>
            {:else}
              <p class="hint">Leyendo…</p>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
    {#if !visibleSkills.length}<p class="blank">No hay skills que coincidan.</p>{/if}
  {/if}

  {#if error}
    <p class="result bad" role="alert">{error}</p>
  {/if}
</section>

<section class="card">
  <SectionHead title="Añadir a la biblioteca" />
  <div class="row">
    <input
      class="input mono grow"
      bind:value={importPath}
      placeholder="/ruta/a/la/carpeta-de-la-skill"
      aria-label="Carpeta con SKILL.md"
      onkeydown={noEnter}
    />
    <button type="button" class="btn" disabled={busy || !importPath.trim().startsWith('/') || !store.connected} onclick={importDir}
      >Importar</button
    >
  </div>
  <small class="hint">
    Copia a la biblioteca sin activar. Revisa SKILL.md y los ficheros antes de marcarla activa.
    Se omiten enlaces y permisos de ejecución. Si trae licencia (MIT, Apache…), consérvala.
  </small>

  {#if creating}
    <div class="new">
      <label class="field">
        <span>Nombre</span>
        <input class="input mono" bind:value={newName} placeholder="informe-semanal" onkeydown={noEnter} />
        <small class:over={newName && !nameOk}>Minúsculas, cifras y guiones.</small>
      </label>
      <label class="field">
        <span>Qué hace y cuándo usarla</span>
        <input class="input" bind:value={newDesc} placeholder="Prepara el informe semanal cuando te lo pida…" onkeydown={noEnter} />
        <small class:over={descChars > MAX_SKILL_DESCRIPTION_CHARS}>{descChars} de {MAX_SKILL_DESCRIPTION_CHARS} caracteres</small>
      </label>
      <label class="field">
        <span>Procedimiento (Markdown)</span>
        <textarea class="textarea mono" rows="8" bind:value={newBody} placeholder={'1. …\n2. …\n3. Comprueba que…'}></textarea>
      </label>
      <div class="row">
        <span class="spacer"></span>
        <button type="button" class="btn" onclick={() => (creating = false)}>Cancelar</button>
        <button
          type="button"
          class="btn primary"
          disabled={busy || !nameOk || !newDesc.trim() || descChars > MAX_SKILL_DESCRIPTION_CHARS || !newBody.trim() || !store.connected}
          onclick={create}>Crear y activar</button
        >
      </div>
    </div>
  {:else}
    <div class="row">
      <button type="button" class="btn" onclick={() => (creating = true)}>Escribir una skill</button>
    </div>
  {/if}
</section>

<style>
  .notice {
    margin: 10px 0 0;
  }
  .row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 6px;
  }
  .spacer {
    flex: 1;
  }
  .text {
    margin: 6px 0 0;
    color: var(--soft);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .over {
    color: var(--red);
  }
  .entries {
    list-style: none;
    margin: 10px 0 0;
    padding: 0;
  }
  .entries li,
  .proposal {
    padding: 14px 0;
    border-bottom: 1px solid var(--line);
  }
  .entries li:last-child,
  .proposal:last-child {
    border-bottom: 0;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 800;
  }
  .mono {
    font-family: var(--mono);
  }
  .body {
    margin: 8px 0 0;
    padding: 10px;
    max-height: 320px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: var(--mono);
    font-size: 12px;
    background: var(--surface-2);
    border-radius: 8px;
  }
  .search {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin-top: 12px;
    max-width: 520px;
  }
  .support-files {
    margin: 4px 0 8px;
    padding-left: 20px;
  }
  .file-title {
    margin: 10px 0 0;
  }
  .pill.warn {
    color: var(--yellow);
  }
  .confirm {
    font-weight: 700;
    color: var(--red);
  }
  .new {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-top: 12px;
  }
  .new textarea {
    width: 100%;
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
  .path code {
    word-break: break-all;
  }
</style>
