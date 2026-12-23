<!-- «Nuevo agente» de verdad con un daemon de mentira: rechaza lo mismo que el de verdad (`validate_spec`,
     `draft_bot`, `set_bot_skills`), avisa con `bot_created`, deja cada petición en `calls` y la prueba decide qué se
     contesta con `reply` o `fail`. `?aux=ninguno|api|local|app`, `?viejo` (sin `bot_draft`), `?falla` (no guarda). -->
<script lang="ts">
  import AgentEditor from '../../src/lib/AgentEditor.svelte';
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
  store.bots = [{ id: 'bot-tilo', name: 'Tilo', engine: 'default', is_front: true, mascot_seed: 1, created_at_ms: 0 } as Bot];

  let ahead = 0;
  const now = performance.now.bind(performance);
  performance.now = () => now() + ahead;

  const calls: Record<string, unknown>[] = [];
  let pending: { resolve: (outcome: BotDraftOutcome) => void; reject: (error: unknown) => void } | undefined;
  const auxiliary: Record<string, string | null> = { ninguno: null, api: 'openrouter:modelo-ficticio', local: 'ollama:ficticio', app: 'codex-app' };
  const wanted = params.get('aux') ?? '';
  let entry = wanted in auxiliary ? auxiliary[wanted] : 'claude';
  let mounted = $state(true);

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
    reply: (outcome: BotDraftOutcome) => pending?.resolve(outcome),
    fail: (error: string) => pending?.reject(error),
    auxiliary: (value: string | null) => { entry = value; },
    mounted: (value: boolean) => { mounted = value; },
    // Como el puente: un corte vacía las capacidades.
    connected: (value: boolean) => { store.connection = { ...store.connection, state: value ? 'connected' : 'disconnected', capabilities: value ? ['utility_models', 'bot_draft'] : [] }; },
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

<div class="frame">{#if mounted}<AgentEditor botId={null} />{/if}</div>

<style>
  .frame { display: grid; height: 100vh; grid-template-rows: minmax(0, 1fr); }
</style>
