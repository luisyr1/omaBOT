<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import PasswordManager from './PasswordManager.svelte';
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

<section class="page vault">
  <div class="page-inner">
  <h1>Bóveda</h1>
  <PasswordManager />
  <header>
    <h2>Logins guardados en este ordenador</h2>
    <button type="button" class="btn" disabled={busy} onclick={() => run(api.vaultList)}>Actualizar</button>
  </header>
  <p class="lede">Son independientes de 1Password. Los bots autorizados piden un login por su dominio. El usuario y la contraseña se guardan en el llavero y solo se entregan al programa de confianza que elijas.</p>
  {#if error}<p role="alert" class="notice bad">{error}</p>{/if}
  {#if entries.length === 0}<p class="none">No hay sitios guardados.</p>{/if}
  {#each entries as entry (entry.site)}
    <article class="card">
      <h3>{entry.site}</h3>
      <p><code>{JSON.stringify([entry.command.program, ...entry.command.args])}</code></p>
      {#each entry.grants as id (id)}
        <p>Uso sin preguntar para {store.bots.find((bot) => bot.id === id)?.name ?? id}
          <button type="button" class="btn" disabled={busy} onclick={() => run(() => api.vaultGrant(entry.site, id, false))}>Revocar</button>
        </p>
      {:else}
        <p>Se pide aprobación en cada uso.</p>
      {/each}
      <button type="button" class="btn" disabled={busy} onclick={() => prepare(entry)}>Preparar sustitución</button>
      {#if removing === entry.site}
        <button type="button" class="btn danger armed" disabled={busy} onclick={() => run(() => api.vaultRemove(entry.site))}>Confirmar borrado</button>
        <button type="button" class="btn" onclick={() => removing = ''}>Cancelar</button>
      {:else}
        <button type="button" class="btn danger" disabled={busy} onclick={() => removing = entry.site}>Borrar</button>
      {/if}
    </article>
  {/each}
  <form class="card" onsubmit={save}>
    <h3>Guardar o sustituir un login</h3>
    <p class="hint">Guardar de nuevo un sitio revoca todas sus concesiones. Usa un programa que controles fuera del área de trabajo de los bots. No pongas valores secretos en los argumentos.</p>
    <fieldset disabled={busy}>
      <label class="field"><span>Dominio exacto</span> <input class="input" required bind:value={site} placeholder="sitio.invalid" /></label>
      <label class="field"><span>Ruta absoluta del programa</span> <input class="input" required bind:value={program} /></label>
      <label class="field"><span>Argumentos literales (uno por línea)</span> <textarea class="textarea" rows="3" bind:value={args}></textarea></label>
      <label class="field"><span>Usuario</span> <input class="input" type="password" name="vault-user" required autocomplete="off" /></label>
      <label class="field"><span>Contraseña</span> <input class="input" type="password" name="vault-password" required autocomplete="new-password" /></label>
      <button type="submit" class="btn primary">Guardar en el llavero</button>
    </fieldset>
  </form>
  <form class="card" onsubmit={grant}>
    <h3>Conceder el uso sin preguntar</h3>
    <p class="hint">Solo para el sitio y bot elegidos. El bot debe tener activada la capacidad «Usar la bóveda de logins».</p>
    <fieldset disabled={busy || !entries.length || !bots.length}>
      <label class="field"><span>Sitio</span>
        <select class="select" bind:value={selectedSite} required>
          <option value="">Elige un sitio</option>
          {#each entries as entry (entry.site)}<option value={entry.site}>{entry.site}</option>{/each}
        </select>
      </label>
      <label class="field"><span>Bot</span>
        <select class="select" bind:value={botId} required>
          <option value="">Elige un bot</option>
          {#each bots as bot (bot.id)}<option value={bot.id}>{bot.name}</option>{/each}
        </select>
      </label>
      <button type="submit" class="btn primary">Conceder para este sitio y bot</button>
    </fieldset>
  </form>
  </div>
</section>

<style>
  header { margin-top: 14px; display: flex; align-items: center; justify-content: space-between; gap: 1rem; }
  .page-inner { max-width: 760px; }
  .lede { margin: -10px 0 0; }
  h2, h3 { margin: 0; color: var(--text-strong); font-size: 18px; overflow-wrap: anywhere; }
  .card { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; border-color: transparent; box-shadow: var(--lift-1), var(--edge); }
  .card p { margin: 0; line-height: 1.5; }
  article { justify-items: start; }
  .none { margin: 0; padding: 22px; border: 1px dashed var(--line); border-radius: var(--r-3); color: var(--muted); text-align: center; }
  .notice { margin: 0; padding: 10px 14px; border-radius: var(--r-2); background: var(--error-bg); color: var(--error-text); }
  fieldset { display: grid; gap: 14px; min-width: 0; margin: 0; padding: 0; border: 0; }
  fieldset:disabled { opacity: 0.6; }
  fieldset .btn { justify-self: start; }
  code { font-family: var(--mono); font-size: 13px; overflow-wrap: anywhere; }
</style>
