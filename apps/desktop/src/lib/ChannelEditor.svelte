<!--
  Panel «Nuevo canal» / «Ajustes del canal». Un canal del equipo tiene nombre, descripción,
  miembros (qué bots están), modo de respuesta (chats de grupo), carpeta de trabajo e
  instrucciones compartidas (su CHANNEL.md). Las reglas de quién responde: «Canales» y «Chats
  de grupo» en docs/nucleo.md.
-->
<script lang="ts">
  import { untrack } from 'svelte';
  import Mascot from './Mascot.svelte';
  import { api } from './api';
  import { lookFor, nameOf } from './look';
  import { store } from './store.svelte';
  import {
    CHANNEL_FILE,
    DEFAULT_MAX_BOT_REPLIES,
    MAX_BOT_REPLIES,
    REPLY_MODES,
    byteLength,
    isGroupMode,
    type IdentityFile,
    type ReplyMode,
  } from './types';

  interface Props {
    channelId: string | null;
  }
  let { channelId }: Props = $props();

  // El panel se recrea al cambiar de canal ({#key} en App.svelte): basta leerlo una vez.
  const original = untrack(() => (channelId ? store.channels.find((c) => c.id === channelId) : undefined));
  const isGeneral = original?.name === 'general';

  let name = $state(original?.name ?? '');
  let description = $state(original?.description ?? '');
  let members = $state<string[]>([...(original?.members ?? [])]);
  let workdir = $state(original?.workdir ?? '');
  let replyMode = $state<ReplyMode>(original?.reply_mode ?? 'single');
  let maxBotReplies = $state(original?.max_bot_replies ?? DEFAULT_MAX_BOT_REPLIES);
  let instructions = $state('');
  let file = $state<IdentityFile | null>(null);
  let saving = $state(false);
  let error = $state<string | null>(null);
  let armedArchive = $state(false);

  const limit = $derived(file?.max_bytes ?? 16 * 1024);
  const bytes = $derived(byteLength(instructions));
  /** Quién responde sin mención con los miembros elegidos (en los modos de grupo, el coordinador). */
  const responder = $derived.by(() => {
    const chosen = members.map((id) => store.botById(id)).filter((b) => !!b);
    if (!chosen.length) return store.front;
    return chosen.find((b) => b?.is_front) ?? chosen[0];
  });

  $effect(() => {
    if (!original) return;
    void api
      .getChannel(original.id)
      .then((r) => {
        file = r.instructions;
        instructions = r.instructions.content;
      })
      .catch((err) => (error = `No se pudo leer su ${CHANNEL_FILE}: ${err}`));
  });

  const coordName = $derived(responder ? nameOf(responder) : 'el principal');
  const modeText = (t: string) => t.replaceAll('{coord}', coordName);

  function toggleMember(id: string) {
    members = members.includes(id) ? members.filter((m) => m !== id) : [...members, id];
  }

  async function save(e: Event) {
    e.preventDefault();
    if (saving) return;
    if (!name.trim()) {
      error = 'Ponle un nombre.';
      return;
    }
    if (bytes > limit) {
      error = `${CHANNEL_FILE} pasa del tamaño máximo.`;
      return;
    }
    const max = Math.round(Number(maxBotReplies));
    if (!Number.isFinite(max) || max < 0 || max > MAX_BOT_REPLIES) {
      error = `Las respuestas encadenadas van de 0 a ${MAX_BOT_REPLIES}.`;
      return;
    }
    saving = true;
    error = null;
    try {
      const channel = original
        ? await api.updateChannel(original.id, {
            name: isGeneral ? undefined : name.trim(),
            description: description.trim(),
            members,
            workdir: workdir.trim(),
            reply_mode: replyMode,
            max_bot_replies: max,
            // Solo se reescribe si ha cambiado.
            instructions: instructions !== (file?.content ?? '') ? instructions : undefined,
          })
        : await api.createChannel({
            name: name.trim(),
            description: description.trim() || undefined,
            members,
            instructions: instructions.trim() || undefined,
            workdir: workdir.trim() || undefined,
            reply_mode: replyMode,
            max_bot_replies: max,
          });
      // El evento del daemon también lo trae; así no hay que esperar.
      const i = store.channels.findIndex((c) => c.id === channel.id);
      if (i >= 0) store.channels[i] = channel;
      else store.channels.push(channel);
      await store.open(channel.name);
    } catch (err) {
      error = String(err);
    } finally {
      saving = false;
    }
  }

  async function archive() {
    if (!original) return;
    if (!armedArchive) {
      armedArchive = true;
      setTimeout(() => (armedArchive = false), 4000);
      return;
    }
    try {
      await api.archiveChannel(original.id);
      store.channels = store.channels.filter((c) => c.id !== original.id);
      await store.open('general');
    } catch (err) {
      error = String(err);
    }
  }
</script>

<form class="page" onsubmit={save}>
  <div class="page-inner">
    <header>
      <h1>{original ? `Ajustes de #${original.name}` : 'Nuevo canal'}</h1>
      <p class="lede">
        Un canal separa un contexto (#oficina, #casa, #proyecto…) sin duplicar agentes: sus miembros siguen siendo los
        mismos, pero aquí leen además las instrucciones del canal y trabajan en su carpeta.
      </p>
    </header>

    <section class="card grid2">
      <label class="field">
        <span>Nombre</span>
        <!-- svelte-ignore a11y_autofocus -->
        <input
          class="input"
          bind:value={name}
          maxlength="40"
          placeholder="oficina, casa, omabot-dev…"
          disabled={isGeneral}
          autofocus={!original}
        />
        <small>{isGeneral ? '#general no se puede renombrar.' : 'Letras, cifras, «-» y «_». Los espacios pasan a guiones.'}</small>
      </label>
      <label class="field">
        <span>Descripción</span>
        <input class="input" bind:value={description} maxlength="200" placeholder="Para qué es (opcional)" />
        <small>Solo para ti: a los agentes les llegan las instrucciones.</small>
      </label>
    </section>

    <section class="card">
      <span class="label">Miembros</span>
      <div class="members" role="group" aria-label="Miembros">
        {#each store.bots as b (b.id)}
          <button type="button" class="member" aria-pressed={members.includes(b.id)} onclick={() => toggleMember(b.id)}>
            <Mascot {...lookFor(b)} state="idle" size={44} pad={2} />
            <span>{nameOf(b)}</span>
          </button>
        {/each}
      </div>
      <small class="hint">
        {members.length ? '' : 'Sin miembros, el canal es de todo el equipo. '}{isGroupMode(replyMode)
          ? 'Coordina'
          : 'Si no mencionas a nadie, responde'}
        {coordName}{members.length ? ' (el principal si es miembro; si no, el primero que elegiste)' : ' (el principal)'}.
      </small>
    </section>

    <section class="card">
      <span class="label">Quién responde</span>
      <div class="modes" role="radiogroup" aria-label="Modo de respuesta">
        {#each REPLY_MODES as m (m.id)}
          <button
            type="button"
            class="mode"
            role="radio"
            aria-checked={replyMode === m.id}
            onclick={() => (replyMode = m.id)}
          >
            <strong>{modeText(m.name)}</strong>
            <small>{modeText(m.blurb)}</small>
          </button>
        {/each}
      </div>
      {#if isGroupMode(replyMode)}
        <label class="field chain">
          <span>Respuestas encadenadas entre agentes</span>
          <input class="input" type="number" min="0" max={MAX_BOT_REPLIES} step="1" bind:value={maxBotReplies} />
          <small>
            Un agente le pasa la palabra a otro mencionándolo con @nombre. Esto es cuántas veces puede pasar por
            cada mensaje tuyo, para que no se enreden entre ellos (0: no se la pasan). Mencionar con @nombre o @todos
            siempre hace responder a los mencionados.
          </small>
        </label>
      {/if}
    </section>

    <section class="card">
      <label class="field">
        <span>Carpeta de trabajo</span>
        <input class="input mono" bind:value={workdir} placeholder="~/Documentos/oficina (opcional)" />
        <small>Donde trabajan los agentes en este canal (si no tienen una tarea en marcha). Tiene que existir.</small>
      </label>
    </section>

    <section class="card">
      <label class="field">
        <span>Instrucciones del canal · {CHANNEL_FILE}</span>
        <textarea
          class="textarea mono-ish"
          rows="10"
          bind:value={instructions}
          placeholder={'- Aquí hablamos de trabajo: tono formal.\n- Las fechas, en formato día/mes.'}
        ></textarea>
        <small class:over={bytes > limit}>
          Comunes a todos los agentes del canal, detrás de su alma y sus instrucciones · {(bytes / 1024).toFixed(1)} de {limit / 1024} KiB
        </small>
      </label>
      {#if file}
        <p class="hint path">
          En disco: <code>{file.path}</code>. Si lo cambias a mano, vale desde el siguiente mensaje.
        </p>
      {/if}
    </section>

    {#if error}
      <p class="result bad" role="alert">{error}</p>
    {/if}

    <div class="actions">
      {#if original && !isGeneral}
        <button type="button" class="btn danger" class:armed={armedArchive} onclick={archive}>
          {armedArchive ? '¿Seguro? Pulsa otra vez' : 'Archivar canal'}
        </button>
      {/if}
      <span class="spacer"></span>
      <button type="button" class="btn" onclick={() => (original ? store.open(original.name) : (store.view = { kind: 'chat' }))}>
        Cancelar
      </button>
      <button type="submit" class="btn primary" disabled={saving || !store.connected}>
        {saving ? 'Guardando…' : original ? 'Guardar cambios' : 'Crear canal'}
      </button>
    </div>
  </div>
</form>

<style>
  .grid2 {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 16px 18px;
  }
  .members {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: 8px 0 10px;
  }
  .member {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 14px 2px 2px;
    border-radius: 14px;
    border: 2px solid transparent;
    background: var(--bg-dark);
    transition: border-color var(--t-1), background-color var(--t-1);
    color: var(--text);
    font-weight: 800;
    cursor: pointer;
  }
  .member:hover {
    border-color: var(--muted);
  }
  .member[aria-pressed='true'] {
    border-color: var(--blue);
    background: var(--surface);
    color: var(--text-strong);
  }
  .modes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 8px;
    margin: 8px 0 4px;
  }
  .mode {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: left;
    padding: 10px 12px;
    border-radius: 14px;
    border: 2px solid transparent;
    background: var(--bg-dark);
    transition: border-color var(--t-1), background-color var(--t-1);
    color: var(--text);
    cursor: pointer;
  }
  .mode strong {
    font-weight: 900;
  }
  .mode small {
    color: var(--muted);
    font-size: 13px;
    line-height: 1.35;
  }
  .mode:hover {
    border-color: var(--muted);
  }
  .mode[aria-checked='true'] {
    border-color: var(--blue);
    background: var(--surface);
    color: var(--text-strong);
  }
  .chain {
    margin-top: 12px;
    max-width: 560px;
  }
  .chain input {
    max-width: 120px;
  }
  .mono-ish {
    font-family: var(--mono);
    font-size: 14px;
    line-height: 1.5;
  }
  .over {
    color: var(--red);
  }
  .path code {
    font-family: var(--mono);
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
</style>
