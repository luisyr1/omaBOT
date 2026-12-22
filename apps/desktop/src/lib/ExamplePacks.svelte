<!--
  Paquetes de ejemplo (#927) para la tarea escrita en el buscador de complementos (#933).
  El ejemplo es contenido fijo con datos simulados: no ejecuta el paquete. Instalar pasa por la vista previa de plantillas del
  daemon y nunca concede capacidades; conectar datos reales queda en las fichas del buscador.
-->
<script lang="ts">
  import { tick } from 'svelte';
  import { AVAILABILITIES } from './complements';
  import { finder } from './complement-finder.svelte';
  import { findPacks, packDiff, packRaw, relatedComplements, vetPack, type Pack, type PackDiff } from './packs';
  import { removalKind, removalReason, sharing, splitRemoval, type PackRemovalPreview, type SharePreview } from './sharing';
  import { store } from './store.svelte';

  interface Review { preview: SharePreview; diff: PackDiff; problems: string[] }

  let trying = $state<Record<string, boolean>>({});
  let reviews = $state<Record<string, Review | undefined>>({});
  let busy = $state<string | null>(null);
  let notes = $state<Record<string, { status?: string; error?: string; warnings?: string[] }>>({});
  let removals = $state<Record<string, { preview?: PackRemovalPreview; note?: string; error?: string } | undefined>>({});

  const packs = $derived(findPacks(finder.filters.query));

  async function previewRemoval(pack: Pack) {
    busy = pack.id;
    removals[pack.id] = undefined;
    try {
      removals[pack.id] = { preview: await sharing.previewRemoval(pack.id) };
    } catch (e) {
      removals[pack.id] = /no tiene una instalación registrada/.test(String(e))
        ? { note: 'Este paquete no consta como instalado, así que no hay nada que retirar. Si lo instalaste antes de que omaBOT apuntara de dónde viene cada cosa, tendrás que quitar sus bots y su canal a mano.' }
        : { error: `No se ha podido consultar qué se quitaría. No se ha cambiado nada; vuelve a intentarlo. Detalle: ${String(e)}` };
    } finally {
      busy = null;
    }
    await tick();
    document.querySelector<HTMLElement>(`[data-pack="${pack.id}"] [data-removal]`)?.focus();
  }

  async function review(pack: Pack) {
    const problems = vetPack(pack.document);
    busy = pack.id;
    notes[pack.id] = {};
    try {
      const preview = problems.length ? null : await sharing.preview(packRaw(pack));
      reviews[pack.id] = preview
        ? { preview, diff: packDiff(pack, store.bots, store.channels), problems }
        : undefined;
      if (!preview) notes[pack.id] = { error: problems.join(' ') };
    } catch (e) {
      notes[pack.id] = { error: String(e) };
    } finally {
      busy = null;
    }
  }

  function cancel(pack: Pack) {
    reviews[pack.id] = undefined;
    notes[pack.id] = { status: 'Cancelado. No se ha instalado nada.' };
  }

  async function install(pack: Pack) {
    const current = reviews[pack.id];
    if (!current || current.preview.blocked || vetPack(pack.document).length) return;
    busy = pack.id;
    try {
      // Sin permisos: los paquetes de ejemplo no conceden capacidades.
      const result = await sharing.apply(packRaw(pack), current.preview.preview_id, [], { pack: pack.id, version: pack.document.version });
      reviews[pack.id] = undefined;
      notes[pack.id] = {
        status: `Instalado: ${result.bots.length} ${result.bots.length === 1 ? 'bot' : 'bots'} en #${pack.document.team}. `
          + 'Sin rutinas, conexiones ni permisos nuevos; la skill queda sin asignar.',
        warnings: result.warnings,
      };
    } catch (e) {
      notes[pack.id] = { error: String(e) };
    } finally {
      busy = null;
    }
  }

  async function openComplement(id: string) {
    finder.opened[id] = true;
    await tick();
    document.querySelector<HTMLElement>(`[data-complement="${id}"] summary`)?.focus();
  }

  function tryInChat(pack: Pack, trial: Pack['trials'][number]) {
    const channelId = store.channel?.id;
    if (!channelId) return;
    store.packTrial = { channel_id: channelId, pack: pack.title, ...trial };
    store.view = { kind: 'chat' };
  }
</script>

{#if packs.length}
<section class="packs" aria-labelledby="example-packs-title">
  <h2 id="example-packs-title">Paquetes de ejemplo</h2>
  <p class="hint">Mira un ejemplo con datos simulados sin instalar nada. Instalar, activar en un canal y conectar datos reales son pasos separados.</p>
  <ul>
    {#each packs as pack (pack.id)}
      {@const current = reviews[pack.id]}
      {@const note = notes[pack.id]}
      <li data-pack={pack.id}>
        <h3>{pack.title}</h3>
        <p class="hint">{pack.blurb}</p>

        <ol class="steps">
          <li>
            <b>1. Ver un ejemplo</b>
            <button type="button" class="btn" aria-expanded={!!trying[pack.id]}
              onclick={() => (trying[pack.id] = !trying[pack.id])}>
              {trying[pack.id] ? 'Cerrar el ejemplo' : 'Ver ejemplo con datos simulados'}
            </button>
            {#if trying[pack.id]}
              <div class="trial" data-trial>
                <p><b>Ejemplo fijo con datos simulados.</b> No ejecuta el paquete: no usa la red, ni el motor, ni ninguna cuenta. No se guarda nada.</p>
                {#each pack.trials as trial (trial.bot)}
                  <div class="sample">
                    <p><b>{trial.bot}</b> · Encargo: {trial.request}</p>
                    <ul>{#each trial.material as item (item)}<li>{item}</li>{/each}</ul>
                    <p><b>Entrega de muestra:</b> {trial.result}</p>
                    <button type="button" class="btn" onclick={() => tryInChat(pack, trial)}>Ver este ejemplo en el chat</button>
                  </div>
                {/each}
              </div>
            {/if}
          </li>

          <li>
            <b>2. Instalar</b>
            {#if !current}
              <button type="button" class="btn" disabled={!store.connected || busy !== null}
                onclick={() => review(pack)}>Ver qué se instalaría</button>
              {#if !store.connected}<span class="hint">Necesita conexión con omabotd.</span>{/if}
            {:else}
              {@const { preview, diff } = current}
              <div class="review" data-review>
                <p><b>Vista previa.</b> Nada cambia hasta que pulses «Instalar». Cancelar descarta esta vista previa sin crear ni modificar elementos.</p>
                <dl>
                  <div><dt>Bots afectados</dt><dd>
                    {#each diff.added as name (name)}<span class="line">{name} · nuevo</span>{/each}
                    {#each diff.existing as name (name)}<span class="line">{name} · ya hay un bot con este nombre: no se duplica ni se tocan sus instrucciones</span>{/each}
                  </dd></div>
                  <div><dt>Diferencias respecto a lo instalado</dt><dd>
                    <span class="line">{diff.added.length} {diff.added.length === 1 ? 'bot nuevo' : 'bots nuevos'}; {diff.existing.length} {diff.existing.length === 1 ? 'coincidencia de nombre' : 'coincidencias de nombre'}{diff.existing.length > 0 ? ' que no se podrán instalar hasta resolver la coincidencia' : ''}.</span>
                    <span class="line">Canal #{pack.document.team}: {diff.channelExists ? 'ya existe: no se podrá instalar hasta resolver la coincidencia' : 'nuevo'}.</span>
                    <span class="line">Las coincidencias no permiten saber si esos elementos proceden de este paquete.</span>
                  </dd></div>
                  <div><dt>Habilidades</dt><dd>
                    {#each pack.document.skills ?? [] as skill (skill.name)}<span class="line">{skill.name}: {skill.description} (queda sin asignar)</span>{/each}
                  </dd></div>
                  <div><dt>Permisos</dt><dd>Ninguno. Los bots no reciben herramientas ni complementos; se añaden después, en el panel de cada agente.</dd></div>
                  <div><dt>Rutinas</dt><dd>Ninguna.</dd></div>
                  <div><dt>Acciones externas</dt><dd>
                    {#each pack.external as line (line)}<span class="line">{line}</span>{/each}
                    <span class="line">Instalar no activa ninguna.</span>
                  </dd></div>
                  <div><dt>Motor</dt><dd>El predeterminado de omaBOT. Si es un servicio en la nube, el texto de los encargos sale del equipo; el ejemplo no lo usa.</dd></div>
                </dl>
                {#if preview.warnings.length}
                  <ul class="warnings">{#each preview.warnings as warning (warning)}<li>{warning}</li>{/each}</ul>
                {/if}
                {#if preview.blocked}
                  <p role="alert">
                    No se puede instalar: {diff.existing.length || diff.channelExists
                      ? 'ya hay bots o un canal con estos nombres. omaBOT no sabe si vienen de este paquete, así que no crea nada ni los modifica.'
                      : 'omabotd ha bloqueado el paquete; revisa los avisos.'} No se ha cambiado nada.
                  </p>
                {/if}
                <div class="actions">
                  <button type="button" class="btn primary" disabled={preview.blocked || busy !== null || !store.connected}
                    onclick={() => install(pack)}>Instalar sin conceder permisos</button>
                  <button type="button" class="btn" disabled={busy !== null} onclick={() => cancel(pack)}>Cancelar</button>
                </div>
              </div>
            {/if}
            {#if note?.status}<p role="status">{note.status}</p>{/if}
            {#if note?.error}<p role="alert">{note.error}</p>{/if}
            {#if note?.warnings?.length}
              <ul class="warnings">{#each note.warnings as warning (warning)}<li>{warning}</li>{/each}</ul>
            {/if}
          </li>

          <li>
            <b>3. Activar en un canal</b>
            <span class="hint">Al instalarlo, sus bots esperan en #{pack.document.team}. Escríbeles allí cuando quieras usarlo.</span>
          </li>

          <li>
            <b>4. Conectar datos reales (opcional)</b>
            <ul class="related">
              {#each relatedComplements(pack) as entry (entry.id)}
                <li>
                  <button type="button" class="link" onclick={() => openComplement(entry.id)}>{entry.title}</button>
                  · {entry.target.type === 'pending' ? `${AVAILABILITIES.pending} (#${entry.target.issue})` : 'Ver su ficha'}
                </li>
              {/each}
            </ul>
            <span class="hint">El paquete funciona sin ellos. Instalarlo no los conecta.</span>
          </li>

          <li>
            <b>5. Quitarlo más adelante</b>
            <span class="hint">Mira qué se quitaría y qué se conservaría. Es solo una consulta: no borra nada.</span>
            <button type="button" class="btn" disabled={!store.connected || busy !== null}
              aria-label={`Ver qué se quitaría de ${pack.title}`}
              onclick={() => previewRemoval(pack)}>Ver qué se quitaría</button>
            {#if removals[pack.id]}
              {@const removal = removals[pack.id]!}
              <div class="review" data-removal tabindex="-1" role="group" aria-label={`Qué se quitaría de ${pack.title}`}>
                {#if removal.error}
                  <p role="alert">{removal.error}</p>
                {:else if removal.note}
                  <p>{removal.note}</p>
                {:else if removal.preview}
                  {@const groups = splitRemoval(removal.preview)}
                  <p><b>Se quitaría</b></p>
                  {#if groups.removed.length}
                    <ul>{#each groups.removed as item (item.kind + item.reference)}<li>{removalKind(item.kind)} «{item.name}»</li>{/each}</ul>
                  {:else}
                    <p>Nada.</p>
                  {/if}
                  {#if groups.kept.length}
                    <p><b>Se conservaría</b></p>
                    <ul>{#each groups.kept as item (item.kind + item.reference)}<li>{removalKind(item.kind)} «{item.name}»<span class="line hint">{removalReason(item)}</span></li>{/each}</ul>
                  {/if}
                  {#if groups.missing}<p class="hint">{groups.missing === 1 ? 'Otro elemento del paquete ya no existe.' : `Otros ${groups.missing} elementos del paquete ya no existen.`}</p>{/if}
                  <p class="hint">No se ha quitado ni cambiado nada.</p>
                {/if}
              </div>
            {/if}
          </li>
        </ol>
      </li>
    {/each}
  </ul>
</section>
{/if}

<style>
  .packs { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  h2 { margin: 0; font-size: 20px; color: var(--text-strong); }
  h3 { margin: 0; font-size: 16px; color: var(--text-strong); }
  .hint { margin: 0; }
  .packs > ul { margin: 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 12px; }
  .packs > ul > li { padding: 14px; border: 1px solid var(--line); border-radius: 14px; background: var(--surface); overflow-wrap: anywhere; }
  .steps { margin: 10px 0 0; padding: 0; list-style: none; display: flex; flex-direction: column; gap: 12px; }
  .steps > li { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
  .trial, .review { width: 100%; padding: 12px 14px; border: 1px dashed var(--control-line); border-radius: 12px; }
  .trial p, .review p { margin: 0; }
  [data-removal] { display: grid; gap: 8px; }
  [data-removal] ul { margin: 0; padding-inline-start: 20px; display: grid; gap: 6px; }
  .sample + .sample { margin-top: 10px; }
  .sample ul, .warnings, .related { margin: 6px 0; padding-inline-start: 20px; }
  dl { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 260px), 1fr)); gap: 10px 20px; margin: 10px 0; }
  dt { color: var(--muted); font-size: 13px; font-weight: 800; }
  dd { margin: 2px 0 0; line-height: 1.45; }
  .line { display: block; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 8px; }
  .link { padding: 0; border: 0; background: none; color: var(--blue); text-decoration: underline; cursor: pointer; font: inherit; }
  .link:focus-visible { outline: 2px solid var(--blue); outline-offset: 2px; }
</style>
