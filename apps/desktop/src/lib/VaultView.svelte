<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import { store } from './store.svelte';
  import { CAP_VAULT, type VaultEntry } from './types';

  let entries = $state<VaultEntry[]>([]);
  let site = $state('');
  let program = $state('');
  let args = $state('');
  let botId = $state('');
  let selectedSite = $state('');
  let removing = $state('');
  let busy = $state(false);
  let error = $state('');
  let bots = $derived(store.bots.filter((bot) => bot.capabilities?.includes(CAP_VAULT)));

  async function run(action: () => Promise<VaultEntry[]>) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      entries = await action();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => { void run(api.vaultList); });

  function prepare(entry: VaultEntry) {
    site = entry.site;
    program = entry.command.program;
    args = entry.command.args.join('\n');
  }

  function save(event: SubmitEvent) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    const fields = new FormData(form);
    const username = String(fields.get('vault-user') ?? '');
    const password = String(fields.get('vault-password') ?? '');
    for (const field of form.querySelectorAll<HTMLInputElement>('input[type=password]')) field.value = '';
    void run(() => api.vaultSave(site, { program, args: args ? args.split('\n') : [] }, username, password));
  }

  function grant(event: SubmitEvent) {
    event.preventDefault();
    if (selectedSite && botId) void run(() => api.vaultGrant(selectedSite, botId, true));
  }
</script>

<section class="vault">
  <header>
    <h1>Bóveda</h1>
    <button type="button" disabled={busy} onclick={() => run(api.vaultList)}>Actualizar</button>
  </header>
  <p>Los bots autorizados piden un login por su dominio. El usuario y la contraseña se guardan en el llavero y solo se entregan al programa de confianza que elijas.</p>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if entries.length === 0}<p>No hay sitios guardados.</p>{/if}
  {#each entries as entry (entry.site)}
    <article>
      <h2>{entry.site}</h2>
      <p><code>{JSON.stringify([entry.command.program, ...entry.command.args])}</code></p>
      {#each entry.grants as id (id)}
        <p>Uso sin preguntar para {store.bots.find((bot) => bot.id === id)?.name ?? id}
          <button type="button" disabled={busy} onclick={() => run(() => api.vaultGrant(entry.site, id, false))}>Revocar</button>
        </p>
      {:else}
        <p>Se pide aprobación en cada uso.</p>
      {/each}
      <button type="button" disabled={busy} onclick={() => prepare(entry)}>Preparar sustitución</button>
      {#if removing === entry.site}
        <button type="button" disabled={busy} onclick={() => run(() => api.vaultRemove(entry.site))}>Confirmar borrado</button>
        <button type="button" onclick={() => removing = ''}>Cancelar</button>
      {:else}
        <button type="button" disabled={busy} onclick={() => removing = entry.site}>Borrar</button>
      {/if}
    </article>
  {/each}
  <form onsubmit={save}>
    <h2>Guardar o sustituir un login</h2>
    <p>Guardar de nuevo un sitio revoca todas sus concesiones. Usa un programa que controles fuera del área de trabajo de los bots. No pongas valores secretos en los argumentos.</p>
    <fieldset disabled={busy}>
      <label>Dominio exacto <input required bind:value={site} placeholder="sitio.invalid" /></label>
      <label>Ruta absoluta del programa <input required bind:value={program} /></label>
      <label>Argumentos literales (uno por línea) <textarea rows="3" bind:value={args}></textarea></label>
      <label>Usuario <input type="password" name="vault-user" required autocomplete="off" /></label>
      <label>Contraseña <input type="password" name="vault-password" required autocomplete="new-password" /></label>
      <button type="submit">Guardar en el llavero</button>
    </fieldset>
  </form>
  <form onsubmit={grant}>
    <h2>Conceder el uso sin preguntar</h2>
    <p>Solo para el sitio y bot elegidos. El bot debe tener activada la capacidad «Usar la bóveda de logins».</p>
    <fieldset disabled={busy || !entries.length || !bots.length}>
      <label>Sitio
        <select bind:value={selectedSite} required>
          <option value="">Elige un sitio</option>
          {#each entries as entry (entry.site)}<option value={entry.site}>{entry.site}</option>{/each}
        </select>
      </label>
      <label>Bot
        <select bind:value={botId} required>
          <option value="">Elige un bot</option>
          {#each bots as bot (bot.id)}<option value={bot.id}>{bot.name}</option>{/each}
        </select>
      </label>
      <button type="submit">Conceder para este sitio y bot</button>
    </fieldset>
  </form>
</section>

<style>
  .vault { overflow: auto; padding: 1.5rem; }
  header { display: flex; align-items: center; justify-content: space-between; gap: 1rem; }
  article, form { padding-block: 0.8rem; border-top: 1px solid var(--line); }
  fieldset { border: 0; padding: 0; display: grid; gap: 0.75rem; max-width: 36rem; }
  label { display: grid; gap: 0.25rem; }
  code { overflow-wrap: anywhere; }
</style>
