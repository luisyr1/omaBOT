<script lang="ts">
  import { api } from './api';
  import { prepareCheckSettings } from './check-settings';
  import { store } from './store.svelte';
  import type { CheckSettings, CheckSettingsValues } from './types';

  let settings = $state<CheckSettings>();
  let draft = $state<Partial<CheckSettingsValues>>({});
  let saving = $state(false);
  let error = $state('');
  let notice = $state('');
  let loaded = $state(false);

  function apply(value: CheckSettings) {
    settings = value;
    draft = { ...value, check_where: value.check_where ?? 'local' };
  }

  $effect(() => {
    loaded = false;
    settings = undefined;
    error = '';
    notice = '';
    if (!store.connected) return;
    let active = true;
    void api.status().then((status) => {
      if (!active) return;
      if (status.check_settings?.limits) apply(status.check_settings);
      loaded = true;
    }).catch((err) => {
      if (active) error = `No se pudieron leer los ajustes: ${err}`;
    });
    return () => { active = false; };
  });

  function locked(key: keyof CheckSettingsValues): boolean {
    return settings?.environment.includes(key) ?? false;
  }

  const submission = $derived(prepareCheckSettings(settings, draft));
  const canSave = $derived(!!submission && !submission.invalid && Object.keys(submission.patch).length > 0);

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!submission || !store.connected || !canSave || saving) return;
    saving = true;
    error = '';
    notice = '';
    try {
      apply(await api.setCheckSettings(submission.patch));
      notice = 'Ajustes guardados.';
    } catch (err) {
      error = `No se pudieron guardar los ajustes: ${err}`;
    } finally {
      saving = false;
    }
  }
</script>

<section class="page">
  <div class="page-inner">
    <header>
      <h1>Controles de compilación</h1>
      <p class="lede">Elige dónde se comprueban las tareas y limita los controles que se ejecutan en este equipo.</p>
    </header>
    {#if !store.connected}
      <p role="status">Sin conexión con omabotd.</p>
    {:else if error && !settings}
      <p role="alert">{error}</p>
    {:else if loaded && !settings}
      <p role="status">Este servicio de omaBOT no permite configurar la cola desde Ajustes.</p>
    {:else if settings}
      <form class="card" novalidate onsubmit={save}>
        {#if settings.environment.length}
          <p class="hint">Los campos marcados como «Fijado por el entorno» se cambian al arrancar el servicio de omaBOT.</p>
        {/if}
        <label class="field">
          <span>Dónde se comprueba</span>
          <select class="input" aria-describedby="check-where-help" bind:value={draft.check_where} disabled={saving || locked('check_where') || settings.check_where === undefined}>
            <option value="local">En este equipo</option>
            <option value="ci" disabled={!settings.ci_available}>En el servidor del repositorio</option>
          </select>
          <small id="check-where-help">{locked('check_where') ? 'Fijado por el entorno (OMABOT_CHECK_WHERE).' : settings.check_where === undefined ? 'Este servicio de omaBOT todavía no permite cambiar dónde se comprueba.' : !settings.ci_available ? 'Ningún repositorio ha informado de comprobaciones del servidor.' : 'Los PR ya abiertos conservan dónde se comprueban.'} En modo servidor se siguen haciendo comprobaciones ligeras en este equipo.</small>
        </label>
        <label class="field">
          <span>Controles simultáneos</span>
          <input class="input" type="number" min="1" max={settings.limits.parallel} step="1" required bind:value={draft.parallel} disabled={saving || locked('parallel')} />
          <small>{locked('parallel') ? 'Fijado por el entorno (OMABOT_CHECK_PARALLEL).' : `De 1 a ${settings.limits.parallel}. Se aplica al reiniciar el servicio de omaBOT.`} En uso: {settings.running_parallel}.</small>
        </label>
        <label class="field">
          <span>Trabajos de Cargo por control</span>
          <input class="input" type="number" min="0" max={settings.limits.jobs} step="1" required bind:value={draft.jobs} disabled={saving || locked('jobs')} />
          <small>{locked('jobs') ? 'Fijado por el entorno (OMABOT_CHECK_JOBS).' : `Hasta ${settings.limits.jobs}. 0 deja que Cargo decida cuántos trabajos lanzar.`}</small>
        </label>
        <label>
          <input type="checkbox" bind:checked={draft.low_priority} disabled={saving || !settings.linux} />
          Prioridad baja (nice e ionice, solo Linux)
        </label>
        <label class="field">
          <span>Memoria disponible mínima (MiB)</span>
          <input class="input" type="number" min="0" max={settings.limits.min_mem_mb} step="1" required bind:value={draft.min_mem_mb} disabled={saving || locked('min_mem_mb')} />
          <small>{locked('min_mem_mb') ? 'Fijado por el entorno (OMABOT_CHECK_MIN_MEM_MB).' : `Hasta ${settings.limits.min_mem_mb} MiB. 0 no exige un mínimo de memoria.`}</small>
        </label>
        <label>
          <input type="checkbox" bind:checked={draft.pressure} disabled={saving || locked('pressure')} />
          Esperar si hay presión de memoria o CPU (PSI)
          {#if locked('pressure')}<span class="hint">Fijado por el entorno (OMABOT_CHECK_PRESSURE).</span>{/if}
        </label>
        <label class="field">
          <span>Presión de memoria máxima (%, últimos 10 s)</span>
          <input class="input" type="number" min="0" max="100" step="any" required bind:value={draft.memory_avg10} disabled={saving || !draft.pressure} />
        </label>
        <label class="field">
          <span>Presión de CPU máxima (%, últimos 10 s)</span>
          <input class="input" type="number" min="0" max="100" step="any" required bind:value={draft.cpu_avg10} disabled={saving || !draft.pressure} />
        </label>
        <p class="hint">Los límites de memoria y PSI se aplican si Linux ofrece esas métricas. Salvo los huecos de la cola, los cambios afectan a los próximos controles sin reiniciar.</p>
        <button class="btn primary" disabled={saving || !canSave}>Guardar cambios</button>
        {#if submission?.invalid}<p role="status">Revisa los valores modificados y sus rangos.</p>{/if}
        {#if error}<p role="alert">{error}</p>{/if}
        {#if notice}<p role="status">{notice}</p>{/if}
      </form>
    {:else}
      <p role="status">Cargando ajustes…</p>
    {/if}
  </div>
</section>

<style>
  form { display: grid; gap: 14px; justify-items: start; }
  .field { width: min(100%, 360px); }
  p { margin: 0; }
</style>
