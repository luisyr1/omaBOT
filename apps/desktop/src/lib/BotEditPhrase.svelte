<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from './api';
  import { store } from './store.svelte';
  import { templates } from './templates.svelte';
  import { cannotPropose, MAX_PHRASE, nearestTemplates, onThisDevice, permissionInfo } from './bot-draft';
  import { editFields, fields, fromPhrase, initialValues, reviewEdit, type EditDraft, type EditField } from './bot-edit';
  import WordDiff from './WordDiff.svelte';

  let { botId, disabled, readonly = false, onDraftChange = () => {} }: { botId: string; disabled: boolean; readonly?: boolean; onDraftChange?: (hasDraft: boolean) => void } = $props();
  const supported = $derived(store.connected && store.connection.capabilities?.includes('bot_edit'));
  const pending = $derived(store.botProposals.some(p => p.bot_id === botId && fromPhrase(p.proposed_by)));
  let phrase = $state('');
  let auxiliary = $state<string>();
  let error = $state('');
  let active = $state('');
  let submitting = $state(false);
  let draft = $state.raw<EditDraft>();
  let invalidated = $state(false);
  let requested = $state('');
  let values = $state<Record<EditField, string>>({ soul: '', instructions: '', engine: '', model: '' });
  let selected = $state<string[]>([]);
  const review = $derived(draft && reviewEdit(draft, values, selected));
  const outdated = $derived(!!draft && requested !== phrase.trim());
  const engine = $derived(store.engines?.engines.find(e => e.id === auxiliary?.split(':')[0]));
  const local = $derived(engine && auxiliary && onThisDevice(engine, auxiliary.split(':').slice(1).join(':')));
  const canAsk = $derived(supported && auxiliary && !cannotPropose(auxiliary));
  const length = $derived([...phrase.trim()].length);

  $effect(() => {
    onDraftChange(!!draft || !!active || !!phrase.trim());
  });

  async function refresh() {
    const models = await api.getUtilityModels().catch(() => null);
    auxiliary = models?.models.find(m => m.usage === 'general')?.effective ?? undefined;
  }

  $effect(() => {
    if (supported && store.connected) void refresh();
  });

  $effect(() => {
    if (pending && draft) invalidated = true;
    // Un corte invalida la consulta en vuelo. Las correcciones locales se
    // conservan y el daemon revalida la base cuando se envía la propuesta.
    if ((!supported || pending || disabled) && active) discard();
  });

  function discard() {
    const id = active || draft?.request_id;
    active = '';
    draft = undefined;
    invalidated = false;
    requested = '';
    selected = [];
    error = '';
    if (id && !submitting) void api.cancelBotDraft(id).catch(() => {});
  }
  onDestroy(discard);

  async function ask() {
    if (!auxiliary || !canAsk || disabled || pending || active || submitting || !length || length > MAX_PHRASE) return;
    discard();
    const id = crypto.randomUUID();
    const sent = phrase.trim();
    active = id;
    try {
      const result = await api.draftBotEdit(botId, id, sent, auxiliary);
      if (active !== id) return;
      if (disabled || pending || result.bot_id !== botId || result.request_id !== id) {
        discard();
        return;
      }
      draft = result;
      requested = sent;
      values = initialValues(result);
    } catch (e) {
      if (active !== id) return;
      error = String(e);
      void refresh();
    } finally {
      if (active === id) active = '';
    }
  }

  async function propose() {
    if (!supported || disabled || pending || submitting || !draft || invalidated || outdated || !review || review.empty) return;
    submitting = true;
    error = '';
    try {
      const { proposal } = await api.proposeBotEdit(botId, draft.request_id, review.edit);
      discard();
      phrase = '';
      if (!store.botProposals.some(p => p.id === proposal.id)) {
        store.botProposals = await api.listBotProposals();
      }
    } catch (e) {
      error = String(e);
      store.botProposals = await api.listBotProposals().catch(() => store.botProposals);
    } finally {
      submitting = false;
    }
  }
</script>

<section class="card edit" aria-label="Cambiar con una frase">
  <h2>Cambiar con una frase</h2>
  {#if pending}
    <p>Revisa el cambio pendiente debajo. Para corregirlo, recházalo y pide otro.</p>
  {/if}
  {#if pending && draft}
    <p role="status">Ha llegado otra propuesta y este borrador ya no se puede enviar. Puedes copiar tus correcciones y la selección antes de descartarlo y pedir otro cuando se resuelva la propuesta pendiente. Los permisos no se aplican solos.</p>
  {/if}
  {#if !pending || draft || phrase}
    <label>¿Qué quieres cambiar?
      <textarea rows="2" bind:value={phrase} disabled={!!active || submitting} {readonly}
        placeholder="Que resuma en tres puntos y pueda buscar en internet"></textarea>
    </label>
    {#if disabled}<p>Guarda o deshaz tus cambios y comprueba la conexión antes de continuar.</p>{/if}
    {#if canAsk}
      <p>Lo propone <strong>{auxiliary}</strong>. {local ? 'Consulta local sin coste.' : 'Una consulta que puede consumir cuota o tener coste.'}
        No incluyas secretos. Se envían tu frase filtrada y listas generales de motores y permisos.
        Los textos del agente, su memoria y sus archivos se quedan aquí.</p>
      {#if length > MAX_PHRASE}<p>Acorta la frase a {MAX_PHRASE} caracteres.</p>{/if}
      {#if active}
        <button type="button" class="btn" onclick={discard}>Cancelar consulta</button>
      {:else}
        <button type="button" class="btn" disabled={pending || disabled || submitting || !length || length > MAX_PHRASE}
          onclick={ask}>{draft ? 'Descartar y pedir otro borrador' : 'Proponer cambios'}</button>
      {/if}
    {/if}
    {#if error}<p role="alert">{error}</p>{/if}
    {#if !store.connected}
      <p>Sin conexión. Conservamos el borrador mientras sigas en este editor.</p>
    {:else if !canAsk || error}
      <p>{!supported ? 'Esta versión del daemon no admite cambios por frase.' : 'Puedes editar a mano en General, Alma o Instrucciones.'}
        Consulta una plantilla y copia solo el texto que te interese.</p>
      {#each nearestTemplates(phrase, templates.list) as t (t.id)}
        <details><summary>{t.name}</summary><pre>{t.soul}</pre><pre>{t.instructions}</pre></details>
      {/each}
    {/if}
    {#if draft && review}
      {@const changes = review.edit}
      {#if invalidated && !pending}
        <p role="status">La base de este borrador ya no es válida. Copia tus correcciones y pide otro borrador antes de proponerlo.</p>
      {/if}
      {#if outdated}
        <p role="status">Este borrador corresponde a la frase anterior. Pide otro para usar la nueva.</p>
        <button type="button" class="btn" onclick={() => phrase = requested}>Recuperar la frase anterior</button>
      {/if}
      <fieldset disabled={submitting}>
        <legend>Corrige el borrador antes de proponerlo</legend>
        {#each fields as key}
          <label>{editFields[key]}
            {#if key === 'engine'}
              <select bind:value={values.engine} disabled={disabled || outdated} onchange={() => values.model = ''}>
                {#each [...new Set(['default', draft.before.engine, values.engine, ...(store.engines?.engines.map(e => e.id) ?? [])])] as id}
                  {#if id}<option value={id}>{id}</option>{/if}
                {/each}
              </select>
            {:else}
              <textarea rows={key === 'model' ? 1 : 4} bind:value={values[key]} readonly={disabled || outdated}></textarea>
            {/if}
          </label>
        {/each}
        {#each ['add', 'remove'] as action}
          {@const ids = action === 'add' ? draft.edit.add : draft.edit.remove}
          {#if ids.length}
            <h3>{action === 'add' ? 'Permisos que puedes conceder' : 'Permisos que puedes retirar'}</h3>
            {#each ids as id}
              {@const info = permissionInfo(id, [])}
              {#if info}
                <label><input type="checkbox" value={id} bind:group={selected} disabled={disabled || outdated} />
                  {info.label} · {info.allows}</label>
              {/if}
            {/each}
          {/if}
        {/each}
      </fieldset>
      <h3>Cambios que vas a proponer</h3>
      {#each review.changed as key}
        <strong>{editFields[key]}</strong>
        <div class="compare">
          <div>Antes <WordDiff before={draft.before[key] ?? ''} after={changes[key] ?? ''} side="before" /></div>
          <div>Después
            {#if changes[key]}
              <WordDiff before={draft.before[key] ?? ''} after={changes[key] ?? ''} side="after" />
            {:else}
              <em>{key === 'model' ? 'Modelo predeterminado del motor' : 'Se vaciará este campo'}</em>
            {/if}
          </div>
        </div>
      {/each}
      <p>Conceder · {changes.add.map(id => permissionInfo(id, [])?.label).join(', ') || 'ninguno'}.
        Retirar · {changes.remove.map(id => permissionInfo(id, [])?.label).join(', ') || 'ninguno'}.</p>
      {#if review.empty}<p role="status">No hay cambios seleccionados.</p>{/if}
      <div>
        <button type="button" class="btn primary" onclick={propose}
          disabled={!supported || pending || invalidated || disabled || submitting || outdated || review.empty}>Dejar pendiente de revisión</button>
        <button type="button" class="btn" onclick={() => { discard(); phrase = ''; }} disabled={submitting}>Descartar borrador</button>
      </div>
    {/if}
  {/if}
</section>

<style>
  .edit, fieldset { display: grid; gap: .75rem; min-width: 0; overflow-wrap: anywhere; }
  fieldset { border: 0; padding: 0; }
  textarea, select { display: block; width: 100%; box-sizing: border-box; }
  .compare { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(16rem, 100%), 1fr)); gap: .75rem; }
  pre, .compare { white-space: pre-wrap; }
  button { justify-self: start; }
</style>
