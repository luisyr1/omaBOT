<!-- «Nuevo agente» de verdad con un daemon de mentira: rechaza lo mismo que el de verdad (`validate_spec`,
     `draft_bot`, `set_bot_skills`), avisa con `bot_created`, deja cada petición en `calls` y la prueba decide qué se
     contesta con `reply` o `fail`. `?aux=ninguno|api|local|app`, `?viejo` (sin `bot_draft`), `?falla` (no guarda). -->
<script lang="ts">
  import AgentEditor from '../../src/lib/AgentEditor.svelte';
  import BotEditPhrase from '../../src/lib/BotEditPhrase.svelte';
  import BotHistory from '../../src/lib/BotHistory.svelte';
  import InboxView from '../../src/lib/InboxView.svelte';
  import CloseQuestion from '../../src/lib/CloseQuestion.svelte';
  import type { BotProposal } from '../../src/lib/types';
  import { api } from '../../src/lib/api';
  import { botDraft } from '../../src/lib/bot-draft-session.svelte';
  import { TOOL_CAPS } from './tool-caps';
  import { store } from '../../src/lib/store.svelte';
  import { templates } from '../../src/lib/templates.svelte';
  import type { Bot, BotDraftOutcome, BotSpec, BotTemplate, EngineEntry, Plugin, SkillInfo, UtilityModels } from '../../src/lib/types';

  const params = new URLSearchParams(location.search);
  const engine = (id: string, name: string, kind: 'cli' | 'api', extra: Partial<EngineEntry> = {}): EngineEntry => ({
    id, display_name: name, kind, available: true, status: { state: 'ready' }, models: [], needs_api_key: false, has_api_key: false, ...extra,
  });
  const template = (id: string, name: string, group: string, blurb: string, kind: string, color: string): BotTemplate => ({
    id, name, group, blurb, soul: `Alma de ${name}.`, instructions: `- Instrucciones de ${name}.`, capabilities: ['memory'],
    mascot: { kind, material: 'solido', color, eyes: 'pastillas', gaze: 'frente' },
  });
  templates.groups = [{ id: 'office', name: 'Oficina' }, { id: 'personal', name: 'Personal' }];
  templates.list = [
    template('assistant', 'Asistente personal', 'office', 'Organiza tu semana según tus citas y prioridades', 'nube', '#7aa2f7'),
    template('writer', 'Redactor', 'office', 'Corrige tu anuncio sin cambiar tu tono', 'hoja', '#bb9af7'),
    template('researcher', 'Investigador', 'office', 'Contrasta dos opciones y cita las fuentes', 'hexagono', '#7dcfff'),
    template('analyst', 'Analista de datos', 'office', 'Saca conclusiones de los números', 'cuadrado', '#5fd4b6'),
    template('home', 'Organizador del hogar', 'personal', 'Menús, compras, tareas de casa y papeleo', 'flor', '#ff9e64'),
    template('tutor', 'Tutor', 'personal', 'Te explica un tema paso a paso y te pone a prueba', 'estrella', '#f1d86b'),
  ];

  const old = params.has('viejo');
  store.connection = { state: 'connected', socket: 'test', capabilities: old ? ['utility_models'] : ['utility_models', 'bot_draft'] };
  store.engines = {
    engines: [engine('claude', 'Claude Code', 'cli'), engine('openrouter', 'OpenRouter', 'api'), engine('ollama', 'Ollama', 'api', { default_base_url: 'http://127.0.0.1:11434/v1' })],
    default_engine: 'claude', checked_at_ms: 0,
  };
  store.bots = [{ id: 'bot-tilo', name: 'Tilo', engine: 'default', is_front: true, mascot_seed: 1, created_at_ms: 0,
    capabilities: params.has('retirada') ? ['vault'] : params.has('dos-clientes') ? ['local_notes'] : [],
    ...(params.has('dos-clientes') ? { workdir: '/proyecto-a', mascot: { kind: 'gota', material: 'solido', color: '#f5a9c8', eyes: 'pastillas', gaze: 'frente' } } : {}) } as Bot];
  let serverBot = $state.snapshot(store.bots[0]);

  let ahead = 0;
  const now = performance.now.bind(performance);
  performance.now = () => now() + ahead;

  const calls: Record<string, unknown>[] = [];
  let pending: { resolve: (outcome: BotDraftOutcome) => void; reject: (error: unknown) => void } | undefined;
  const auxiliary: Record<string, string | null> = { ninguno: null, api: 'openrouter:modelo-ficticio', local: 'ollama:ficticio', app: 'codex-app' };
  const wanted = params.get('aux') ?? '';
  let entry = wanted in auxiliary ? auxiliary[wanted] : 'claude';
  let mounted = $state(true);
  let target = $state('bot-tilo');
  let inbox = $state(false);
  let acceptanceWait: Promise<void> | undefined;
  let saveWait: Promise<void> | undefined;
  let releaseSave = () => {};
  let releaseAcceptance = () => {};
  let filesWait: Promise<void> | undefined;
  let releaseFiles = () => {};
  if (params.has('carga-lenta')) filesWait = new Promise((resolve) => (releaseFiles = resolve));
  let injectExternal = () => {};
  let resolveExternal: (state: 'accepted' | 'rejected') => void = () => {};
  if (params.has('editar')) {
    if (!old) store.connection.capabilities?.push('bot_edit', 'bot_update_checked', 'bot_update_composite');
    let proposals: BotProposal[] = [];
    const external: BotProposal = {
      id: 'propuesta-externa', bot_id: target, proposed_by: '00000000-0000-0000-0000-000000000000',
      reason: 'Otro cliente', state: 'pending', created_at_ms: 0, changes: [],
    };
    injectExternal = () => {
      proposals = [external];
      store.apply({ type: 'bot_proposal_changed', proposal: external });
    };
    resolveExternal = (state) => {
      proposals = [];
      if (state === 'accepted') {
        store.apply({ type: 'bot_updated', bot: { ...store.bots[0], soul: 'Cambio externo', capabilities: params.has('retirada') ? [] : store.bots[0].capabilities } });
      }
      store.apply({ type: 'bot_proposal_changed', proposal: { ...external, state } });
    };
    api.listBotVersions = async () => [];
    api.listBotProposals = async () => proposals;
    store.loadAttention = async () => {
      store.attention = proposals.map(p => ({
        key: 'bot_proposal:' + p.id, kind: 'proposal', source: 'bot_edit', title: 'Tu cambio para Tilo',
        bot_id: p.bot_id, ref_id: p.id, urgency: 'normal', created_at_ms: 1,
      }));
      store.attentionLoad = { kind: 'ready' };
    };
    api.draftBotEdit = async (bot_id, request_id, phrase) => {
      calls.push({ type: 'edit', bot_id, request_id, phrase });
      await hold;
      if (broken) throw 'No hay IA disponible';
      return {
        request_id, bot_id,
        before: { soul: 'Breve', instructions: 'Lee', engine: 'default', add: [], remove: [] },
        edit: { soul: 'Muy breve', add: [params.has('tabs') && !params.has('retirada') ? 'vault' : 'web'], remove: ['memory'] },
      };
    };
    api.proposeBotEdit = async (bot_id, request_id, edit) => {
      calls.push({ type: 'pending', request_id, edit: $state.snapshot(edit) });
      const proposal: BotProposal = {
        id: request_id, bot_id, proposed_by: '00000000-0000-0000-0000-000000000000',
        reason: 'Cambio por frase', state: 'pending', created_at_ms: 0,
        changes: [{ field: 'soul', sensitive: false, diff: [{ op: 'remove', text: 'Breve' }, { op: 'add', text: edit.soul! }] }],
      };
      if (edit.add.includes('vault')) {
        proposal.changes.push({ field: 'capabilities', sensitive: true, diff: [{ op: 'add', text: 'vault' }] });
      }
      proposals = [proposal];
      return { proposal };
    };
    api.rejectBotProposal = async id => {
      calls.push({ type: 'reject', id });
      return proposals.pop()!;
    };
    api.acceptBotEdit = async id => {
      calls.push({ type: 'accept', id });
      await acceptanceWait;
      return { proposal: proposals.pop()!, bot: params.has('dos-clientes') ? serverBot : store.bots[0] };
    };
    if (params.has('tabs')) {
      store.view = { kind: 'agent', botId: target };
      api.updateBotComposite = async (id, expected, spec) => {
        calls.push({ type: 'update', id, expected: $state.snapshot(expected), spec: $state.snapshot(spec), capabilities: [...spec.capabilities] });
        await saveWait;
        const current = params.has('dos-clientes') ? serverBot : store.bots[0];
        if (JSON.stringify($state.snapshot(current)) !== JSON.stringify($state.snapshot(expected))) throw 'La configuración del agente ha cambiado.';
        const saved = { ...current, ...$state.snapshot(spec), id } as Bot;
        if (params.has('dos-clientes')) serverBot = saved;
        return saved;
      };
      store.openBot = async () => {
        calls.push({ type: 'open-chat' });
        store.view = { kind: 'chat' };
        return true;
      };
      api.getBotEditSnapshot = async () => {
        calls.push({ type: 'files' });
        await filesWait;
        if (params.has('cache-actualizada')) store.bots[0] = { ...store.bots[0], soul: 'Breve', instructions: 'Lee' };
        return { bot: old ? undefined : $state.snapshot(params.has('dos-clientes') ? serverBot : store.bots[0]), files: [
          { name: 'SOUL.md', content: 'Breve', exists: true, max_bytes: 16384, path: '' },
          { name: 'AGENTS.md', content: 'Lee', exists: true, max_bytes: 32768, path: '' },
        ] };
      };
    }
  }

  api.getUtilityModels = async (): Promise<UtilityModels> => ({ environment: null, models: [{ usage: 'general', choice: { kind: 'inherit' }, effective: entry, warning: null }] });
  // Lo que hay en el daemon, que puede ir por delante de lo que ve la app.
  let plugins = ['forja', 'avisos'];
  let library = ['informe-semanal', 'buscar-fuentes', 'hoja-de-ruta'];
  let team = $state.snapshot(store.bots) as Bot[];
  const listed = (ids: string[]) => ids.map((id) => ({ id, kind: 'gitea', display_name: `Complemento ${id}`, enabled: true, config: {}, secrets: [], created_at_ms: 0 }) as unknown as Plugin);
  store.plugins = listed(plugins);
  const bytes = (text = '') => new TextEncoder().encode(text).length;
  const refuse = (message: string) => { throw { kind: 'daemon', code: 'bad_request', message }; };
  let hold: Promise<void> | undefined;
  let release = () => {};
  let cut = false;
  let broken = params.has('falla');

  api.draftBot = async (id, wish) => {
    calls.push({ type: 'draft', id, ...$state.snapshot(wish) });
    const { phrase, change, current } = wish;
    if (!phrase.trim() || (change !== undefined && !change.trim())) refuse('cuéntame en una frase qué quieres que haga');
    if ([...phrase.trim()].length > 600 || [...(change ?? '').trim()].length > 600) refuse('la frase no cabe');
    if (change !== undefined && !current) refuse('falta la propuesta que quieres cambiar');
    if (current && (bytes(current.soul) > 8192 || bytes(current.instructions) > 8192)) refuse('su personalidad o sus instrucciones son demasiado largas para cambiarlas con una frase');
    if (current && ([...current.name].length > 40 || current.permissions.some((p) => [...p.reason].length > 320))) refuse('propuesta no válida');
    return new Promise((resolve, reject) => (pending = { resolve, reject }));
  };
  api.cancelBotDraft = async (id) => { calls.push({ type: 'cancel', id }); };
  api.listSkills = async () => library.map((name) => ({ name, description: name === 'informe-semanal' ? 'Ordena notas sueltas en un informe de una página' : `Descripción de ${name}` })) as SkillInfo[];
  api.setBotSkills = async (id: string, skills: string[]) => {
    calls.push({ type: 'skills', id, skills });
    if (!team.some((bot) => bot.id === id)) throw `no existe el bot ${id}`;
    const unknown = skills.find((skill) => !library.includes(skill));
    if (unknown) throw `no hay ninguna skill «${unknown}» en la biblioteca`;
    return [];
  };
  api.createBot = async (spec: BotSpec): Promise<Bot> => {
    calls.push({ type: 'create', spec: $state.snapshot(spec) });
    const name = spec.name.trim();
    if (!name) throw 'el bot necesita nombre';
    if ([...name].length > 40 || /[\r\n]/.test(name)) throw 'el nombre debe ser una línea de 40 caracteres como mucho';
    if (spec.engine && spec.engine !== 'default' && !store.engines?.engines.some((entry) => entry.id === spec.engine)) throw `motor desconocido: ${spec.engine}`;
    for (const cap of spec.capabilities) {
      if (cap.startsWith('plugin:') ? !plugins.includes(cap.slice(7)) : !TOOL_CAPS.includes(cap)) throw `capacidad desconocida: ${cap}`;
    }
    if (broken) throw 'el daemon no ha podido guardarlo';
    await hold;
    const bot = { ...$state.snapshot(spec), id: `bot-nuevo-${team.length}`, name, engine: spec.engine ?? 'default', mascot_seed: 2, created_at_ms: 0 } as unknown as Bot;
    team = [...team, bot];
    // El corte llega con el agente ya guardado: ni acuse ni evento.
    if (cut) { cut = false; throw 'se perdió la conexión con omabotd'; }
    store.apply({ type: 'bot_created', bot });
    return bot;
  };
  api.listBots = async () => structuredClone(team);
  api.listChannels = async () => [];

  Object.assign(window, { __phrase: {
    calls,
    switchBot: () => { target = 'otro'; },
    leave: () => { store.view = { kind: 'chat' }; },
    view: () => store.view.kind,
    injectExternal: () => injectExternal(),
    resolveExternal: (state: 'accepted' | 'rejected') => resolveExternal(state),
    holdAcceptance: () => { acceptanceWait = new Promise((resolve) => (releaseAcceptance = resolve)); },
    changeFromOtherClient: () => { serverBot = { ...serverBot, workdir: '/proyecto-b', name: 'Tilo actualizado', template: 'writer', is_front: false,
      capabilities: [], mascot: { kind: 'hoja', material: 'felt', color: '#9ece6a', eyes: 'puntos', gaze: 'frente', accessory: 'glasses' } }; },
    serverBot: () => $state.snapshot(serverBot),
    holdSave: () => { saveWait = new Promise((resolve) => (releaseSave = resolve)); },
    releaseSave: () => { releaseSave(); saveWait = undefined; },
    revoke: () => { store.apply({ type: 'bot_updated', bot: { ...store.bots[0], capabilities: [] } }); },
    releaseAcceptance: () => { releaseAcceptance(); acceptanceWait = undefined; },
    holdFiles: () => { filesWait = new Promise((resolve) => (releaseFiles = resolve)); },
    releaseFiles: () => { releaseFiles(); filesWait = undefined; },
    inbox: () => { inbox = true; },
    reply: (outcome: BotDraftOutcome) => pending?.resolve(outcome),
    fail: (error: string) => pending?.reject(error),
    auxiliary: (value: string | null) => { entry = value; },
    mounted: (value: boolean) => { mounted = value; },
    // Como el puente: un corte vacía las capacidades.
    connected: (value: boolean) => { store.connection = { ...store.connection, state: value ? 'connected' : 'disconnected', capabilities: value ? ['utility_models', 'bot_draft', ...(params.has('editar') && !old ? ['bot_edit', 'bot_update_checked', 'bot_update_composite'] : [])] : [] }; },
    phrase: () => botDraft.phrase,
    /** Pasa el medio segundo en el que se ignora un segundo golpe. */
    later: () => { ahead += 600; },
    /** Se retira en el daemon y, si la app ya lo sabe, también en la lista. */
    plugins: (ids: string[], known = true) => { plugins = ids; if (known) store.plugins = listed(ids); },
    library: (names: string[]) => { library = names; },
    hold: () => { hold = new Promise((resolve) => (release = resolve)); },
    release: () => release(),
    cut: () => { cut = true; },
    broken: (value: boolean) => { broken = value; },
    team: () => team.map((bot) => bot.name),
  } });
</script>

{#if params.has('editar')}
  <h1>Editar agente</h1>
  {#if params.has('tabs')}
    <div class="frame"><AgentEditor botId={target} /></div>
    <CloseQuestion />
  {:else if inbox && !(store.view.kind === 'agent' && store.view.tab === 'history' && store.view.botId === 'bot-tilo')}
    <InboxView />
  {:else}
    {#key target}
      <BotEditPhrase botId={target} disabled={false} />
      <BotHistory botId={target} dirty={false} onApplied={() => {}} />
    {/key}
  {/if}
{:else}
  <div class="frame">{#if mounted}<AgentEditor botId={null} />{/if}</div>
{/if}

<style>
  .frame { display: grid; height: 100vh; grid-template-rows: minmax(0, 1fr); }
</style>
