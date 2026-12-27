<!--
  Ajustes → Traer un agente (#1604): de OpenClaw o de Hermes a un bot nuevo de omaBOT.
  Hasta que se pulsa «Mirar qué trae» solo se comprueba si la carpeta existe. Después se enseña todo antes
  de crear nada. Los textos vienen de fuera: se pintan siempre como texto, nunca como formato.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    AGENT_IMPORT_CAPABILITY, agentImport, askAgain, KIND_NAMES, LIMITS, makeDraft, memoryBytes, outline, problems, remarks, speaksOfOldApp,
    stillBlocked, summary, toRequest, type AgentFolder, type CreatedAgent, type Draft, type NotePiece, type Piece, type Place, type UndoneAgent,
  } from './agent-import';
  import { lookFor, nameOf } from './look';
  import Mascot from './Mascot.svelte';
  import SectionHead from './SectionHead.svelte';
  import SeenText from './SeenText.svelte';
  import { store } from './store.svelte';

  type Step = 'place' | 'reading' | 'pick' | 'review' | 'creating' | 'done';

  const host = agentImport.host();
  const offered = $derived(store.connection.capabilities?.includes(AGENT_IMPORT_CAPABILITY) ?? false);
  const names = $derived(store.bots.map((bot) => nameOf(bot)));

  let step = $state<Step>('place');
  let places = $state<Place[]>([]);
  let typed = $state('');
  let error = $state('');
  let folder = $state<AgentFolder>();
  let selectedPath = '';
  let index = $state(0);
  let draft = $state<Draft>();
  let tried = $state(false);
  let made = $state<CreatedAgent>();
  let undone = $state<UndoneAgent>();
  let armed = $state('');
  let undoing = $state(false);

  let root: HTMLElement;
  let alive = true;
  /** Una lectura cancelada puede contestar después: ya no cuenta. */
  let turn = 0;
  /** Lo corregido de cada agente de la carpeta, para volver a él sin perderlo. */
  let drafts: Record<number, Draft> = {};

  const agent = $derived(folder?.agents[index]);
  /** Las veces que ya se trajo y el bot sigue; los restos no cuentan. */
  const live = $derived(agent?.earlier.filter((old) => old.bot_id) ?? []);
  const request = $derived(draft && toRequest(draft));
  const wrong = $derived(draft && agent ? problems(draft, names, live.length) : []);
  const used = $derived(draft ? memoryBytes(draft.notes) : 0);
  const fullness = $derived(Math.min(100, Math.round((used / LIMITS.memory) * 100)));
  const bot = $derived(made && store.bots.find((other) => other.id === made?.bot_id));
  const lasting = $derived(draft?.notes.filter((note) => !note.diary) ?? []);
  const diary = $derived(draft?.notes.filter((note) => note.diary) ?? []);

  onMount(() => {
    if (host === 'linux') void agentImport.detect().then((found) => { if (alive) places = found; }, () => {});
    return () => {
      alive = false;
      if (step === 'reading' || folder) void agentImport.cancel().catch(() => {});
    };
  });

  async function show(next: Step, focus: string) {
    step = next;
    await tick();
    root?.querySelector<HTMLElement>(focus)?.focus({ preventScroll: true });
    root?.closest('.pane, .page')?.scrollTo?.({ top: 0 });
    root?.scrollIntoView?.({ block: 'start' });
  }

  async function read(path: string) {
    const mine = ++turn;
    error = '';
    undone = undefined;
    void show('reading', '[data-title]');
    try {
      const found = await agentImport.read(path);
      if (!alive || mine !== turn) return;
      folder = found;
      selectedPath = path;
      drafts = {};
      if (found.agents.length === 1) choose(0);
      else void show('pick', '[data-title]');
    } catch (e) {
      if (!alive || mine !== turn) return;
      error = String(e);
      void show('place', '[data-error]');
    }
  }

  function choose(next: number) {
    if (!folder) return;
    index = next;
    draft = drafts[next] ?? makeDraft(folder.agents[next], names);
    tried = false;
    error = '';
    armed = '';
    void show('review', '[data-title]');
  }

  /** A la lista, guardando lo corregido por si se vuelve a este agente. */
  function back() {
    if (draft) drafts[index] = draft;
    void show('pick', '[data-title]');
  }

  /** Olvida lo leído. No hay nada que borrar: no se ha guardado. */
  function forget() {
    turn += 1;
    drafts = {};
    if (step === 'reading' || folder) void agentImport.cancel().catch(() => {});
    folder = undefined;
    selectedPath = '';
    draft = undefined;
    made = undefined;
    error = '';
    void show('place', '[data-title]');
  }

  async function create() {
    tried = true;
    if (!draft || !request) return;
    if (wrong.length) {
      await tick();
      const field = root?.querySelector<HTMLElement>(`[data-field="${wrong[0].field}"]`);
      field?.scrollIntoView({ block: 'center' });
      field?.focus({ preventScroll: true });
      return;
    }
    error = '';
    void show('creating', '[data-title]');
    try {
      const result = await agentImport.create($state.snapshot(request));
      if (!alive) return;
      if (result.state === 'doubtful') {
        askAgain(draft, result.pieces);
        error = 'Todavía no se ha creado. Hay textos que podrían llevar una clave: los hemos desmarcado. Míralos y marca los que quieras traer.';
        void show('review', '[data-error]');
        return;
      }
      made = result;
      armed = '';
      void show('done', '[data-title]');
    } catch (e) {
      if (!alive) return;
      error = String(e);
      void show('review', '[data-error]');
    }
  }

  async function undo(importId: string) {
    if (armed !== importId) { armed = importId; return; }
    undoing = true;
    error = '';
    try {
      const result = await agentImport.undo(importId);
      if (!alive) return;
      forget();
      undone = result;
    } catch (e) {
      if (alive) error = String(e);
    } finally {
      undoing = false;
      armed = '';
    }
  }

  /** Alto de una nota donde el motor no lo ajusta solo. */
  const rowsFor = (text: string) => Math.min(10, text.split('\n').reduce((sum, line) => sum + Math.max(1, Math.ceil(line.length / 78)), 0));

  function mark(notes: NotePiece[], take: boolean) {
    for (const note of notes) note.take = take && !stillBlocked(note) && !note.doubt;
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.isComposing || step !== 'reading') return;
    event.preventDefault();
    event.stopPropagation();
    forget();
  }
</script>

{#snippet notices(part: Piece)}
  {#if part.doubt}<p class="flag doubt"><b>Sin marcar:</b> <SeenText text={part.doubt} />. Márcalo solo si no lo es, o si quieres traerlo igual.</p>{/if}
  {#each remarks(part.found, part.text) as line (line)}<p class="flag" class:stop={stillBlocked(part)}><SeenText text={line} /></p>{/each}
{/snippet}

{#snippet long(part: Piece, field: string, title: string, about: string, limit: number)}
  <section class="card block" aria-label={title}>
    <label class="tick big">
      <input type="checkbox" bind:checked={part.take} disabled={stillBlocked(part) || !part.text.trim()} data-field={field} />
      <span><strong>{title}</strong><small>{part.text.trim() ? about : 'No trae nada aquí.'}</small></span>
    </label>
    {@render notices(part)}
    {#if part.found.text.trim()}
      <p class="excerpt"><SeenText text={part.text.replace(/[#*`]/g, '').replace(/\s+/g, ' ').trim().slice(0, 400)} /></p>
      {#if field === 'instructions' && speaksOfOldApp(part.text)}<p class="flag">Están escritas para su aplicación anterior y nombran ficheros que aquí no hay. Funcionan, pero conviene quitar esas partes.</p>{/if}
      <details>
        <summary>Leer y corregir</summary>
        <textarea class="textarea" rows="12" bind:value={part.text} spellcheck="false" aria-label={`${title}: texto`}></textarea>
        {#if new TextEncoder().encode(part.text.trim()).length > limit}<p class="flag stop">Es más largo de lo que admite un bot ({limit / 1024} KB). Recórtalo.</p>{/if}
      </details>
    {/if}
  </section>
{/snippet}

{#snippet noteList(notes: NotePiece[] | Piece[], what: string)}
  <ul class="notes">
    {#each notes as note, i (i)}
      <li class:off={!note.take}>
        <input type="checkbox" bind:checked={note.take} disabled={stillBlocked(note) || !note.text.trim()} aria-label={`Traer ${what} ${i + 1}`} />
        <div>
          <textarea class="textarea line" bind:value={note.text} rows={rowsFor(note.text)} aria-label={`Texto de ${what} ${i + 1}`}></textarea>
          {@render notices(note)}
        </div>
      </li>
    {/each}
  </ul>
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<main class="page import" bind:this={root} {onkeydown}>
  <div class="page-inner">
  {#if step === 'place' || step === 'reading'}
    <header>
      <h1 tabindex="-1" data-title>{step === 'reading' ? 'Leyendo la carpeta…' : 'Traer un agente'}</h1>
      <p class="lede">¿Ya tienes un agente en OpenClaw o en Hermes? Tráelo aquí como un bot nuevo. Antes de crear nada verás qué trae y elegirás con qué te quedas.</p>
    </header>

    {#if undone}
      <div class="card told" role="status">
        <strong>{undone.removed.length ? `Deshecho. Ya no están: ${undone.removed.join(', ')}.` : 'No se ha quitado nada.'}</strong>
        {#each undone.kept as item (item.name)}<p>Se queda <b>{item.name}</b>. {item.reason}</p>{/each}
      </div>
    {/if}
    {#if error}<p class="problem" role="alert" tabindex="-1" data-error>{error}</p>{/if}

    {#if host !== 'linux'}
      <p class="card" data-away>Esto se hace desde la aplicación de omaBOT en el ordenador Linux donde está tu agente.</p>
    {:else if !store.connected}
      <p class="card" data-away>Sin conexión con omaBOT. Podrás traer un agente cuando se recupere.</p>
    {:else if !offered}
      <p class="card" data-away>El servicio de omaBOT en marcha todavía no sabe traer agentes. Actualiza omaBOT y vuelve a abrirlo.</p>
    {:else if step === 'reading'}
      <div class="card wait" role="status">
        <span class="spin" aria-hidden="true"></span>
        <p>Suele tardar un momento. Solo se lee: no se cambia nada.</p>
        <button type="button" class="btn" onclick={forget}>Cancelar</button>
      </div>
    {:else}
      <div class="places">
        {#each places as place (place.id)}
          <section class="card place" class:missing={!place.found} aria-label={KIND_NAMES[place.kind]}>
            <div><h2>{KIND_NAMES[place.kind]}</h2><span>Carpeta {place.id}</span></div>
            {#if place.found}
              <button type="button" class="btn primary" onclick={() => read('place:' + place.id)}>Mirar qué trae</button>
            {:else}<p>No está en su sitio habitual.</p>{/if}
          </section>
        {/each}
      </div>
      <form class="card other" onsubmit={(event) => { event.preventDefault(); if (typed.trim()) void read(typed); }}>
        <label class="field"><span>Está en otra carpeta</span>
          <input class="input" bind:value={typed} placeholder="~/copia/.openclaw" spellcheck="false" autocomplete="off" />
          <small>Vale la carpeta entera de la aplicación o la de un solo agente.</small>
        </label>
        <button class="btn" disabled={!typed.trim()}>Mirar qué trae</button>
      </form>
      <ul class="promises">
        <li>No se lee nada hasta que lo pides, y nada se envía a ninguna IA.</li>
        <li>Las claves, las sesiones y las conversaciones no se abren.</li>
        <li>Tu carpeta se queda como está. Aquí se crea una copia.</li>
      </ul>
    {/if}

  {:else if step === 'pick' && folder}
    <header>
      <h1 tabindex="-1" data-title>{folder.agents.length ? '¿A quién quieres traer?' : 'No hay nada que traer'}</h1>
      <p class="lede">{folder.agents.length ? `En ${KIND_NAMES[folder.kind]} hay ${folder.agents.length} agentes. Se traen de uno en uno.` : 'La carpeta es la correcta, pero dentro no hay ningún agente completo.'}</p>
    </header>
    {#each folder.remarks as line (line)}<p class="flag">{line}</p>{/each}
    <ul class="agents">
      {#each folder.agents as found, i (found.origin)}
        <li><button type="button" class="card person" onclick={() => choose(i)}>
          <strong><SeenText text={found.name} /></strong>
          <span>{outline(found)}</span>
          {#if found.earlier.some((old) => old.bot_id)}<em>Ya lo trajiste: {found.earlier.filter((old) => old.bot_id).map((old) => old.name).join(', ')}</em>{/if}
        </button></li>
      {/each}
    </ul>
    <div><button type="button" class="btn" onclick={forget}>Elegir otra carpeta</button></div>

  {:else if (step === 'review' || step === 'creating') && draft && agent && folder && request}
    <header>
      <h1 tabindex="-1" data-title>{step === 'creating' ? 'Creando el bot…' : 'Esto es lo que trae'}</h1>
      <p class="lede">Viene de {KIND_NAMES[folder.kind]}. Desmarca lo que no quieras y corrige lo que haga falta. Todavía no se ha creado nada.</p>
    </header>
    {#if error}<p class="problem" role="alert" tabindex="-1" data-error>{error}</p>{/if}
    {#if folder.agents.length === 1}{#each folder.remarks as line (line)}<p class="flag">{line}</p>{/each}{/if}

    <p class="flag">omaBOT quita lo que reconoce como una clave y deja sin marcar lo que podría serlo. Puede escapársele alguna: dale un repaso a los textos antes de crear el bot.</p>
    {#if agent.secret_at.length}
      <section class="card block" aria-label="Claves que se quedan fuera">
        <strong>{agent.secret_at.length === 1 ? 'Una clave se queda fuera' : `${agent.secret_at.length} claves se quedan fuera`}</strong>
        <p>{agent.secret_at.length === 1 ? 'Estaba en este sitio' : 'Estaban en estos sitios'} de su memoria. Aquí no se enseña lo que decía.</p>
        <ul class="places-left">{#each agent.secret_at as place, i (i)}<li><SeenText text={place} /></li>{/each}</ul>
      </section>
    {/if}

    <fieldset class="all" disabled={step === 'creating'}>
      {#each draft.protected as file (file.number)}
        <section class="card block">
          <strong>Fichero {file.number}</strong>
          {#if file.allowed}
            <p class="flag">Podría contener una clave. Se ha ocultado todo el contenido. Comprueba el original antes de incluirlo.</p>
            <label class="tick"><input type="checkbox" data-protected bind:checked={file.take} />Confirmo que quiero traer el fichero {file.number} completo</label>
          {:else}
            <p class="flag stop">No se puede incluir. Contiene una clave o no se pudo revisar entero.</p>
          {/if}
        </section>
      {/each}
      {#if agent.earlier.length}
        <section class="card block again">
          <strong>{live.length ? 'Ya trajiste este agente' : 'Quedan cosas de otra vez'}</strong>
          {#each agent.earlier as old (old.import_id)}
            <div class="row">
              {#if old.bot_id}<span>Es <b>{old.name}</b>, desde el {new Date(old.created_at_ms).toLocaleDateString('es', { day: 'numeric', month: 'long' })}.</span>
              {:else}<span>El bot ya no está, pero {old.leftovers.length === 1 ? 'sigue su habilidad' : 'siguen sus habilidades'} <b>{old.leftovers.join(', ')}</b>.</span>{/if}
              <button type="button" class="btn danger" class:armed={armed === old.import_id} disabled={undoing} onclick={() => undo(old.import_id)}>{armed === old.import_id ? 'Sí, quitar' : old.bot_id ? 'Deshacer' : 'Terminar de quitar'}</button></div>
          {/each}
          {#if live.length}<label class="tick"><input type="checkbox" bind:checked={draft.again} data-field="again" /><span>Quiero otra copia, con otro nombre</span></label>{/if}
          {#if live.length && tried && !draft.again}<p class="flag stop">Márcalo si quieres otra copia.</p>{/if}
        </section>
      {/if}

      <section class="card block">
        <label class="field"><span>Nombre</span>
          <input class="input" bind:value={draft.name} maxlength="60" data-field="name" autocomplete="off" />
        </label>
        {#each wrong.filter((item) => item.field === 'name') as item (item.text)}<p class="flag stop">{item.text}</p>{/each}
      </section>

      {@render long(draft.soul, 'soul', 'Personalidad', 'Cómo habla y cómo es.', LIMITS.soul)}
      {@render long(draft.instructions, 'instructions', 'Instrucciones', 'Qué hace y cómo trabaja.', LIMITS.instructions)}

      <section class="card block" aria-label="Memoria" tabindex="-1" data-field="notes">
        <SectionHead title="Memoria" hint={draft.notes.length ? 'Lo que tenía apuntado. Marca lo que quieras que siga recordando.' : 'No trae notas.'}>
          {#if draft.notes.length}<span class="count">{request.agent.notes.length} de {draft.notes.length}</span>{/if}
        </SectionHead>
        {#if agent.notes_warning}<p class="flag">Léelas antes de marcarlas. Juntas llaman la atención: {agent.notes_warning}.</p>{/if}
        {#if draft.notes.length}
          <div class="meter" class:over={used > LIMITS.memory} role="img" aria-label={`Memoria del bot al ${fullness} %`}><i style:transform={`scaleX(${fullness / 100})`}></i></div>
          {#if used > LIMITS.memory}<p class="flag stop">No caben todas en la memoria de un bot. Quita algunas.</p>{/if}
        {/if}
        {#each [{ list: lasting, title: 'De fondo', what: 'la nota' }, { list: diary, title: 'De su diario', what: 'la nota del diario' }] as group (group.title)}
          {#if group.list.length}
            <details open={group.list === lasting && group.list.length <= 8}>
              <summary>{group.title}: {group.list.length === 1 ? '1 nota' : `${group.list.length} notas`}</summary>
              <div class="pickers"><button type="button" class="btn quiet" onclick={() => mark(group.list, true)}>Marcar todas</button><button type="button" class="btn quiet" onclick={() => mark(group.list, false)}>Ninguna</button></div>
              {@render noteList(group.list, group.what)}
            </details>
          {/if}
        {/each}
      </section>

      {#if draft.about.length}
        <section class="card block" aria-label="Sobre ti" tabindex="-1" data-field="about">
          <SectionHead title="Lo que sabe de ti" hint="Queda como propuesta en «Sobre ti». Nada se apunta hasta que lo aceptes allí." />
          {@render noteList(draft.about, 'el dato')}
        </section>
      {/if}

      {#if draft.skills.length}
        <section class="card block" aria-label="Habilidades">
          <SectionHead title="Habilidades" hint="Entran apagadas. Las enciendes tú después, en la ficha del bot.">
            <span class="count">{request.skills.length} de {draft.skills.length}</span>
          </SectionHead>
          {#if agent.shared_skills}<p class="flag">{agent.shared_skills === 1 ? 'Una era común a todos tus agentes' : `${agent.shared_skills} eran comunes a todos tus agentes`}: solo aparecen con este, el primero.</p>{/if}
          <ul class="skills">
            {#each draft.skills as skill, i (i)}
              {@const closed = !!skill.found.refused || skill.found.same}
              <li class:off={!skill.take}>
                <label class="tick"><input type="checkbox" bind:checked={skill.take} disabled={closed} />
                  <span><strong><SeenText text={skill.found.name || 'Sin nombre'} /></strong><small><SeenText text={skill.found.description} /></small></span></label>
                {#if skill.found.doubt}<p class="flag doubt"><b>Sin marcar:</b> <SeenText text={skill.found.doubt} />. Márcala solo si no lo es, o si quieres traerla igual.</p>{/if}
                {#if skill.found.refused}<p class="flag stop">No se puede traer: <SeenText text={skill.found.refused} />.</p>
                {:else if skill.found.same}<p class="flag">Ya la tienes igual en omaBOT.</p>
                {:else if skill.found.warning}<p class="flag">Léela antes de traerla: {skill.found.warning}.</p>{/if}
                {#if skill.found.skipped && !skill.found.refused}<p class="flag">{skill.found.skipped === 1 ? 'Un fichero suyo no viene' : `${skill.found.skipped} ficheros suyos no vienen`}. Solo se traen textos, y ninguno que pueda guardar claves.</p>{/if}
                {#if !skill.found.refused}
                  <details><summary>Leerla{skill.found.source.files.length ? ` (y ${skill.found.source.files.length === 1 ? '1 fichero' : `${skill.found.source.files.length} ficheros`} de apoyo)` : ''}</summary>
                    <pre><SeenText text={skill.found.body} /></pre>
                    {#each skill.found.source.files as file (file.path)}<h4><SeenText text={file.path} /></h4><pre><SeenText text={file.text} /></pre>{/each}
                  </details>
                {/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <section class="card block quiet-card" aria-label="Lo que podía hacer">
        <SectionHead title="Lo que podía hacer" hint="Aquí empieza sin ningún permiso. Si quieres que lo haga, dáselo tú después." />
        <dl>{#each agent.could as item (item.what)}<div><dt>{item.what}</dt><dd>{item.place}</dd></div>{/each}</dl>
      </section>

      {#if agent.left.length}
        <section class="card block quiet-card" aria-label="Se queda fuera">
          <SectionHead title="Se queda fuera" />
          <dl>{#each agent.left as item, i (i)}<div><dt>{item.what}</dt><dd>{item.why}</dd></div>{/each}</dl>
        </section>
      {/if}
    </fieldset>

    <footer>
      <p>{#if tried && wrong.length}<b class="stop">{wrong[0].text}</b>{:else}Se creará <b><SeenText text={draft.name.trim() || 'el bot'} /></b> con {summary(request)}. Sin permisos.{/if}</p>
      <div>
        <button type="button" class="btn" disabled={step === 'creating'} onclick={() => (folder && folder.agents.length > 1 ? back() : forget())}>{folder.agents.length > 1 ? 'Volver' : 'Cancelar'}</button>
        <button type="button" class="btn primary" aria-busy={step === 'creating'} disabled={step === 'creating' || !store.connected} onclick={create}>Crear el bot</button>
      </div>
    </footer>

  {:else if step === 'done' && made}
    <div class="card done">
      {#if bot}<Mascot {...lookFor(bot)} state="celebrating" size={112} pad={8} />{/if}
      <h1 tabindex="-1" data-title>{made.name} ya está en tu equipo</h1>
      <p class="lede">Ha entrado sin permisos. Tu carpeta de {folder ? KIND_NAMES[folder.kind] : 'origen'} sigue igual.</p>
      <ul>
        {#if made.notes}<li>{made.notes === 1 ? 'Recuerda 1 nota' : `Recuerda ${made.notes} notas`}.</li>{/if}
        {#if made.skills.length}<li>{made.skills.length === 1 ? 'Hay 1 habilidad nueva, apagada' : `Hay ${made.skills.length} habilidades nuevas, apagadas`}: enciéndelas en su ficha.</li>{/if}
        {#if made.about}<li>{made.about === 1 ? 'Hay 1 propuesta' : `Hay ${made.about} propuestas`} en «Sobre ti» esperando tu visto bueno.</li>{/if}
      </ul>
      {#each made.warnings as line, i (i)}<p class="flag">{line}</p>{/each}
      {#if error}<p class="problem" role="alert">{error}</p>{/if}
      <div class="next">
        <button type="button" class="btn primary" disabled={!bot} onclick={() => { if (bot) void store.openBot(bot); }}>Hablar con {made.name}</button>
        <button type="button" class="btn" disabled={!bot} onclick={() => { if (made) store.view = { kind: 'agent', botId: made.bot_id }; }}>Abrir su ficha</button>
        {#if made.about}<button type="button" class="btn" onclick={() => { store.view = { kind: 'user' }; }}>Revisar «Sobre ti»</button>{/if}
      </div>
      <div class="next">
        {#if folder && folder.agents.length > 1}<button type="button" class="btn quiet" onclick={() => { if (folder) void read(selectedPath); }}>Traer otro de la misma carpeta</button>{/if}
        <button type="button" class="btn danger" class:armed={armed === made.import_id} aria-busy={undoing} disabled={undoing} onclick={() => { if (made) void undo(made.import_id); }}>{armed === made.import_id ? 'Sí, quitar lo que se ha creado' : 'Deshacer'}</button>
      </div>
    </div>
  {/if}
  </div>
</main>

<style>
  /* El pie está fijo: lo que recibe el foco se para por encima de él. */
  .import { scroll-padding-block: 16px 150px; }
  .page-inner { max-width: 820px; gap: 18px; }
  h1:focus, .problem:focus, section:focus { outline: none; }
  h2 { margin: 0; color: var(--text-strong); font-size: 17px; }
  p { margin: 0; line-height: 1.5; overflow-wrap: anywhere; }
  code { color: var(--muted); font: 13px var(--mono); overflow-wrap: anywhere; }
  .card { border-color: transparent; }
  .places { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 300px), 1fr)); gap: 14px; }
  .place { display: flex; flex-direction: column; justify-content: space-between; align-items: flex-start; gap: 18px; }
  .place.missing { background: transparent; box-shadow: none; border: 1px dashed var(--line); }
  .place.missing p { color: var(--muted); font-size: 14px; }
  .other { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }
  .other .field { flex: 1 1 260px; min-width: 0; }
  .promises { display: grid; gap: 6px; margin: 0; padding-left: 20px; color: var(--muted); font-size: 14px; }
  .told { display: grid; gap: 6px; }
  .problem { padding: 12px 16px; border-radius: var(--r-2); background: color-mix(in srgb, var(--red) 12%, var(--surface)); color: var(--text-strong); }
  .wait { display: flex; flex-wrap: wrap; align-items: center; gap: 14px; }
  .wait p { flex: 1 1 200px; }
  .spin { width: 20px; height: 20px; border: 2px solid var(--blue); border-inline-end-color: transparent; border-radius: 50%; animation: turn 900ms steps(12) infinite; }
  @keyframes turn { to { transform: rotate(1turn); } }

  .agents, .notes, .skills { display: grid; gap: 10px; margin: 0; padding: 0; list-style: none; }
  .person { display: grid; gap: 4px; width: 100%; color: var(--soft); text-align: left; cursor: pointer; transition: transform var(--t-2) var(--ease-spring), box-shadow var(--t-1); }
  .person:hover { transform: translateY(-2px); box-shadow: var(--lift-2), var(--edge); }
  .person:focus-visible { outline: 2px solid var(--blue); outline-offset: 2px; }
  .person strong { color: var(--text-strong); font-size: 17px; }
  .person em { color: var(--muted); font-size: 13px; }

  .all { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; min-width: 0; margin: 0; padding: 0; border: 0; }
  .block { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  .quiet-card { background: transparent; box-shadow: none; padding-block: 6px; }
  .tick { display: flex; align-items: flex-start; gap: 12px; min-height: 32px; cursor: pointer; }
  .tick span { display: grid; gap: 2px; min-width: 0; padding-top: 1px; overflow-wrap: anywhere; }
  .tick strong { color: var(--text-strong); }
  .tick.big strong { font-size: 17px; }
  .tick small { color: var(--muted); font-size: 13.5px; line-height: 1.45; }
  input[type='checkbox'] { flex: none; width: 20px; height: 20px; margin: 2px 0 0; accent-color: var(--blue); }
  summary { width: fit-content; min-height: 32px; padding: 5px 0; color: var(--soft); font-size: 14px; font-weight: 700; cursor: pointer; }
  summary:hover { color: var(--text-strong); }
  .excerpt { display: -webkit-box; overflow: hidden; color: var(--soft); font-size: 14.5px; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; }
  .flag { padding-left: 10px; border-left: 3px solid var(--yellow); color: var(--soft); font-size: 13.5px; }
  .flag.stop { border-color: var(--red); color: var(--text-strong); }
  .flag.doubt { border-color: var(--orange, var(--yellow)); }
  .flag b { color: var(--text-strong); }
  .places-left { display: grid; gap: 4px; margin: 0; padding-left: 18px; color: var(--soft); font: 13px var(--mono); overflow-wrap: anywhere; }
  .count { color: var(--muted); font-size: 13.5px; font-weight: 700; }
  .meter { height: 5px; overflow: hidden; border-radius: 9px; background: var(--neutral-tint); }
  .meter i { display: block; height: 100%; background: var(--blue); transform-origin: left; transition: transform var(--t-2) var(--ease-out); }
  .meter.over i { background: var(--red); }
  .pickers { display: flex; gap: 4px; margin: 2px 0 6px -10px; }
  .notes li { display: flex; align-items: flex-start; gap: 12px; }
  .notes li > input { margin-top: 9px; }
  .notes li > div { flex: 1; min-width: 0; display: grid; gap: 6px; }
  .line { min-height: 38px; padding: 7px 12px; border-width: 1px; border-color: transparent; field-sizing: content; font-size: 14.5px; }
  .off .line, .off .tick strong { color: var(--muted); }
  .skills li { display: grid; gap: 6px; }
  .skills li > :not(.tick) { margin-left: 32px; }
  .skills h4 { margin: 10px 0 4px; font: 700 13px var(--mono); overflow-wrap: anywhere; }
  pre { max-height: 22rem; margin: 0; padding: 12px 14px; overflow: auto; border-radius: var(--r-2); background: var(--bg-dark); font: 13px/1.5 var(--mono); white-space: pre-wrap; overflow-wrap: anywhere; }
  dl { display: grid; gap: 10px; margin: 0; }
  dl div { display: grid; grid-template-columns: minmax(0, 5fr) minmax(0, 6fr); gap: 4px 18px; font-size: 14px; }
  dt { color: var(--text); overflow-wrap: anywhere; }
  dd { margin: 0; color: var(--muted); }
  .again .row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 16px; }

  footer { position: sticky; bottom: 0; display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 20px; margin-inline: -20px; padding: 14px 20px; border-radius: var(--r-3) var(--r-3) 0 0; background: var(--bg); box-shadow: 0 -1px 0 var(--line); }
  footer p { flex: 1 1 260px; color: var(--soft); font-size: 14px; }
  footer div, .next { display: flex; flex-wrap: wrap; gap: 8px; }
  footer .stop { color: var(--red); }
  .done { display: grid; justify-items: center; gap: 14px; padding: 34px 24px; text-align: center; }
  .done ul { display: grid; gap: 4px; margin: 0; padding: 0; color: var(--soft); list-style: none; }
  .next { justify-content: center; }
  .next .btn { white-space: normal; }
  @media (max-width: 560px) {
    dl div { grid-template-columns: minmax(0, 1fr); }
    .page-inner { padding-inline: 16px; }
    footer { margin-inline: -16px; padding-inline: 16px; }
    footer .btn { flex: 1; }
    footer div { flex: 1 1 100%; }
  }
  @media (prefers-reduced-motion: reduce) {
    .spin { animation: none; }
    .person:hover { transform: none; }
  }
</style>
