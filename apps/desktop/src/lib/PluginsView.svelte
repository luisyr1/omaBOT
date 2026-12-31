<!--
  Ajustes → Complementos: tu cuenta de Google (GoogleAccount) y las forjas (GitHub y Gitea): token
  (al llavero del sistema), URL base opcional, repositorio por defecto, cuenta opcional y
  «Probar conexión».
  Qué bot puede usar cada complemento se elige en el panel de cada agente.
-->
<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from './api';
  import ComplementFinder from './ComplementFinder.svelte';
  import { FORGES as KIND_INFO } from './complements';
  import ExamplePacks from './ExamplePacks.svelte';
  import { forgeBase, reconcileForgeGuide, saveThroughForgeGuide } from './forge-guide';
  import { forgeGuide } from './forge-guide.svelte';
  import GoogleAccount from './GoogleAccount.svelte';
  import { nameOf } from './look';
  import { store } from './store.svelte';
  import { pluginCap, type Plugin, type PluginKind } from './types';

  let { guide = false, working = $bindable(false) }: { guide?: boolean; working?: boolean } = $props();

  interface Draft {
    id?: string;
    kind: PluginKind;
    display_name: string;
    base_url: string;
    default_repo: string;
    login: string;
    enabled: boolean;
    busy: boolean;
    armedDelete: boolean;
    result: boolean | null;
    error: string | null;
    uncertain?: boolean;
  }

  let page = $state<HTMLElement>();
  let connectionsTitle = $state<HTMLElement>();
  let finderView = $state<ComplementFinder>();
  let packView = $state<ExamplePacks>();
  let googleView = $state<GoogleAccount>();
  let googleOriginPack = $state<string | null>(null);
  let googleKeyOriginPack = $state<string | null>(null);
  let packageReturn = $state<{ packId: string; attempt: number } | null>(null);
  let googleState = $state<'none' | 'connected' | 'reconnect'>();
  let drafts = $state<Draft[]>([]);
  let loading = $state(true);
  let listError = $state(false);
  const guideBlocked = $derived(guide && !!forgeGuide.attempt);

  function showGoogle(packId: string | null) {
    googleOriginPack = packId;
    googleView?.focus();
  }

  function authorizationStarted(packId: string | null, attempt: number) {
    googleOriginPack = null;
    googleKeyOriginPack = null;
    packageReturn = packId ? { packId, attempt } : null;
  }

  function authorizationCancelled(attempt: number) {
    if (packageReturn?.attempt !== attempt) return;
    const id = packageReturn.packId;
    packageReturn = null;
    if (id) packView?.focusPack(id);
  }

  function authorizationEnded(attempt: number) {
    if (packageReturn?.attempt === attempt) packageReturn = null;
  }

  function authorizationNeedsKey(packId: string | null, attempt: number) {
    if (packageReturn?.attempt === attempt) packageReturn = null;
    googleOriginPack = null;
    googleKeyOriginPack = packId;
  }

  function abandonPackageContext() {
    googleOriginPack = null;
  }

  function abandonGoogleRoute() {
    googleOriginPack = null;
    googleKeyOriginPack = null;
    packageReturn = null;
  }

  function fromPlugin(p: Plugin): Draft {
    return {
      id: p.id,
      kind: p.kind,
      display_name: p.display_name,
      base_url: p.config.base_url ?? '',
      default_repo: p.config.default_repo ?? '',
      login: p.config.login ?? '',
      enabled: p.enabled,
      busy: false,
      armedDelete: false,
      result: null,
      error: null,
    };
  }

  onMount(() => {
    void loadConnections(true);
  });

  async function loadConnections(initial = false) {
    loading = true;
    listError = false;
    try {
      store.plugins = await api.listPlugins();
      if (guide && reconcileForgeGuide(forgeGuide, store.plugins)) drafts = [];
      if (initial) {
        drafts = guide ? [] : store.plugins.map(fromPlugin);
        if (!store.plugins.length) add('github');
      }
    } catch {
      listError = true;
    } finally {
      loading = false;
    }
  }

  function saved(d: Draft): Plugin | undefined {
    return d.id ? store.plugins.find((p) => p.id === d.id) : undefined;
  }

  function add(kind: PluginKind) {
    drafts.push({
      kind,
      display_name: KIND_INFO[kind].title.split(' ')[0],
      base_url: '',
      default_repo: '',
      login: '',
      enabled: true,
      busy: false,
      armedDelete: false,
      result: null,
      error: null,
    });
  }

  /** Desde una ficha: enfoca la conexión que haya, sin crear ninguna. */
  function showForge(kind: PluginKind) {
    const target = page?.querySelector<HTMLElement>(`form[data-kind="${kind}"] input`)
      ?? page?.querySelector<HTMLElement>(`button[data-add="${kind}"]:not(:disabled)`)
      ?? connectionsTitle;
    target?.focus();
  }

  function users(id: string | undefined) {
    return id ? store.bots.filter((b) => b.capabilities?.includes(pluginCap(id))) : [];
  }

  async function saveAndTest(event: SubmitEvent, d: Draft) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    const field = form.elements.namedItem('forge-token') as HTMLInputElement;
    if (d.busy || loading || listError || d.uncertain || !store.connected || (guide && (d.id || working || guideBlocked))) return;
    const base = forgeBase(d.kind, d.base_url);
    if (guide && base === undefined) {
      field.value = '';
      d.error = 'No se pudo guardar la conexión. Usa una URL http(s) sin credenciales, consulta ni fragmento.';
      return;
    }
    d.busy = true;
    if (guide) working = true;
    d.error = null;
    d.result = null;
    const newConnection = !d.id;
    let confirmedSave = false;
    try {
      const input = {
        kind: d.kind,
        display_name: d.display_name,
        enabled: d.enabled,
        config: {
          base_url: d.base_url.trim() || undefined,
          default_repo: d.default_repo.trim() || undefined,
          login: d.login.trim() || undefined,
        },
        token: field.value.trim() || undefined,
      };
      field.value = '';
      let p: Plugin;
      if (guide) {
        const result = await saveThroughForgeGuide(forgeGuide,
          { kind: d.kind, base: base ?? '', name: d.display_name.trim() }, store.plugins,
          () => api.saveGuideForge(input));
        if (result.status === 'blocked') return;
        if (result.status === 'rejected') {
          d.error = 'No se pudo guardar la conexión. Revisa la URL, el repositorio y la cuenta.';
          return;
        }
        if (result.status === 'uncertain') {
          d.uncertain = true;
          d.error = 'No se pudo confirmar el alta de la conexión. Revisa las conexiones guardadas antes de iniciar otra alta.';
          await loadConnections();
          return;
        }
        p = result.plugin;
      } else {
        p = await api.savePlugin({ ...input, id: d.id });
      }
      confirmedSave = true;
      d.id = p.id;
      store.plugins = [...store.plugins.filter((plugin) => plugin.id !== p.id), p];
      if (p.secrets.includes('token')) d.result = (await api.testPlugin(p.id)).ok;
      else d.error = 'Guardado. Falta el token para poder probar la conexión.';
      await loadConnections();
    } catch {
      if (confirmedSave) {
        d.error = 'Conexión guardada. No se pudo comprobar la conexión.';
      } else if (newConnection) {
        d.uncertain = true;
        d.error = 'No se pudo confirmar el alta de la conexión. Revisa las conexiones guardadas antes de iniciar otra alta.';
        await loadConnections();
      } else {
        d.error = 'No se pudo guardar el cambio. Revisa la URL, el repositorio y el llavero. Si has cambiado de servidor, escribe un token nuevo.';
      }
    } finally {
      field.value = '';
      d.busy = false;
      if (guide) working = false;
    }
  }

  async function remove(d: Draft) {
    if (!d.id) {
      drafts = drafts.filter((x) => x !== d);
      return;
    }
    if (!d.armedDelete) {
      d.armedDelete = true;
      setTimeout(() => (d.armedDelete = false), 4000);
      return;
    }
    try {
      await api.deletePlugin(d.id);
      drafts = drafts.filter((x) => x !== d);
      await store.loadPlugins();
    } catch (err) {
      d.error = String(err);
    }
  }
</script>

<section class="page" class:guide>
  <div class="page-inner" bind:this={page}>
    <header>
      {#if !guide}<h1>Complementos</h1>{/if}
      <p class="lede">
        Conecta omaBOT con tus herramientas. Las claves y los permisos se guardan en el llavero de este
        ordenador. De GitHub y Gitea eliges, en cada agente, quién puede usarlos. Fusionar un PR siempre
        lo decides tú.
      </p>
    </header>

    {#if !guide}
      <GoogleAccount bind:this={googleView} bind:situation={googleState} authorizationOrigin={googleKeyOriginPack ?? googleOriginPack}
        onAuthorizationStarted={authorizationStarted} onAuthorizationCancelled={authorizationCancelled}
        onAuthorizationEnded={authorizationEnded} onAuthorizationNeedsKey={authorizationNeedsKey}
        onAuthorizationAbandoned={abandonGoogleRoute} />
      <ComplementFinder bind:this={finderView} pluginsKnown={!loading && !listError} google={googleState}
        onForge={(kind) => { abandonPackageContext(); showForge(kind); }} onGoogle={showGoogle} onAbandonPackage={abandonPackageContext} />
      <ExamplePacks bind:this={packView} />
      <p class="hint demo-limit">Las fichas pendientes son propuestas, no conexiones. Sus ejemplos usan datos ficticios locales y no crean cuentas, instalan software, conceden herramientas ni activan rutinas.</p>
      <div class="connections-head">
        <h2 tabindex="-1" bind:this={connectionsTitle}>Conexiones de GitHub y Gitea</h2>
        <button type="button" class="btn" onclick={() => finderView?.focusLast()}>Volver a la búsqueda</button>
      </div>
    {/if}

    {#if listError || (guide && forgeGuide.attempt?.phase === 'uncertain')}
      {#if listError}<p role="alert">No se pudieron leer las conexiones guardadas.</p>{/if}
      {#if guide && forgeGuide.attempt?.phase === 'uncertain'}
        <p role="alert">Hay un alta sin confirmar. Actualiza las conexiones antes de iniciar otra.</p>
      {/if}
      <button type="button" class="btn" disabled={loading || working}
        onclick={() => loadConnections(!drafts.length)}>Actualizar conexiones</button>
    {/if}
    <div class="cards">
      {#if guide}
        {#each store.plugins.filter((plugin) => !drafts.some((d) => d.id === plugin.id)) as plugin (plugin.id)}
          <article class="card plugin">
            <h3>{plugin.display_name}</h3>
            <p class="hint">{plugin.config.base_url ?? KIND_INFO[plugin.kind].urlPlaceholder}</p>
            <p class="hint">Guardada · Edita esta conexión desde Ajustes → Complementos.</p>
          </article>
        {/each}
      {/if}
      {#each drafts as d, i (d.id ?? `nuevo-${i}`)}
        {@const p = saved(d)}
        {@const info = KIND_INFO[d.kind]}
        {#if guide && d.id}
          <article class="card plugin">
            <h3>{d.display_name}</h3>
            <p class="hint">Conexión guardada · Edita esta conexión desde Ajustes → Complementos.</p>
            {#if d.busy}<p role="status">Comprobando la conexión…</p>
            {:else if d.error}<p role="alert">{d.error}</p>
            {:else if d.result !== null}
              <p role="status">{d.result ? 'Conexión comprobada.' : 'No se pudo comprobar la conexión.'}</p>
            {/if}
          </article>
        {:else}
        <form class="card plugin" data-kind={d.kind} onsubmit={(event) => saveAndTest(event, d)}>
          <div class="top">
            <span class="logo {d.kind}" aria-hidden="true">{d.kind === 'github' ? 'GH' : 'Gt'}</span>
            <div class="title">
              <h3>{d.display_name || info.title}</h3>
              <span class="hint">{info.blurb}</span>
            </div>
            {#if p?.identity}
              <span class="pill ok">{guide ? 'Conexión comprobada' : `@${p.identity}`}</span>
            {:else if p?.secrets.includes('token')}
              <span class="pill warn">Sin probar</span>
            {:else}
              <span class="pill off">Sin token</span>
            {/if}
          </div>

          <div class="grid2">
            <label class="field">
              <span>Nombre</span>
              <input class="input" bind:value={drafts[i].display_name} maxlength="40" />
            </label>
            <label class="field">
              <span>Repositorio por defecto</span>
              <input class="input mono" bind:value={drafts[i].default_repo} placeholder="propietario/nombre" spellcheck="false" />
            </label>
            <label class="field">
              <span>URL base {d.kind === 'github' ? '(opcional)' : ''}</span>
              <input class="input mono" bind:value={drafts[i].base_url} placeholder={info.urlPlaceholder} spellcheck="false" />
              <small>{info.urlHint}</small>
            </label>
            <label class="field">
              <span>Token</span>
              <input
                class="input mono"
                type="password"
                autocomplete="off"
                name="forge-token"
                disabled={d.busy}
                placeholder={p?.secrets.includes('token') ? '•••••••• guardado en el llavero' : 'Pega aquí el token'}
                spellcheck="false"
              />
              <small>{info.tokenHint}</small>
              {#if p?.secrets.includes('token')}
                <small>Si cambias la URL a otro servidor, escribe un token nuevo: el guardado no se envía a otra dirección.</small>
              {/if}
            </label>
            <label class="field">
              <span>Cuenta del token (opcional)</span>
              <input class="input mono" bind:value={drafts[i].login} placeholder="usuario" spellcheck="false" />
              <small>Para asignar issues si el token no puede leer el usuario (Gitea sin read:user).</small>
            </label>
          </div>

          <label class="check">
            <input type="checkbox" bind:checked={drafts[i].enabled} />
            Activado
          </label>

          {#if p}
            {@const who = users(p.id)}
            <p class="hint">
              {#if who.length}
                Pueden usarlo: {who.map((b) => nameOf(b)).join(', ')}.
              {:else}
                Ningún agente lo tiene permitido todavía (se elige en el panel de cada agente).
              {/if}
            </p>
          {/if}

          <div class="row">
            <button type="submit" class="btn primary" disabled={d.busy || loading || listError || d.uncertain || guideBlocked || (guide && working) || !store.connected}>
              {d.busy ? 'Guardando…' : p ? 'Guardar y probar conexión' : 'Guardar y probar'}
            </button>
            <span class="spacer"></span>
            {#if !guide || !d.id}
            <button type="button" class="btn danger" class:armed={d.armedDelete} onclick={() => remove(d)} disabled={d.busy}>
              {d.id ? (d.armedDelete ? '¿Seguro? Pulsa otra vez' : 'Quitar') : 'Descartar'}
            </button>
            {/if}
          </div>
          {#if d.error}
            <p class="result bad" role="alert">{d.error}</p>
          {:else if d.result !== null}
            <p class="result" class:ok={d.result} class:bad={!d.result} role="status">{d.result ? '✓ Conexión comprobada.' : '✗ Guardado, pero no se pudo comprobar la conexión.'}</p>
          {/if}
        </form>
        {/if}
      {/each}
    </div>

    <div class="add">
      <button class="btn" data-add="github" onclick={() => add('github')} disabled={!store.connected || loading || listError || working || guideBlocked || drafts.some((d) => d.uncertain)}>+ Conectar GitHub</button>
      <button class="btn" data-add="gitea" onclick={() => add('gitea')} disabled={!store.connected || loading || listError || working || guideBlocked || drafts.some((d) => d.uncertain)}>+ Conectar Gitea / Forgejo</button>
    </div>
  </div>
</section>

<style>
  .connections-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
  .demo-limit { margin: 0; }
  h2 { margin: 0; font-size: 20px; color: var(--text-strong); }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 460px), 1fr));
    gap: 16px;
  }
  .plugin {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .logo {
    width: 42px;
    height: 42px;
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: 900;
    font-family: var(--mono);
    color: var(--on-accent);
    background: var(--text);
    flex: none;
  }
  .logo.gitea {
    background: var(--green);
  }
  .title {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  h3 {
    margin: 0;
    font-size: 18px;
    font-weight: 900;
    color: var(--text-strong);
  }
  .grid2 {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 14px 16px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 800;
    color: var(--soft);
    cursor: pointer;
  }
  .check input {
    width: 18px;
    height: 18px;
    accent-color: var(--blue);
  }
  .hint {
    margin: 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .spacer {
    flex: 1;
  }
  .result {
    margin: 0;
  }
  .add {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
  .guide .page-inner { padding: 0; }
  .guide .grid2 { grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr)); }
</style>
