<!--
  «¿Qué quieres que haga?» (#1605): lo primero de «Nuevo agente». La persona lo cuenta en una frase, su IA
  auxiliar propone un agente entero y aquí se lee, se retoca, se ajusta con otra frase y se crea. Los
  permisos van aparte y sin marcar: ni la IA ni el daemon los conceden.

  Lo que se está pidiendo vive en bot-draft-session.svelte.ts, así que salir y volver no lo pierde. Todo lo
  que escribe la IA se pinta como texto, dentro de campos o interpolado; nunca como HTML ni Markdown.
-->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { isRunning, reducedMotion } from './anim';
  import { api } from './api';
  import { cleanName, MAX_NAME, nameIdeas, nameProblem } from './bot-name';
  import { cannotPropose, costNote, draftChanges, EXAMPLES, failureText, MAX_PHRASE, nearestTemplates, permissionInfo, visibleNeeds } from './bot-draft';
  import type { BotDraftSession, DraftWork } from './bot-draft-session.svelte';
  import { outsideText } from './bot-design';
  import { hasHidden } from './hidden-text';
  import { nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import { normalizeShape } from './mascot';
  import { surprise, type EditedLook } from './mascotEdit';
  import { store } from './store.svelte';
  import { templates } from './templates.svelte';
  import type { BotTemplate, SkillInfo, UtilityModel } from './types';
  import WordDiff from './WordDiff.svelte';

  interface Props {
    /** Lo que se está pidiendo, o la propuesta que llega del chat con otro agente (#1771). */
    session: BotDraftSession;
    /** Aspecto de partida, antes de saber nada. */
    blank: EditedLook;
    /** Por qué no se pudo crear. */
    error: string | null;
    /** Se está creando. */
    saving: boolean;
    onCreate: () => void;
    /** Pasar la propuesta al formulario completo. */
    onDetails: () => void;
    onTemplate: (template: BotTemplate) => void;
  }
  let { session, blank, error, saving, onCreate, onDetails, onTemplate }: Props = $props();

  const design = $derived(session.design);
  const designer = $derived(store.botById(design?.bot_id));
  const designerName = $derived(designer ? nameOf(designer) : 'otro agente');
  const proposal = $derived(session.proposal);
  const working = $derived(session.working);
  const phraseLength = $derived([...session.phrase.trim()].length);

  // ── Qué IA lo propone: se dice antes de gastar nada ──
  let auxiliary = $state.raw<UtilityModel | null>();
  let asking = 0;
  async function readAuxiliary() {
    const turn = ++asking;
    const models = await api.getUtilityModels().catch(() => null);
    if (turn === asking) auxiliary = models?.models.find((model) => model.usage === 'general') ?? null;
  }
  $effect(() => {
    if (store.connected) untrack(() => void readAuxiliary());
  });
  const engine = $derived(auxiliary?.effective ?? undefined);
  const engines = $derived(store.engines?.engines ?? []);
  const canAsk = $derived(store.connected && !working && !saving && auxiliary !== undefined);

  let skills = $state.raw<SkillInfo[]>([]);
  $effect(() => {
    if (proposal?.draft.skills.length) untrack(() => void api.listSkills().then((list) => (skills = list), () => {}));
  });

  let field = $state<HTMLTextAreaElement>();
  let changeField = $state<HTMLInputElement>();
  let cancelButton = $state<HTMLButtonElement>();
  let nameField = $state<HTMLInputElement>();
  let heading = $state<HTMLElement>();
  let changesView = $state<HTMLElement>();
  let failureView = $state<HTMLElement>();
  let nameError = $state('');
  let said = $state('');

  // Pedir y cancelar comparten sitio: el segundo golpe de un doble clic o de un doble Intro no hace lo contrario.
  let switchedAt = -Infinity;
  const switched = () => { switchedAt = performance.now(); };
  const hasty = () => performance.now() - switchedAt < 500;

  async function ask(work: DraftWork) {
    if (hasty() || !canAsk || (work === 'first' ? !phraseLength || phraseLength > MAX_PHRASE : !proposal)) return;
    if (work === 'change' && !session.change.trim()) return changeField?.focus();
    nameError = '';
    said = work === 'change' ? 'Aplicando el cambio…' : 'Preparando una propuesta…';
    // Vacío: si hay una IA elegida que no se ha podido enseñar, el daemon no la llama.
    const answer = session.ask(work, engine ?? '');
    switched();
    await tick();
    cancelButton?.focus();
    const ready = await answer;
    if (session.working) return;
    switched();
    await tick();
    if (ready) {
      said = work === 'change' ? 'Propuesta cambiada.' : `Propuesta lista: ${proposal?.draft.name}.`;
      const view = work === 'change' ? changesView ?? heading : heading;
      view?.focus();
      rejoice();
    } else if (session.failure && session.failure.reason !== 'cancelled') {
      said = '';
      failureView?.focus();
      void readAuxiliary();
    }
  }

  async function cancel() {
    if (hasty()) return;
    switched();
    const first = working === 'first';
    session.cancel();
    said = 'Cancelado.';
    await tick();
    (first ? field : changeField ?? heading)?.focus();
  }

  async function example(text: string) {
    session.phrase = text;
    await tick();
    field?.focus();
  }

  async function startOver() {
    session.drop();
    said = '';
    nameError = '';
    await tick();
    field?.focus();
  }

  // ── La mascota: escucha mientras se escribe, se prueba caras mientras piensa y celebra al llegar ──
  let trying = $state.raw<EditedLook>(untrack(() => blank));
  let joy = $state(false);
  let joyTimer: ReturnType<typeof setTimeout> | undefined;
  function rejoice() {
    clearTimeout(joyTimer);
    joy = true;
    joyTimer = setTimeout(() => (joy = false), 1600);
  }
  $effect(() => () => clearTimeout(joyTimer));
  $effect(() => {
    if (!working || working === 'change') return;
    let tries = 0;
    // Solo vive mientras espera. Empieza en un trazo y va cogiendo cuerpo.
    const timer = setInterval(() => {
      if (!isRunning() || reducedMotion?.matches) return;
      tries += 1;
      trying = { ...surprise(trying), material: tries < 4 ? 'trazo' : 'mixto' };
    }, 900);
    return () => {
      clearInterval(timer);
      trying = blank;
    };
  });
  const forming = $derived(!!working && working !== 'change');
  const shown = $derived(forming ? (trying === blank ? { ...blank, material: 'trazo' as const } : trying) : proposal?.look ?? blank);
  const mood = $derived(working ? 'thinking' : joy ? 'celebrating' : !proposal && session.phrase.trim() ? 'listening' : 'idle');

  /** Un gesto al cambiar de cara. */
  function reshape(node: HTMLElement, look: EditedLook) {
    let last = look;
    return {
      update(next: EditedLook) {
        if (next === last) return;
        last = next;
        if (reducedMotion?.matches || !isRunning()) return;
        node.animate?.([{ transform: 'scale(0.9)' }, { transform: 'scale(1.05)', offset: 0.6 }, { transform: 'none' }], { duration: 320, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)' });
      },
    };
  }

  // ── La propuesta ──
  const engineName = (id: string) => {
    const of = (key: string | undefined) => engines.find((entry) => entry.id === key)?.display_name ?? key;
    return id === 'default' ? `La predeterminada${store.engines ? ` (${of(store.engines.default_engine)})` : ''}` : of(id) ?? id;
  };
  const engineIds = $derived([...new Set(['default', ...engines.filter((entry) => entry.available).map((entry) => entry.id), ...(proposal ? [proposal.draft.engine] : [])])]);
  const permissionName = (id: string) => permissionInfo(id, store.plugins)?.label ?? id;
  /** Lo que esta app no sabe explicar no se ofrece. */
  const needs = $derived(proposal ? visibleNeeds(proposal.draft, store.plugins) : []);
  const missing = $derived(needs.filter((need) => !session.granted.includes(need.capability)).length);
  const changes = $derived.by(() => {
    const previous = session.previous;
    const now = proposal && session.current();
    return previous?.work === 'change' && now
      ? draftChanges(previous.proposal.draft, now, { engine: engineName, permission: permissionName }) : [];
  });
  const rows = (text: string) => Math.min(14, Math.max(2, text.trimEnd().split('\n').reduce((sum, line) => sum + Math.ceil((line.length + 1) / 62), 0)));

  function problem(name: string) {
    return nameProblem(name, store.bots) || (hasHidden(name) ? 'El nombre lleva caracteres que no se ven. Escríbelo de nuevo.' : '');
  }

  function surpriseMe() {
    if (!proposal) return;
    proposal.look = surprise(proposal.look);
    proposal.draft.name = nameIdeas(1, [...store.bots.map((bot) => bot.name), proposal.draft.name])[0] ?? proposal.draft.name;
    nameError = '';
  }

  // El agente puede aparecer en el equipo antes de que llegue la respuesta, o sin ella.
  const created = $derived(!!design?.created_bot_id);
  $effect(() => {
    void store.bots.length;
    if (store.connected) untrack(() => void session.designCreated().catch(() => {}));
  });

  let checking = false;
  async function create() {
    if (hasty() || !proposal || working || saving || checking || !store.connected) return;
    nameError = '';
    const invalid = problem(proposal.draft.name);
    if (invalid) {
      // Si ya se creó con esta propuesta, el nombre repetido es el suyo: se recupera, no se corrige.
      checking = true;
      const recovered = await session.designCreated().catch(() => false);
      checking = false;
      if (!recovered) {
        nameError = invalid;
        await tick();
        nameField?.focus();
        return;
      }
      if (saving) return;
    }
    proposal.draft.name = cleanName(proposal.draft.name);
    onCreate();
  }

  const failure = $derived(session.failure && { ...failureText(session.failure.reason, session.failure.detail), detail: session.failure.detail });
  const nearest = $derived(failure && !proposal ? nearestTemplates(session.phrase, templates.list) : []);
</script>

{#snippet spending()}
  {#if !store.connected}
    Sin conexión con omaBOT. Lo que escribas no se pierde.
  {:else if auxiliary === undefined}
    Mirando qué IA tienes elegida…
  {:else if engine}
    {#if cannotPropose(engine)}
      <span class="warn">Tu modelo auxiliar es Codex (app-server), que no sirve para esto porque puede leer ficheros.</span>
      <button type="button" class="link" onclick={() => (store.view = { kind: 'aux-models' })}>Elegir otro</button>
    {:else}{costNote(engine, engines, !!proposal)}{/if}
    {#if auxiliary?.warning}<span class="warn">{auxiliary.warning}</span>{/if}
  {:else}
    Para proponértelo hace falta que elijas un modelo auxiliar.
    <button type="button" class="link" onclick={() => (store.view = { kind: 'aux-models' })}>Elegir uno</button>
  {/if}
{/snippet}

{#snippet failed()}
  {#if failure}
    <div class="failure" role="alert" tabindex="-1" bind:this={failureView}>
      <strong>{failure.title}</strong>
      <p>{failure.text} {proposal ? 'Tu propuesta sigue como estaba.' : 'Tu frase sigue aquí.'}</p>
      {#if failure.detail}<p class="detail">{failure.detail}</p>{/if}
      {#if failure.models}
        <button type="button" class="btn" onclick={() => (store.view = { kind: 'aux-models' })}>Ver modelos auxiliares</button>
      {/if}
    </div>
  {/if}
{/snippet}

<span class="sr-only" role="status">{said}</span>

{#if !proposal}
  <form class="ask" onsubmit={(event) => { event.preventDefault(); void ask('first'); }}>
    <div class="stage" style:--c={shown.color}>
      <div use:reshape={shown}><Mascot {...shown} state={mood} size={132} pad={10} /></div>
    </div>
    <div class="words">
      <label for="bot-phrase">¿Qué quieres que haga?</label>
      <textarea id="bot-phrase" class="textarea" rows="2" bind:this={field} bind:value={session.phrase} readonly={!!working}
        placeholder="Cuéntamelo como se lo dirías a una persona" aria-describedby="bot-phrase-note"
        aria-invalid={phraseLength > MAX_PHRASE ? 'true' : undefined}
        onkeydown={(event) => { if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) { event.preventDefault(); if (!event.repeat) void ask('first'); } }}></textarea>
      <!-- Mientras espera se esconden sin mover lo de abajo. -->
      <div class="examples" class:away={working} role="group" aria-label="Ejemplos">
        {#each EXAMPLES as text (text)}
          <button type="button" aria-pressed={session.phrase === text} onclick={() => example(text)}>{text}</button>
        {/each}
      </div>
      <div class="go">
        <p id="bot-phrase-note" class="note">
          {#if working}Pensando cómo sería. Aún no se crea nada.
          {:else if phraseLength > MAX_PHRASE}<span class="warn">Son {phraseLength} caracteres y caben {MAX_PHRASE}. Resúmelo un poco.</span>
          {:else}{@render spending()}{/if}
        </p>
        {#if working}
          <button type="button" class="btn" bind:this={cancelButton} onkeydown={(event) => { if (event.repeat) event.preventDefault(); }} onclick={cancel}>Cancelar</button>
        {:else}
          <button type="submit" class="btn primary" disabled={!canAsk || !phraseLength || phraseLength > MAX_PHRASE}>Proponme un agente</button>
        {/if}
      </div>
    </div>
  </form>
  {@render failed()}
  {#if nearest.length}
    <section class="near" aria-labelledby="near-title">
      <h2 id="near-title">Estas plantillas se parecen a lo que pides</h2>
      <div>
        {#each nearest as template (template.id)}
          <button type="button" onclick={() => onTemplate(template)}>
            <Mascot {...normalizeShape(template.mascot)} color={template.mascot.color} size={48} pad={2} still />
            <span><strong>{template.name}</strong><small>{template.blurb}</small></span>
          </button>
        {/each}
      </div>
    </section>
  {/if}
{:else}
  <div class="asked">
    {#if design}
      <p>{designerName} <span>te propone este agente</span></p>
      {#if designer}<button type="button" class="btn quiet" disabled={saving} onclick={() => void store.openBot(designer)}>Volver al chat</button>{/if}
    {:else}
      <p><span>Me has pedido</span> «{session.phrase.trim()}»</p>
      <button type="button" class="btn quiet" disabled={saving} onclick={startOver}>Empezar de nuevo</button>
    {/if}
  </div>
  <form class="proposal" onsubmit={(event) => { event.preventDefault(); create(); }} aria-busy={!!working}>
    <aside>
      <div class="stage" style:--c={shown.color}>
        <div use:reshape={shown}><Mascot {...shown} state={mood} size={200} pad={14} /></div>
      </div>
      <fieldset disabled={!!working || saving}>
        <label class="sr-only" for="bot-draft-name">Nombre</label>
        <input id="bot-draft-name" class="name" bind:this={nameField} bind:value={proposal.draft.name} oninput={() => (nameError = '')} maxlength={MAX_NAME}
          autocomplete="off" spellcheck="false" aria-invalid={nameError ? 'true' : undefined} aria-describedby={nameError ? 'bot-draft-name-error' : undefined} />
        {#if nameError}<p id="bot-draft-name-error" class="warn" role="alert">{nameError}</p>{/if}
        <button type="button" class="btn quiet" onclick={surpriseMe}>Sorpréndeme</button>
      </fieldset>
    </aside>

    <div class="sheet">
      <h2 class="lead" tabindex="-1" bind:this={heading}>{created && !saving ? 'Ya lo has creado con esta propuesta.' : 'Así sería. Cambia lo que quieras antes de crearlo.'}</h2>
      {#if design?.outside?.length}
        <div class="failure" role="note">
          <strong>Léelo con calma antes de crearlo</strong>
          <p>Durante esa conversación, {designerName} había leído {outsideText(design.outside)}. Comprueba que la ficha dice lo que tú has pedido.</p>
        </div>
      {/if}
      {#if changes.length}
        <section class="changes" aria-label="Qué ha cambiado" tabindex="-1" bind:this={changesView}>
          <h3>Qué ha cambiado</h3>
          <dl>
            {#each changes as change (change.label)}
              <div>
                <dt>{change.label}</dt>
                <dd><WordDiff before={change.before} after={change.after} side="before" /></dd>
                <dd><WordDiff before={change.before} after={change.after} side="after" /></dd>
              </div>
            {/each}
          </dl>
        </section>
      {/if}
      {#if session.previous}
        <button type="button" class="btn back" disabled={!!working || saving} onclick={() => { session.undo(); said = 'Has vuelto a la propuesta anterior.'; heading?.focus(); }}>Volver a la propuesta anterior</button>
      {/if}
      {#if proposal.discarded}
        <p class="note">He quitado {proposal.discarded === 1 ? 'una cosa' : `${proposal.discarded} cosas`} que {design ? designerName : 'la IA'} proponía y no {proposal.discarded === 1 ? 'existe' : 'existen'} en tu omaBOT.</p>
      {/if}

      <fieldset class="parts" disabled={!!working || saving}>
        <label class="part">
          <span>Cómo es</span>
          <textarea class="textarea" rows={rows(proposal.draft.soul)} bind:value={proposal.draft.soul}></textarea>
        </label>
        <label class="part">
          <span>Qué hará</span>
          <textarea class="textarea" rows={rows(proposal.draft.instructions)} bind:value={proposal.draft.instructions}></textarea>
        </label>
        <label class="part">
          <span>Con qué IA piensa</span>
          <select class="select" bind:value={proposal.draft.engine}>
            {#each engineIds as id (id)}<option value={id}>{engineName(id)}</option>{/each}
          </select>
        </label>
        {#if proposal.draft.skills.length}
          <div class="part" role="group" aria-labelledby="draft-skills">
            <span id="draft-skills">Habilidades</span>
            <ul class="skills">
              {#each proposal.draft.skills as skill (skill)}
                <li>
                  <span><strong>{skill}</strong><small>{skills.find((item) => item.name === skill)?.description ?? ''}</small></span>
                  <button type="button" class="btn quiet" aria-label={`Quitar la habilidad ${skill}`} onclick={() => { proposal.draft.skills = proposal.draft.skills.filter((item) => item !== skill); }}>Quitar</button>
                </li>
              {/each}
            </ul>
            {#if !session.granted.includes('skills')}<p class="note">Se activarán si marcas abajo «Usar habilidades».</p>{/if}
          </div>
        {/if}
      </fieldset>

      <fieldset class="needs" disabled={!!working || saving}>
        <legend>Para esto necesitará…</legend>
        {#if needs.length}
          <p class="note">No tiene ningún permiso hasta que lo marques tú. Podrás cambiarlo cuando quieras.</p>
          {#each needs as need (need.capability)}
            <label class="need">
              <input type="checkbox" checked={session.granted.includes(need.capability)} onchange={() => session.toggle(need.capability)} />
              <span>
                <strong>{need.info.label}{#if need.info.sensitive}<em>Acceso delicado</em>{/if}</strong>
                <span class="why">{need.reason}</span>
                <small>{need.info.allows}</small>
              </span>
            </label>
          {/each}
        {:else}
          <p class="note">Ningún permiso: le basta con hablar contigo.</p>
        {/if}
      </fieldset>

      {#if design}
        <section class="tests" aria-labelledby="draft-tests">
          <h3 id="draft-tests">Cuando exista, pruébalo así</h3>
          <ol>
            {#each design.tests as test, i (i)}
              <li><strong>«{test.ask}»</strong><span>{test.expect}</span></li>
            {/each}
          </ol>
        </section>
        <p class="note">¿Cambiarías algo más de fondo? Díselo a {designerName} en su chat y te preparará otra ficha, que sustituye a esta.</p>
      {:else}
      <div class="tune">
        <label for="bot-change">¿Cambiarías algo?</label>
        <div class="row">
          <input id="bot-change" class="input" bind:this={changeField} bind:value={session.change} maxlength={MAX_PHRASE} readonly={!!working} disabled={saving}
            placeholder="Más serio, que escriba en catalán…" aria-describedby="bot-change-note"
            onkeydown={(event) => { if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); if (!event.repeat) void ask('change'); } }} />
          {#if working}
            <button type="button" class="btn" bind:this={cancelButton} onkeydown={(event) => { if (event.repeat) event.preventDefault(); }} onclick={cancel}>Cancelar</button>
          {:else}
            <button type="button" class="btn" disabled={!canAsk || !session.change.trim()} onclick={() => ask('change')}>Cambiarlo</button>
            <button type="button" class="btn quiet" disabled={!canAsk} onclick={() => ask('another')}>Proponme otro</button>
          {/if}
        </div>
        <p id="bot-change-note" class="note">{#if working}Pensando… Lo que ves no cambia hasta que termine.{:else}{@render spending()}{/if}</p>
        {@render failed()}
      </div>
      {/if}

      <div class="bar">
        {#if error}<p class="problem" role="alert">{error}</p>{/if}
        <div class="acts">
          <span class="note">{created && !saving ? 'Lo que cambies ahora aquí no se guarda: hazlo en su ficha.' : missing && needs.length ? `Se creará sin ${missing === 1 ? 'el permiso' : `los ${missing} permisos`} que no has marcado.` : ''}</span>
          {#if !created || saving}<button type="button" class="btn" disabled={!!working || saving} onclick={onDetails}>Ajustar en detalle</button>{/if}
          <button type="submit" class="btn primary" disabled={!!working || saving || !store.connected} aria-busy={saving}>{saving ? 'Creando…' : created ? 'Abrir su chat' : 'Crear agente'}</button>
        </div>
      </div>
    </div>
  </form>
{/if}

<style>
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  h2, h3, p, dl, dd, ul { margin: 0; }
  ul { padding: 0; list-style: none; }
  fieldset { min-width: 0; margin: 0; padding: 0; border: 0; }
  :is(h2, section, .failure):focus { outline: none; }
  .note { color: var(--muted); font-size: 13px; line-height: 1.5; }
  .warn { color: var(--yellow); font-size: 13.5px; }
  .link { min-height: 32px; padding: 0 2px; border: 0; background: none; color: var(--blue); font: inherit; font-weight: 800; cursor: pointer; }
  .stage { justify-self: center; border-radius: 50%; background: radial-gradient(closest-side, color-mix(in srgb, var(--c) 20%, transparent), transparent); }

  .ask { display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: 12px 24px; padding-block: 8px 4px; }
  .words { display: grid; gap: 12px; min-width: 0; }
  .words > label { color: var(--text-strong); font-family: var(--heading); font-size: 26px; font-weight: 800; letter-spacing: -0.01em; }
  .words textarea { min-height: 76px; font-size: 16.5px; field-sizing: content; max-height: 240px; }
  .examples { display: flex; flex-wrap: wrap; gap: 8px; }
  .examples.away { visibility: hidden; }
  .examples button { min-height: 34px; padding: 6px 13px; border: 1px solid var(--line); border-radius: 17px; background: transparent; color: var(--soft); font-size: 13.5px; text-align: start; cursor: pointer;
    transition: transform var(--t-2) var(--ease-spring), border-color var(--t-1), color var(--t-1); }
  .examples button:is(:hover, [aria-pressed='true']) { border-color: var(--control-line); color: var(--text-strong); }
  .examples button:active { transform: scale(0.97); }
  .go { display: flex; align-items: center; justify-content: space-between; gap: 10px 20px; }
  .go .note { max-width: 60ch; }

  .failure { display: grid; justify-items: start; gap: 6px; padding: 14px 18px; border-radius: var(--r-3); background: var(--warning-wash); line-height: 1.5; overflow-wrap: anywhere; }
  .failure strong { color: var(--text-strong); }
  .failure .detail { color: var(--soft); font-size: 13.5px; }
  .near { display: grid; gap: 10px; }
  .near h2 { color: var(--text-strong); font-size: 17px; }
  .near > div { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 230px), 1fr)); gap: 10px; }
  .near button { display: flex; align-items: center; gap: 10px; padding: 10px 14px 10px 8px; border: 1px solid var(--line); border-radius: var(--r-3); background: var(--surface); color: var(--text); text-align: start; cursor: pointer; transition: border-color var(--t-1), transform var(--t-2) var(--ease-spring); }
  .near button:hover { border-color: var(--control-line); }
  .near button:active { transform: scale(0.98); }
  .near strong, .near small { display: block; }
  .near small { color: var(--muted); font-size: 12.5px; }

  .tests { display: grid; gap: 10px; }
  .tests h3 { color: var(--text-strong); font-size: 15px; }
  .tests ol { display: grid; gap: 10px; margin: 0; padding-inline-start: 22px; }
  .tests li { line-height: 1.5; overflow-wrap: anywhere; }
  .tests :is(strong, span) { display: block; }
  .tests strong { color: var(--text-strong); }
  .tests span { color: var(--muted); font-size: 13.5px; }

  .asked { display: flex; align-items: center; justify-content: space-between; gap: 8px 16px; }
  .asked p { min-width: 0; color: var(--text-strong); font-size: 15.5px; line-height: 1.5; overflow-wrap: anywhere; }
  .asked span { color: var(--muted); }
  .proposal { display: grid; grid-template-columns: minmax(220px, 280px) minmax(0, 1fr); align-items: start; gap: 28px; }
  aside { position: sticky; top: 0; display: grid; justify-items: center; animation: pop-in var(--t-4) var(--ease-spring) backwards; }
  aside fieldset { display: grid; justify-items: center; gap: 6px; width: 100%; text-align: center; }
  .name { width: 100%; padding: 4px 8px; border: 2px solid transparent; border-radius: var(--r-2); background: transparent; color: var(--text-strong); font-family: var(--heading); font-size: 26px; font-weight: 900; text-align: center; transition: border-color var(--t-1), background-color var(--t-1); }
  .name:hover { border-color: var(--line); }
  .name:focus { border-color: var(--cyan); background: var(--bg-dark); outline: none; }
  .sheet { display: grid; gap: 22px; min-width: 0; }
  .sheet > * { animation: rise-in var(--t-3) var(--ease-out) backwards; }
  .sheet > :nth-child(2) { animation-delay: 50ms; }
  .sheet > :nth-child(3) { animation-delay: 100ms; }
  .sheet > :nth-child(n + 4) { animation-delay: 150ms; }
  .lead { color: var(--text-strong); font-size: 17px; }
  .parts { display: grid; gap: 18px; transition: opacity var(--t-2); }
  :is(.parts, .needs):disabled { opacity: 0.6; }
  .part { display: grid; gap: 6px; min-width: 0; }
  .part > span:first-child, .tune > label { color: var(--soft); font-size: 13.5px; font-weight: 800; }
  .part textarea { min-height: 0; field-sizing: content; }
  .skills { display: grid; gap: 2px; }
  .skills li { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-height: 40px; }
  .skills small { display: block; color: var(--muted); font-size: 13px; }

  .needs { display: grid; gap: 4px; padding: 16px 18px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--lift-1), var(--edge); }
  .needs legend { padding: 0; float: inline-start; width: 100%; color: var(--text-strong); font-size: 17px; font-weight: 800; }
  .need { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 12px; margin-inline: -8px; padding: 10px 8px; border-radius: var(--r-2); cursor: pointer; transition: background-color var(--t-1); }
  .need:hover { background: var(--neutral-wash); }
  .need input { width: 20px; height: 20px; margin: 2px 0 0; accent-color: var(--blue); }
  .need strong { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 10px; color: var(--text-strong); }
  .need em { color: var(--yellow); font-size: 12.5px; font-style: normal; font-weight: 700; }
  .need .why { display: block; line-height: 1.45; overflow-wrap: anywhere; }
  .need small { color: var(--muted); font-size: 13px; }

  .tune { display: grid; gap: 8px; }
  .tune .row { display: flex; gap: 8px; }
  .tune .input { flex: 1; min-width: 0; }
  .changes { display: grid; gap: 10px; padding: 14px 18px; border-radius: var(--r-3); background: var(--success-wash); }
  .changes h3 { color: var(--text-strong); font-size: 15px; }
  .changes dl { display: grid; gap: 12px; }
  .changes dt { color: var(--soft); font-size: 13px; font-weight: 800; }
  .changes dd { line-height: 1.5; white-space: pre-line; overflow-wrap: anywhere; }
  .changes dd + dd { margin-top: 3px; }
  .back { justify-self: start; }
  .bar { position: sticky; bottom: 0; z-index: 2; display: grid; gap: 8px; padding: 12px 0 14px; background: linear-gradient(transparent, var(--bg) 14px); }
  .problem { padding: 10px 14px; border-radius: var(--r-2); background: var(--error-bg); color: var(--error-text); }
  .acts { display: flex; align-items: center; gap: 10px; }
  .acts .note { flex: 1; }

  @container agent-editor (max-width: 780px) {
    .proposal { grid-template-columns: minmax(0, 1fr); gap: 14px; }
    aside { position: static; }
    aside .stage :global(.mascot) { width: 148px !important; height: 148px !important; }
    aside .stage :global(svg) { width: 124px; height: 124px; }
  }
  @container agent-editor (max-width: 560px) {
    .ask { grid-template-columns: minmax(0, 1fr); }
    .ask .stage { justify-self: start; margin: -8px 0 -6px -8px; }
    .words > label { font-size: 23px; }
    .go, .asked { flex-wrap: wrap; }
    .go .btn { flex: 1 1 100%; }
    .asked .btn { margin-inline-start: -14px; }
    .tune .row, .acts { flex-wrap: wrap; }
    .tune .input, .acts .note { flex: 1 1 100%; }
    .tune .btn, .acts .btn { flex: 1; }
  }
  @media (prefers-reduced-motion: reduce) {
    aside, .sheet > * { animation: none; }
  }
</style>
