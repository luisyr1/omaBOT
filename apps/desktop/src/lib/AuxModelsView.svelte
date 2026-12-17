<script lang="ts">
  import { api } from './api';
  import { store } from './store.svelte';
  import type { ApprovalDescriptionStatus, EngineEntry, UtilityChoice, UtilityModels, UtilityModelTest, UtilityUse } from './types';

  const details: Record<UtilityUse, [string, string]> = {
    general: ['Motor general', 'Para los usos que heredan. También sirve de respaldo al enseñar habilidades.'],
    explanation: ['Explicar aprobaciones', 'Texto redactado de la orden desconocida. La explicación no decide el permiso.'],
    compaction: ['Resumir conversaciones largas', 'Mensajes redactados y, si lo hay, el resumen anterior.'],
    title: ['Poner títulos', 'Un fragmento redactado del primer mensaje de la conversación.'],
    memory: ['Ordenar la memoria', 'Entradas de memoria y notas recientes. Se respeta el motor de ordenado propio de cada bot.'],
    group: ['Elegir quién responde en un grupo', 'Fragmento del mensaje y perfiles de los candidatos. El motor tiene 3 s.'],
    goal: ['Juzgar objetivos', 'Objetivo, criterios y evidencia del turno. Solo se usa al iniciar un objetivo.'],
    permission: ['Revisar permisos', 'Contexto y argumentos de la petición. Requiere activación aparte y un motor que garantice no usar herramientas.'],
  };

  const supported = $derived(store.connection.capabilities?.includes('utility_models') ?? false);
  let settings = $state<UtilityModels>();
  let explanation = $state<ApprovalDescriptionStatus>();
  let saving = $state(false);
  let error = $state('');
  let testing = $state<UtilityUse>();
  let results = $state<Partial<Record<UtilityUse, UtilityModelTest>>>({});
  let failures = $state<Partial<Record<UtilityUse, string>>>({});

  function local(entry: EngineEntry) {
    if (!['ollama', 'lm-studio'].includes(entry.id)) return false;
    try {
      return ['localhost', '127.0.0.1', '[::1]'].includes(new URL(entry.base_url ?? entry.default_base_url ?? '').hostname);
    } catch {
      return false;
    }
  }

  function options(usage: UtilityUse, onDevice: boolean) {
    return (store.engines?.engines ?? []).filter((entry) => {
      if (!entry.available || local(entry) !== onDevice) return false;
      if (usage === 'goal') return entry.id === 'claude';
      if (entry.kind === 'api') return entry.models.length > 0;
      if (usage === 'permission') return false;
      if (usage === 'explanation') return entry.id === 'codex';
      return ['claude', 'codex', 'codex-app'].includes(entry.id);
    }).flatMap((entry) => [
      ...(entry.kind === 'cli' ? [{ value: entry.id, label: `${entry.display_name} · modelo por defecto` }] : []),
      ...entry.models.map((model) => ({ value: `${entry.id}:${model.id}`, label: `${entry.display_name} · ${model.display_name}` })),
    ]);
  }

  $effect(() => {
    if (!store.connected || !supported) return;
    if (!store.engines) void store.loadEngines(false);
  });

  $effect(() => {
    if (!store.connected || !supported) return;
    let active = true;
    Promise.all([api.getUtilityModels(), api.getApprovalDescription()]).then(([models, status]) => {
      if (active) {
        settings = models;
        explanation = status;
        error = '';
      }
    }).catch((e) => { if (active) error = String(e); });
    return () => { active = false; };
  });

  function value(choice: UtilityChoice): string {
    return choice.kind === 'engine' ? choice.entry : `_${choice.kind}`;
  }

  async function save(usage: UtilityUse, selected: string) {
    const choice: UtilityChoice = selected === '_inherit' ? { kind: 'inherit' }
      : selected === '_none' ? { kind: 'none' } : { kind: 'engine', entry: selected };
    saving = true;
    error = '';
    try {
      settings = await api.setUtilityModel(usage, choice);
      results = {};
      failures = {};
      explanation = await api.getApprovalDescription();
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  async function toggle(enabled: boolean) {
    saving = true;
    error = '';
    try {
      explanation = await api.setApprovalDescription(enabled);
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  async function refresh() {
    saving = true;
    error = '';
    try {
      await store.loadEngines(true);
      settings = await api.getUtilityModels();
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  async function test(usage: UtilityUse) {
    testing = usage;
    delete results[usage];
    delete failures[usage];
    try {
      results[usage] = await api.testUtilityModel(usage);
    } catch (e) {
      failures[usage] = String(e);
    } finally {
      testing = undefined;
    }
  }
</script>

<section class="page">
  <div class="page-inner aux-models">
    <h1>Modelos auxiliares</h1>
    <p class="lede">Los cambios se aplican sin reiniciar. Si eliges un modelo de terceros, el texto indicado en cada fila sale del equipo y se envía al proveedor configurado. «Probar» solo envía texto ficticio.</p>
    {#if settings?.environment}
      <p role="status">OMABOT_UTILITY_ENGINE fija <strong>{settings.environment}</strong> para todos los usos. Para cambiar los selectores, quita esa variable del entorno del servicio de omaBOT.</p>
    {/if}
    {#if error}<p role="alert">{error}</p>{/if}
    {#if settings}
      <div><button class="btn" onclick={refresh} disabled={!store.connected || store.enginesLoading || saving || !!testing}>Volver a detectar modelos</button></div>
      {#each settings.models as row (row.usage)}
        {@const saved = value(row.choice)}
        {@const device = options(row.usage, true)}
        {@const remote = options(row.usage, false)}
        {@const decides = row.usage === 'goal' || row.usage === 'permission'}
        <article class="card">
          <label for={`aux-model-${row.usage}`}><strong>{details[row.usage][0]}</strong></label>
          <p>{details[row.usage][1]}</p>
          <div class="controls">
            <select class="select" id={`aux-model-${row.usage}`} value={settings.environment ?? saved}
              aria-describedby={`aux-state-${row.usage}`}
              disabled={!store.connected || !!settings.environment || saving || !!testing}
              onchange={(e) => {
                const selected = e.currentTarget.value;
                e.currentTarget.value = saved;
                void save(row.usage, selected);
              }}>
              <option value="_none">Ninguno</option>
              {#if row.usage !== 'general' || saved === '_inherit'}
                <option value="_inherit">{decides ? 'Sin elección explícita' : row.usage === 'general' ? 'Sin elección' : 'Heredar del general'}</option>
              {/if}
              {#if settings.environment}
                <option value={settings.environment}>{settings.environment} (entorno)</option>
              {:else if row.choice.kind === 'engine' && ![...device, ...remote].some((option) => option.value === saved)}
                <option value={saved}>{saved} (fuera de la lista actual)</option>
              {/if}
              {#if !settings.environment}
                {#if device.length}
                  <optgroup label="En este equipo">
                    {#each device as option (option.value)}<option value={option.value}>{option.label}</option>{/each}
                  </optgroup>
                {/if}
                {#if remote.length}
                  <optgroup label="De terceros · se envía texto al proveedor">
                    {#each remote as option (option.value)}<option value={option.value}>{option.label}</option>{/each}
                  </optgroup>
                {/if}
              {/if}
            </select>
            <button class="btn" onclick={() => test(row.usage)} disabled={!store.connected || saving || !!testing || !row.effective || !!row.warning}>
              {testing === row.usage ? 'Probando…' : 'Probar'}
            </button>
          </div>
          <p id={`aux-state-${row.usage}`}>
            {#if row.warning}{row.warning}
            {:else}Motor efectivo: {row.effective ?? 'ninguno'}.{decides ? ' No hereda del general.' : ''}{/if}
          </p>
          {#if failures[row.usage]}<p role="alert">{failures[row.usage]}</p>{/if}
          {#if results[row.usage]}
            <p role="status">{results[row.usage]?.text} · {((results[row.usage]?.elapsed_ms ?? 0) / 1000).toFixed(2)} s. {results[row.usage]?.warning ?? ''}</p>
          {/if}
          {#if row.usage === 'explanation'}
            <label>
              <input type="checkbox" checked={explanation?.enabled ?? false}
                disabled={!store.connected || !row.effective || saving}
                onchange={(e) => {
                  const checked = e.currentTarget.checked;
                  e.currentTarget.checked = explanation?.enabled ?? false;
                  void toggle(checked);
                }} />
              Explicar órdenes desconocidas con IA
            </label>
          {/if}
        </article>
      {/each}
    {:else if store.connected && !supported}
      <p role="status">Actualiza omaBOT para configurar los modelos auxiliares.</p>
    {:else if !error}
      <p role="status">{store.connected ? 'Cargando modelos auxiliares…' : 'Sin conexión con omabotd.'}</p>
    {/if}
  </div>
</section>

<style>
  .aux-models { max-width: 52rem; gap: .75rem; }
  h1, p { margin: 0; }
  article { display: grid; gap: .45rem; min-width: 0; }
  p { color: var(--muted); overflow-wrap: anywhere; }
  .controls { display: flex; flex-wrap: wrap; align-items: center; gap: .5rem; }
  select { flex: 1 1 15rem; min-width: 0; max-width: 100%; }
</style>
