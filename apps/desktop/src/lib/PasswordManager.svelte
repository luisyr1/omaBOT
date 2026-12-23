<!-- Vincular entradas de 1Password (#1619). Solo guarda una referencia: ni lee contraseñas ni da
     permisos. Lo que llega del gestor es texto ajeno y se pinta siempre con SeenText. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    aliasError, CHOICE_MS, createdBy, CONNECT_NOTE, CONNECT_STEPS, groupAccounts, MANAGER_CAPABILITY, otherSite, passwordManager, problemOf,
    PROBLEMS, readSite, sameEntry, SITE_ERRORS, siteForms, skippedNote, suggestAlias, surelyNotSaved,
    type Account, type Entry, type ManagerLink, type Problem, type Site,
  } from './password-manager';
  import SeenText from './SeenText.svelte';
  import { store } from './store.svelte';

  type Step = 'idle' | 'site' | 'searching' | 'choose' | 'linking' | 'problem';

  const host = passwordManager.host();
  const offered = $derived(store.connection.capabilities?.includes(MANAGER_CAPABILITY) ?? false);
  const usable = $derived(host === 'linux' && store.connected && offered);

  let step = $state<Step>('idle');
  let links = $state<ManagerLink[]>();
  let listFailed = $state(false);
  let notice = $state('');
  let siteText = $state('');
  let siteError = $state('');
  let site = $state<Site>({ ascii: '' });
  let accounts = $state<Account[]>([]);
  let accountKey = $state('');
  let choice = $state('');
  let skipped = $state(0);
  let alias = $state('');
  let formError = $state('');
  let stale = $state(false);
  let slow = $state(false);
  let cancelling = $state(false);
  let problem = $state<Problem>('unknown');
  let removing = $state('');
  let busy = $state(false);

  let root: HTMLElement;
  let alive = true;
  /** Cada búsqueda o vínculo lleva el suyo: una respuesta que llega tarde no pisa lo de ahora. */
  let turn = 0;
  /** Igual con la lista: solo vale la última que se pidió. */
  let listTurn = 0;
  let retrying = false;
  let previous: Entry | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const typed = $derived(readSite(siteText));
  const account = $derived(accounts.find((entry) => entry.key === accountKey));
  const picked = $derived(account?.entries.find((entry) => entry.choice === choice));
  const explained = $derived(PROBLEMS[problem]);

  onMount(() => {
    // Una recarga de la página no desmonta nada: se suelta aquí y al volver a entrar.
    const leave = () => { void passwordManager.cancel(); };
    window.addEventListener('pagehide', leave);
    leave();
    return () => {
      alive = false;
      window.removeEventListener('pagehide', leave);
      clearTimeout(timer);
      leave();
    };
  });

  $effect(() => { if (usable) void refresh(); });

  /** `true` si la lista que se ve es la que se acaba de leer. */
  async function refresh(): Promise<boolean> {
    const mine = ++listTurn;
    const reply = await passwordManager.list();
    if (!alive || mine !== listTurn) return false;
    if (reply.state === 'links') links = reply.links;
    listFailed = reply.state !== 'links';
    return !listFailed;
  }

  async function show(next: Step, focus: string) {
    step = next;
    await tick();
    const target = root?.querySelector<HTMLElement>(focus);
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: 'nearest' });
  }

  function open() {
    notice = '';
    siteText = '';
    siteError = '';
    alias = '';
    previous = undefined;
    void show('site', '[data-site]');
  }

  /** Vuelve a la lista y olvida lo que se había escrito y encontrado. */
  function close(message = '') {
    clearTimeout(timer);
    turn += 1;
    accounts = [];
    previous = undefined;
    siteText = alias = choice = accountKey = '';
    notice = message;
    void show('idle', message ? '[data-notice]' : '[data-open]');
  }

  function fail(next: Problem) {
    problem = next;
    accounts = [];
    void show('problem', '[data-problem]');
  }

  function submitSite(event: SubmitEvent) {
    event.preventDefault();
    if ('error' in typed) {
      siteError = SITE_ERRORS[typed.error];
      void show('site', '[data-site]');
      return;
    }
    void search(typed);
  }

  async function search(next: Site) {
    const mine = ++turn;
    clearTimeout(timer);
    site = next;
    // De una dirección pegada no se guarda ni la ruta, ni siquiera en la casilla.
    siteText = next.unicode ?? next.ascii;
    siteError = formError = '';
    stale = slow = cancelling = false;
    timer = setTimeout(() => { slow = true; }, 8000);
    const started = performance.now();
    void show('searching', '[data-wait]');
    const reply = await passwordManager.select(next.ascii);
    if (!alive || mine !== turn) return;
    clearTimeout(timer);
    if (reply.state === 'cancelled') { void show('site', '[data-site]'); return; }
    if (reply.state !== 'choices') { fail(problemOf(reply.state, performance.now() - started)); return; }
    skipped = reply.skipped;
    if (!reply.items.length) { void passwordManager.cancel(); fail(skipped ? 'untitled' : 'none'); return; }
    accounts = groupAccounts(reply.items);
    const old = previous;
    const same = old && accounts.flatMap((group) => group.entries.map((entry) => ({ group, entry }))).find(({ entry }) => sameEntry(entry, old));
    if (same) {
      accountKey = same.group.key;
      choice = same.entry.choice;
    } else {
      accountKey = accounts.length === 1 ? accounts[0].key : '';
      choice = accounts.length === 1 && accounts[0].entries.length === 1 ? accounts[0].entries[0].choice : '';
    }
    alias ||= suggestAlias(next, links ?? []);
    timer = setTimeout(expire, CHOICE_MS);
    void show('choose', '[data-choose]');
  }

  function expire() {
    stale = true;
    previous = picked;
    void passwordManager.cancel();
  }

  function pickAccount(group: Account) {
    accountKey = group.key;
    choice = group.entries.length === 1 ? group.entries[0].choice : '';
    formError = '';
  }

  async function link(event: SubmitEvent) {
    event.preventDefault();
    if (stale) { previous = picked ?? previous; void search(site); return; }
    if (!picked) {
      formError = accountKey ? 'Elige la entrada que quieres vincular.' : 'Elige primero la cuenta.';
      void show('choose', 'input[type=radio]');
      return;
    }
    const wrong = aliasError(alias);
    if (wrong) { formError = wrong; void show('choose', '[data-alias]'); return; }
    const mine = ++turn;
    clearTimeout(timer);
    formError = '';
    slow = cancelling = false;
    timer = setTimeout(() => { slow = true; }, 8000);
    previous = picked;
    const before = links ?? [];
    const started = performance.now();
    void show('linking', '[data-wait]');
    const reply = await passwordManager.link(picked.choice, alias.trim());
    const elapsed = performance.now() - started;
    const known = reply.state === 'linked' && (reply.created === false || before.some((item) => item.id === reply.link.id));
    const created = createdBy(reply, before);
    if (!alive || cancelling) {
      // Se canceló o se salió de aquí. Solo se quita lo que consta que se acaba de crear: ante la duda, se deja y se dice.
      const nothing = surelyNotSaved(reply.state)
        || (reply.state === 'linked' && created && (await passwordManager.unlink(reply.link.id)).state === 'unlinked');
      if (!alive || mine !== turn) return;
      await refresh();
      if (!alive || mine !== turn) return;
      close(nothing ? 'Cancelado. No se ha guardado nada.'
        : known && reply.state === 'linked' ? `Cancelado. Esa entrada ya estaba vinculada como «${reply.link.alias}» y no ha cambiado nada.`
        : 'Puede que haya quedado vinculada. Revísalo en la lista.');
      return;
    }
    if (mine !== turn) return;
    clearTimeout(timer);
    if (reply.state === 'linked') {
      const { link: made } = reply;
      if (!known) links = [...before, made];
      void refresh();
      close(known ? `Esa entrada ya estaba vinculada como «${made.alias}». No ha cambiado nada.`
        : created ? `«${made.alias}» ha quedado vinculada.` : `Esa entrada está vinculada como «${made.alias}».`);
      return;
    }
    if (reply.state === 'cancelled') { close('Cancelado. No se ha guardado nada.'); return; }
    await refresh();
    if (!alive || mine !== turn) return;
    fail(problemOf(reply.state, elapsed));
  }

  /** Al buscar se vuelve en el acto. Al vincular se espera a saber si llegó a escribirse. */
  function cancel() {
    if (step === 'searching') {
      turn += 1;
      clearTimeout(timer);
      void passwordManager.cancel();
      void show('site', '[data-site]');
    } else if (step === 'linking') {
      if (cancelling) return;
      cancelling = true;
      void passwordManager.cancel();
    } else {
      void passwordManager.cancel();
      close();
    }
  }

  async function retry() {
    if (retrying || step !== 'problem') return;
    const mine = turn;
    retrying = true;
    // Por si la que estorba se quedó a medias en esta misma ventana.
    if (problem === 'busy') await passwordManager.cancel();
    retrying = false;
    // Entre medias se pudo cerrar.
    if (alive && mine === turn) void search(site);
  }

  async function unlink(item: ManagerLink) {
    if (busy) return;
    busy = true;
    const { state } = await passwordManager.unlink(item.id);
    if (!alive) return;
    const read = await refresh();
    if (!alive) return;
    busy = false;
    removing = '';
    notice = state === 'unlinked' ? `«${item.alias}» ya no está vinculada. En 1Password sigue igual.`
      : state === 'not_found' ? 'Esa entrada ya no estaba vinculada.'
      : !read || links?.some((other) => other.id === item.id) ? `No consta que «${item.alias}» se haya desvinculado. Vuelve a intentarlo.`
      : `«${item.alias}» ya no está vinculada. En 1Password sigue igual.`;
    await tick();
    root?.querySelector<HTMLElement>('[data-notice]')?.focus();
  }

  async function ask(id: string) {
    notice = '';
    removing = id;
    await tick();
    root?.querySelector<HTMLElement>('[data-confirm]')?.focus();
  }

  async function keep(id: string) {
    removing = '';
    await tick();
    [...(root?.querySelectorAll<HTMLElement>('[data-unlink]') ?? [])].find((button) => button.dataset.unlink === id)?.focus();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.isComposing || (step === 'idle' && !removing)) return;
    event.preventDefault();
    event.stopPropagation();
    if (removing) void keep(removing); else cancel();
  }
</script>

{#snippet address(value: Site)}
  <span class="address"><SeenText text={value.unicode ?? value.ascii} />{#if value.unicode}<small>En internet se escribe <code>{value.ascii}</code></small>{/if}</span>
{/snippet}

{#snippet waiting(title: string, text: string)}
  <div class="wait">
    <span class="spin" aria-hidden="true"></span>
    <div role="status">
      <h3 tabindex="-1" data-wait>{title}</h3>
      <p>{text}</p>
      {#if slow}<p>Tarda más de lo normal. Mira si 1Password tiene una ventana esperando tu permiso.</p>{/if}
    </div>
  </div>
  <div class="actions"><button type="button" class="btn" disabled={cancelling} aria-busy={cancelling} onclick={cancel}>{cancelling ? 'Cancelando…' : 'Cancelar'}</button></div>
{/snippet}

{#snippet connectSteps()}
  <ol>{#each CONNECT_STEPS as line (line)}<li>{line}</li>{/each}</ol>
  <p class="soft">{CONNECT_NOTE}</p>
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="card manager" aria-labelledby="manager-title" bind:this={root} {onkeydown}>
  <header>
    <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="8" cy="12" r="4.2" /><path d="M12.2 12H21m-3.2 0v3.4M14.8 12v2.4" /></svg>
    <div>
      <h2 id="manager-title">1Password</h2>
      <p>Dile a omaBOT qué entrada de 1Password corresponde a cada web.</p>
    </div>
  </header>
  <p class="promise">Aquí no se lee ni se guarda ninguna contraseña, y ningún bot recibe permiso todavía. Usarlas para entrar en webs llegará más adelante.</p>

  {#if host !== 'linux'}
    <p class="away" data-away={host}>{host === 'mac' ? 'Por ahora 1Password solo se puede conectar en Linux. En Mac todavía no está disponible.' : 'Desde el navegador no se puede conectar 1Password. Abre omaBOT en el ordenador donde lo tienes instalado.'}</p>
  {:else if !store.connected && step === 'idle'}
    <p class="away" data-away="offline">Sin conexión con omaBOT. Esto aparecerá cuando se recupere.</p>
  {:else if !offered && step === 'idle'}
    <div class="away" data-away="old"><strong>{PROBLEMS.unsupported.title}</strong><p>{PROBLEMS.unsupported.text}</p></div>
  {:else}
    {#if step === 'idle'}
      <p class="said" role="status" tabindex="-1" data-notice>{#if notice}<SeenText text={notice} />{/if}</p>
      {#if links?.length}
        <ul class="links" aria-label="Entradas vinculadas">
          {#each links as item (item.id)}
            <li>
              <div class="what">
                <strong><SeenText text={item.alias} /></strong>
                {@render address(siteForms(item.site))}
              </div>
              {#if removing === item.id}
                <div class="confirm" role="group" aria-label="Confirmar">
                  <p id="manager-forget">omaBOT olvidará esta entrada. En 1Password no se borra nada.</p>
                  <button type="button" class="btn danger armed" data-confirm aria-describedby="manager-forget" aria-busy={busy} onclick={() => unlink(item)}>Sí, desvincular</button>
                  <button type="button" class="btn" disabled={busy} onclick={() => keep(item.id)}>Cancelar</button>
                </div>
              {:else}
                <span class="pill ok">Vinculada</span>
                <button type="button" class="btn" data-unlink={item.id} aria-label={`Desvincular ${item.alias}`} disabled={busy} onclick={() => ask(item.id)}>Desvincular</button>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if listFailed}
        <p class="away" role="alert">No se ha podido leer la lista de entradas vinculadas.</p>
        <div class="actions"><button type="button" class="btn" onclick={refresh}>Volver a intentarlo</button></div>
      {:else if links}
        <div class="actions"><button type="button" class={['btn', !links.length && 'primary']} data-open onclick={open}>{links.length ? 'Vincular otra entrada' : 'Conectar 1Password'}</button></div>
      {/if}
    {:else if step === 'site'}
      <form onsubmit={submitSite} novalidate>
        <label class="field"><span>¿Para qué web?</span>
          <input class="input" data-site type="text" inputmode="url" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="ejemplo.com"
            aria-describedby="manager-site-help" aria-invalid={!!siteError} bind:value={siteText} oninput={() => (siteError = '')} /></label>
        <div id="manager-site-help" class="help">
          {#if siteError}<p class="bad" role="alert">{siteError}</p>
          {:else if !('error' in typed)}<p>Se buscará {@render address(typed)}</p>
          {:else}<p>Puedes pegar la dirección entera: solo se usa el nombre de la web.</p>{/if}
        </div>
        <div class="actions">
          <button type="submit" class="btn primary">Buscar en 1Password</button>
          <button type="button" class="btn quiet" onclick={cancel}>Cancelar</button>
        </div>
      </form>
    {:else if step === 'searching'}
      {@render waiting('Buscando en 1Password…', 'Si 1Password pide permiso o que lo desbloquees, acéptalo en su ventana.')}
    {:else if step === 'linking'}
      {@render waiting('Vinculando…', 'Se comprueba que la entrada sigue igual. 1Password puede volver a pedir permiso.')}
    {:else if step === 'choose'}
      <form onsubmit={link} novalidate>
        <h3 tabindex="-1" data-choose>{accounts.length > 1 ? 'Elige la cuenta y la entrada' : accounts[0]?.entries.length === 1 ? 'Se ha encontrado una entrada' : 'Elige la entrada'}</h3>
        <p class="target">Para {@render address(site)}</p>
        {#if accounts.length > 1}
          <fieldset>
            <legend>Cuenta de 1Password</legend>
            <div class="options">
              {#each accounts as group (group.key)}
                <label><input type="radio" name="manager-account" checked={accountKey === group.key} onchange={() => pickAccount(group)} />
                  <span>{group.name}<small>{group.entries.length === 1 ? '1 entrada' : `${group.entries.length} entradas`}</small></span></label>
              {/each}
            </div>
            <p class="soft">omaBOT no recibe el nombre de tus cuentas: elige una y mira qué entradas aparecen.</p>
          </fieldset>
        {/if}
        {#if account}
          <fieldset>
            <legend>Entrada</legend>
            <div class="options many">
              {#each account.entries as entry (entry.choice)}
                <label><input type="radio" name="manager-entry" value={entry.choice} bind:group={choice} onchange={() => (formError = '')} />
                  <span><SeenText text={entry.title} />{#if entry.detail}<small>{entry.detail}</small>{/if}</span></label>
              {/each}
            </div>
          </fieldset>
        {/if}
        {#if skipped}<p class="soft">{skippedNote(skipped)}</p>{/if}
        <label class="field"><span>Nombre en omaBOT</span>
          <input class="input" data-alias type="text" autocomplete="off" spellcheck="false" aria-describedby="manager-alias-help" bind:value={alias} oninput={() => (formError = '')} />
          <small id="manager-alias-help">Para reconocerla en la lista. Se guarda en omaBOT: no pongas aquí datos privados.</small></label>
        {#if formError}<p class="bad" role="alert">{formError}</p>{/if}
        {#if stale}<p class="bad" role="alert">Han pasado casi dos minutos y la búsqueda ha caducado. Busca otra vez: se conserva lo que habías puesto.</p>{/if}
        <div class="actions">
          <button type="submit" class="btn primary">{stale ? 'Buscar otra vez' : 'Vincular'}</button>
          <button type="button" class="btn quiet" onclick={cancel}>Cancelar</button>
        </div>
      </form>
    {:else}
      <div class="problem" data-kind={problem}>
        <h3 tabindex="-1" data-problem>{explained.title}</h3>
        {#if problem === 'none' || problem === 'untitled'}<p class="target">Web buscada: {@render address(site)}</p>{/if}
        <p>{explained.text}</p>
        {#if explained.steps}<ol>{#each explained.steps as line (line)}<li>{line}</li>{/each}</ol>{/if}
        {#if problem === 'setup'}<p class="soft">{CONNECT_NOTE}</p>{/if}
        {#if problem === 'untitled'}<p class="soft">Entradas que no se enseñan: {skipped}.</p>{/if}
        {#if explained.connect}
          <details><summary>{problem === 'none' ? '¿Seguro que está en 1Password? Revisa la conexión' : '¿Es la primera vez o sigue igual? Revisa la conexión'}</summary>{@render connectSteps()}</details>
        {/if}
        <div class="actions">
          {#if problem === 'unknown'}
            <button type="button" class="btn primary" onclick={() => close()}>Ver la lista</button>
          {:else}
            {#if problem === 'none'}
              <button type="button" class="btn primary" onclick={() => search(siteForms(otherSite(site.ascii)))}>Probar {site.ascii.startsWith('www.') ? 'sin' : 'con'} «www.»</button>
              <button type="button" class="btn" onclick={() => show('site', '[data-site]')}>Cambiar la web</button>
            {/if}
            {#if problem !== 'unsupported'}
              <button type="button" class={['btn', problem !== 'none' && 'primary']} disabled={!store.connected} onclick={retry}>Volver a intentarlo</button>
            {/if}
            <button type="button" class="btn quiet" onclick={cancel}>Cerrar</button>
          {/if}
        </div>
      </div>
    {/if}
  {/if}
</section>

<style>
  .manager { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; border-color: transparent; }
  header { display: flex; align-items: center; gap: 14px; }
  header > div { min-width: 0; }
  header svg { flex: none; width: 40px; height: 40px; padding: 8px; border-radius: var(--r-2); background: var(--neutral-tint); fill: none; stroke: var(--text-strong); stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
  h2, h3 { margin: 0; color: var(--text-strong); overflow-wrap: anywhere; }
  h2 { font-size: 18px; }
  /* Reciben el foco para que el lector de pantalla siga el paso. No son controles. */
  h3:focus-visible, .said:focus-visible { outline: none; }
  h3 { font-size: 16px; }
  p { margin: 0; line-height: 1.5; overflow-wrap: anywhere; }
  header p, .soft { color: var(--muted); font-size: 13.5px; }
  .promise { padding: 10px 14px; border-radius: var(--r-2); background: var(--bg-dark); color: var(--soft); font-size: 13.5px; }
  .away { padding: 16px; border: 1px dashed var(--line); border-radius: var(--r-2); color: var(--soft); }
  .away strong { color: var(--text-strong); }
  .said { color: var(--text-strong); font-weight: 700; }
  .said:empty { position: absolute; }
  .bad { color: var(--red); font-size: 14px; font-weight: 700; }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; }
  form, .problem { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; }
  form, .problem, .wait { animation: rise-in var(--t-3) var(--ease-out) backwards; }
  .help { min-height: 21px; margin-top: -6px; color: var(--muted); font-size: 13.5px; }
  .address { color: var(--text-strong); font-weight: 700; overflow-wrap: anywhere; }
  .address small { display: block; color: var(--muted); font-size: 12.5px; font-weight: 600; }
  code { font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }
  .target { color: var(--soft); }

  .links { display: grid; margin: 0; padding: 0; list-style: none; }
  .links li { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding: 12px 0; border-top: 1px solid var(--line); }
  .links li:last-child { border-bottom: 1px solid var(--line); }
  .what { display: grid; flex: 1 1 200px; gap: 2px; min-width: 0; overflow-wrap: anywhere; }
  .what strong { color: var(--text-strong); font-size: 15px; }
  .what .address { color: var(--muted); font-size: 13.5px; font-weight: 600; }
  .links .pill { background: none; padding-inline: 0; }
  .confirm { display: flex; flex: 1 1 100%; flex-wrap: wrap; align-items: center; gap: 8px; }
  .confirm p { flex: 1 1 240px; color: var(--soft); font-size: 13.5px; }

  .wait { display: flex; align-items: flex-start; gap: 14px; }
  .wait [role='status'] { display: grid; gap: 4px; min-width: 0; }
  .wait p { color: var(--soft); font-size: 14px; }
  .spin { flex: none; width: 20px; height: 20px; margin-top: 2px; border: 2.5px solid var(--blue); border-inline-end-color: transparent; border-radius: 50%; animation: btn-busy 900ms steps(12) infinite; }

  fieldset { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-width: 0; margin: 0; padding: 0; border: 0; }
  legend { margin-bottom: 8px; padding: 0; color: var(--soft); font-size: 13px; font-weight: 800; }
  .options { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
  .many { max-height: 320px; overflow-y: auto; }
  .options label { display: flex; align-items: center; gap: 12px; min-height: 44px; padding: 8px 14px; border: 1px solid transparent; border-radius: var(--r-2); background: var(--bg-dark); color: var(--text-strong); font-weight: 700; cursor: pointer; transition: border-color var(--t-1), background-color var(--t-1); }
  .options label:hover { border-color: var(--control-line); }
  .options label:has(:checked) { border-color: var(--blue); }
  .options label:has(:focus-visible) { outline: 2px solid var(--cyan); outline-offset: -2px; }
  .options input { flex: none; width: 18px; height: 18px; margin: 0; accent-color: var(--blue); outline: none; }
  .options span { min-width: 0; overflow-wrap: anywhere; }
  .options small { display: block; color: var(--muted); font-size: 12.5px; font-weight: 600; }

  ol { display: grid; gap: 6px; margin: 0; padding-left: 22px; line-height: 1.5; }
  summary { width: fit-content; padding: 8px 0; border-radius: var(--r-1); color: var(--soft); font-size: 14px; font-weight: 700; cursor: pointer; }
  summary:hover { color: var(--text-strong); }
  details ol { margin-block: 6px 10px; }
  @media (prefers-reduced-motion: reduce) {
    form, .problem, .wait, .spin { animation: none; }
  }
</style>
