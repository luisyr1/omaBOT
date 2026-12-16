<script lang="ts">
  import { store } from './store.svelte';
  import { MAX_SHARE_BYTES, sharing, type ExternalAgent, type ExternalAgentFormat, type ShareGrant, type SharePreview, type ShareSource } from './sharing';

  let kind = $state<ShareSource['kind']>('bot');
  let bot = $state('');
  let channel = $state('');
  let busy = $state(false);
  let error = $state('');
  let status = $state('');
  let warnings = $state<string[]>([]);
  let preview = $state<SharePreview | null>(null);
  let raw = $state('');
  let grants = $state<ShareGrant[]>([]);
  let format = $state<'native' | ExternalAgentFormat>('native');
  let externalFile = $state<File | undefined>();
  let skillFile = $state<File | undefined>();
  let externalName = $state('');
  let external = $state<ExternalAgent | null>(null);

  function clearReview() {
    raw = '';
    preview = null;
    grants = [];
    external = null;
  }

  async function read(file: File) {
    if (file.size > MAX_SHARE_BYTES) throw new Error('El fichero supera 128 KiB.');
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await file.arrayBuffer());
  }

  async function act(run: () => Promise<void>) {
    busy = true;
    error = '';
    status = '';
    warnings = [];
    try {
      await run();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function save() {
    const source: ShareSource = kind === 'bot' ? { kind, id: bot }
      : kind === 'team' ? { kind, channel: channel || null } : { kind };
    return act(async () => {
      const result = await sharing.save(source);
      status = `Guardada en ${result.path}`;
      warnings = result.warnings;
    });
  }

  function inspect(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    clearReview();
    return act(async () => {
      raw = (await read(file)).replace(/^\uFEFF/, '');
      preview = await sharing.preview(raw);
    });
  }

  function inspectExternal() {
    const file = externalFile;
    const skill = skillFile;
    const name = externalName.trim() || undefined;
    const selected = format;
    if (!file || selected === 'native') return;
    clearReview();
    return act(async () => {
      if (file.size + (skill?.size ?? 0) > MAX_SHARE_BYTES) {
        throw new Error('Los ficheros superan 128 KiB en total.');
      }
      const source = { format: selected, content: await read(file), name, skill: skill ? await read(skill) : undefined };
      preview = await sharing.previewExternal(source);
      external = source;
    });
  }

  function saveDraft() {
    const reviewed = preview;
    const source = external;
    if (!reviewed || reviewed.blocked || !source) return;
    return act(async () => {
      const result = await sharing.saveDraft(source, reviewed.preview_id);
      status = `Borrador inactivo guardado en ${result.path}. Para crear el bot, ábrelo como plantilla de omaBOT.`;
    });
  }

  function select(bot: number, capability: string, checked: boolean) {
    grants = grants.filter((g) => g.bot !== bot || g.capability !== capability);
    if (checked) grants = [...grants, { bot, capability }];
  }

  function apply() {
    const reviewed = preview;
    if (!reviewed || reviewed.blocked) return;
    return act(async () => {
      const result = await sharing.apply(raw, reviewed.preview_id, grants);
      preview = null;
      raw = '';
      grants = [];
      status = `Bots importados: ${result.bots.length}. Las rutinas están en pausa y las skills sin asignar.`;
      warnings = result.warnings;
    });
  }
</script>

<main class="sharing">
  <h1>Plantillas compartidas</h1>
  <section>
    <h2>Exportar</h2>
    <p>Guarda en Descargas una plantilla JSON sin conversaciones, memoria ni credenciales.</p>
    <div class="controls">
      <label>Origen
        <select bind:value={kind} disabled={busy}>
          <option value="bot">Un bot</option>
          <option value="team">Un equipo</option>
          <option value="development">Equipo de desarrollo del catálogo</option>
        </select>
      </label>
      {#if kind === 'bot'}
        <label>Bot
          <select bind:value={bot} disabled={busy}>
            <option value="">Elige un bot</option>
            {#each store.bots as b (b.id)}
              <option value={b.id}>{b.name}</option>
            {/each}
          </select>
        </label>
      {:else if kind === 'team'}
        <label>Miembros
          <select bind:value={channel} disabled={busy}>
            <option value="">Todos los bots</option>
            {#each store.publicChannels.filter((c) => c.name !== 'general') as c (c.id)}
              <option value={c.id}>#{c.name}</option>
            {/each}
          </select>
        </label>
      {/if}
      <button onclick={save} disabled={!store.connected || busy || (kind === 'bot' && !bot)}>Guardar plantilla</button>
    </div>
  </section>

  <section>
    <h2>Importar</h2>
    <p>Elige un fichero para revisarlo. Los complementos MCP se quedan desconectados y ninguna capacidad se concede por defecto.</p>
    <label>Formato
      <select bind:value={format} disabled={busy} onchange={() => {
        clearReview();
        externalFile = undefined;
        skillFile = undefined;
        externalName = '';
        status = '';
        error = '';
        warnings = [];
      }}>
        <option value="native">Plantilla de omaBOT</option>
        <option value="claude_code">Agente de Claude Code (.md)</option>
        <option value="agents_md">Instrucciones AGENTS.md (Codex, OpenClaw u otros)</option>
        <option value="open_ai_assistant">Assistant de OpenAI (.json)</option>
        <option value="soul_md">Personalidad SOUL.md (Hermes u OpenClaw)</option>
      </select>
    </label>
    {#if format === 'native'}
      <label>Fichero de plantilla
        <input type="file" accept=".json,application/json" onchange={inspect} disabled={!store.connected || busy} />
      </label>
    {:else}
      <p>La conversión no crea bots. Puedes guardar el borrador y abrirlo más adelante como plantilla de omaBOT.</p>
      <label>Fichero de origen
        {#key format}
          <input type="file" accept={format === 'open_ai_assistant' ? '.json' : '.md,.markdown'} disabled={busy}
            onchange={(e) => { externalFile = e.currentTarget.files?.[0]; clearReview(); }} />
        {/key}
      </label>
      <label>Nombre alternativo (opcional)
        <input type="text" bind:value={externalName} disabled={busy} oninput={clearReview} />
      </label>
      <label>SKILL.md adicional (opcional)
        {#key format}
          <input type="file" accept=".md,.markdown" disabled={busy}
            onchange={(e) => { skillFile = e.currentTarget.files?.[0]; clearReview(); }} />
        {/key}
      </label>
      <button onclick={inspectExternal} disabled={!store.connected || busy || !externalFile}>Revisar borrador</button>
    {/if}

    {#if preview}
      <h3>Vista previa {preview.document.team ? ` · #${preview.document.team}` : ''}</h3>
      {#if preview.blocked}
        <p role="alert">La plantilla está bloqueada. Corrige el fichero y vuelve a cargarlo.</p>
      {/if}
      {#if preview.warnings.length}
        <ul>
          {#each preview.warnings as warning}
            <li>{warning}</li>
          {/each}
        </ul>
      {/if}

      {#each preview.document.bots as b, index}
        <fieldset disabled={busy || preview.blocked || !store.connected}>
          <legend>{b.name}</legend>
          <p>Motor: {b.engine} · Rutinas en pausa: {b.routines?.length ?? 0}</p>
          {#each b.capabilities ?? [] as capability}
            {#if external}
              <span>{capability} (propuesta, sin conceder)</span>
            {:else if capability.startsWith('plugin:')}
              <span>{capability} (no se conectará)</span>
            {:else}
              <label class="grant">
                <input type="checkbox"
                  checked={grants.some((g) => g.bot === index + 1 && g.capability === capability)}
                  onchange={(e) => select(index + 1, capability, e.currentTarget.checked)} />
                Conceder {capability}
              </label>
            {/if}
          {/each}
        </fieldset>
      {/each}

      {#if preview.document.skills?.length}
        <p>Skills sin asignar: {preview.document.skills.length}</p>
      {/if}
      <details>
        <summary>Ver textos y definición completa</summary>
        <pre>{JSON.stringify(preview.document, null, 2)}</pre>
      </details>
      {#if external}
        <button onclick={saveDraft} disabled={!store.connected || busy || preview.blocked}>Guardar borrador en Descargas</button>
      {:else}
        <button onclick={apply} disabled={!store.connected || busy || preview.blocked}>
          {grants.length ? `Importar y conceder ${grants.length} permisos seleccionados` : 'Importar sin conceder permisos'}
        </button>
      {/if}
    {/if}
  </section>

  {#if status}<p role="status">{status}</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
  {#if warnings.length}
    <ul>
      {#each warnings as warning}
        <li>{warning}</li>
      {/each}
    </ul>
  {/if}
</main>

<style>
  .sharing { padding: clamp(16px, 4vw, 40px); overflow: auto; }
  section { max-width: 62rem; margin-block: 1.5rem; }
  .controls { display: flex; flex-wrap: wrap; align-items: end; gap: .75rem; }
  label, fieldset span { display: block; }
  input[type='file'], select { display: block; margin-top: .35rem; max-width: 100%; }
  fieldset { margin-block: .75rem; }
  .grant { padding-block: .25rem; }
  details { margin-block: 1rem; }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; max-height: 28rem; overflow: auto; }
</style>
