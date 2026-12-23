<script lang="ts">
  import { api } from './api';
  import { onThisDevice } from './bot-draft';
  import { store } from './store.svelte';
  import type { ApprovalDescriptionStatus, UtilityChoice, UtilityModels, UtilityModelTest, UtilityUse } from './types';

  const details: Record<UtilityUse, [string, string]> = {
    general: ['Motor general', 'Para los usos que heredan. También propone un agente a partir de una frase y sirve de respaldo al enseñar habilidades.'],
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

  function options(usage: UtilityUse, onDevice: boolean) {
    return (store.engines?.engines ?? []).filter((entry) => {
      if (!entry.available) return false;
      if (usage === 'goal') return entry.id === 'claude';
      if (entry.kind === 'api') return entry.models.length > 0;
      if (usage === 'permission') return false;
      if (usage === 'explanation') return entry.id === 'codex';
      return ['claude', 'codex', 'codex-app'].includes(entry.id);
    }).flatMap((entry) => [
      ...(entry.kind === 'cli' && !onDevice ? [{ value: entry.id, label: `${entry.display_name} · modelo por defecto` }] : []),
      ...entry.models.filter((model) => onThisDevice(entry, model.id) === onDevice).map((model) => ({ value: `${entry.id}:${model.id}`, label: `${entry.display_name} · ${model.display_name}` })),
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
    <header>
    <h1>Modelos auxiliares</h1>
    <p class="lede">Los cambios se aplican sin reiniciar. Si eliges un modelo de terceros, el texto indicado en cada fila sale del equipo y se envía al proveedor configurado. «Probar» solo envía texto ficticio.</p>
    </header>
    {#if settings?.environment}
      <p class="fixed" role="status">OMABOT_UTILITY_ENGINE fija <strong>{settings.environment}</strong> para todos los usos. Para cambiar los selectores, quita esa variable del entorno del servicio de omaBOT.</p>
    {/if}
    {#if error}<p role="alert">{error}</p>{/if}
    {#if settings}
      <div><button class="btn" onclick={refresh} disabled={!store.connected || store.enginesLoading || saving || !!testing}>Volver a detectar modelos</button></div>
      <div class="card uses">
      {#each settings.models as row (row.usage)}
        {@const saved = value(row.choice)}
        {@const device = options(row.usage, true)}
        {@const remote = options(row.usage, false)}
        {@const decides = row.usage === 'goal' || row.usage === 'permission'}
        <article class="setting">
          <div class="what">
            <label for={`aux-model-${row.usage}`}>{details[row.usage][0]}</label>
            <span>{details[row.usage][1]}</span>
          </div>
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
          <p class="wide state" class:warn={!!row.warning} id={`aux-state-${row.usage}`}>
            {#if row.warning}{row.warning}
            {:else}Motor efectivo: {row.effective ?? 'ninguno'}.{decides ? ' No hereda del general.' : ''}{/if}
          </p>
          {#if failures[row.usage]}<p class="wide" role="alert">{failures[row.usage]}</p>{/if}
          {#if results[row.usage]}
            <p class="wide result ok" role="status">{results[row.usage]?.text} · {((results[row.usage]?.elapsed_ms ?? 0) / 1000).toFixed(2)} s. {results[row.usage]?.warning ?? ''}</p>
          {/if}
          {#if row.usage === 'explanation'}
            <label class="wide explain">
              <input class="toggle-switch" type="checkbox" checked={explanation?.enabled ?? false}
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
      </div>
    {:else if store.connected && !supported}
      <p class="blank" role="status">Actualiza omaBOT para configurar los modelos auxiliares.</p>
    {:else if !error}
      <p class="blank" role="status">{store.connected ? 'Cargando modelos auxiliares…' : 'Sin conexión con omabotd.'}</p>
    {/if}
  </div>
</section>

<style>
  .aux-models { max-width: 860px; }
  .uses { padding-block: 14px; }
  .setting { grid-template-columns: minmax(0, 1fr) minmax(0, 340px); }
  .controls { display: flex; align-items: center; gap: 8px; min-width: 0; }
  select { flex: 1 1 0; min-width: 0; }
  .state { margin: 0; color: var(--soft); font-size: 13px; overflow-wrap: anywhere; }
  .state.warn { color: var(--yellow); }
  .explain { display: flex; align-items: center; gap: 10px; color: var(--text); font-size: 14px; cursor: pointer; }
  .fixed { margin: 0; padding: 12px 16px; border-radius: var(--r-2); background: var(--warning-wash); line-height: 1.5; overflow-wrap: anywhere; }
  @container (max-width: 620px) {
    .setting { grid-template-columns: minmax(0, 1fr); }
  }
</style>
