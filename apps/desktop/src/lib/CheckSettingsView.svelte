<script lang="ts">
  import { api } from './api';
  import { prepareCheckSettings } from './check-settings';
  import SectionHead from './SectionHead.svelte';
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
      <p class="blank" role="status">Sin conexión con omabotd.</p>
    {:else if error && !settings}
      <p role="alert">{error}</p>
    {:else if loaded && !settings}
      <p class="blank" role="status">Este servicio de omaBOT no permite configurar la cola desde Ajustes.</p>
    {:else if settings}
      <form novalidate onsubmit={save}>
        {#if settings.environment.length}
          <p class="hint">Los campos marcados como «Fijado por el entorno» se cambian al arrancar el servicio de omaBOT.</p>
        {/if}
        <section class="card">
          <SectionHead title="Dónde" />
          <label class="setting">
            <span class="what">
              <span>Dónde se comprueba</span>
              <small id="check-where-help">{locked('check_where') ? 'Fijado por el entorno (OMABOT_CHECK_WHERE).' : settings.check_where === undefined ? 'Este servicio de omaBOT todavía no permite cambiar dónde se comprueba.' : !settings.ci_available ? 'Ningún repositorio ha informado de comprobaciones del servidor.' : 'Los PR ya abiertos conservan dónde se comprueban.'} En modo servidor se siguen haciendo comprobaciones ligeras en este equipo.</small>
            </span>
            <select class="select" aria-describedby="check-where-help" bind:value={draft.check_where} disabled={saving || locked('check_where') || settings.check_where === undefined}>
              <option value="local">En este equipo</option>
              <option value="ci" disabled={!settings.ci_available}>En el servidor del repositorio</option>
            </select>
          </label>
        </section>
        <section class="card">
          <SectionHead title="Cuánto a la vez"><span class="pill">En uso: {settings.running_parallel}</span></SectionHead>
          <label class="setting">
            <span class="what">
              <span>Controles simultáneos</span>
              <small>{locked('parallel') ? 'Fijado por el entorno (OMABOT_CHECK_PARALLEL).' : `De 1 a ${settings.limits.parallel}. Se aplica al reiniciar el servicio de omaBOT.`}</small>
            </span>
            <input class="input" type="number" min="1" max={settings.limits.parallel} step="1" required bind:value={draft.parallel} disabled={saving || locked('parallel')} />
          </label>
          <label class="setting">
            <span class="what">
              <span>Trabajos de Cargo por control</span>
              <small>{locked('jobs') ? 'Fijado por el entorno (OMABOT_CHECK_JOBS).' : `Hasta ${settings.limits.jobs}. 0 deja que Cargo decida cuántos trabajos lanzar.`}</small>
            </span>
            <input class="input" type="number" min="0" max={settings.limits.jobs} step="1" required bind:value={draft.jobs} disabled={saving || locked('jobs')} />
          </label>
          <label class="setting">
            <span class="what"><span>Prioridad baja (nice e ionice, solo Linux)</span></span>
            <input class="toggle-switch" type="checkbox" bind:checked={draft.low_priority} disabled={saving || !settings.linux} />
          </label>
        </section>
        <section class="card">
          <SectionHead title="Cuándo esperar" hint="Los límites de memoria y PSI se aplican si Linux ofrece esas métricas. Salvo los huecos de la cola, los cambios afectan a los próximos controles sin reiniciar." />
          <label class="setting">
            <span class="what">
              <span>Memoria disponible mínima (MiB)</span>
              <small>{locked('min_mem_mb') ? 'Fijado por el entorno (OMABOT_CHECK_MIN_MEM_MB).' : `Hasta ${settings.limits.min_mem_mb} MiB. 0 no exige un mínimo de memoria.`}</small>
            </span>
            <input class="input" type="number" min="0" max={settings.limits.min_mem_mb} step="1" required bind:value={draft.min_mem_mb} disabled={saving || locked('min_mem_mb')} />
          </label>
          <label class="setting">
            <span class="what">
              <span>Esperar si hay presión de memoria o CPU (PSI)</span>
              {#if locked('pressure')}<small>Fijado por el entorno (OMABOT_CHECK_PRESSURE).</small>{/if}
            </span>
            <input class="toggle-switch" type="checkbox" bind:checked={draft.pressure} disabled={saving || locked('pressure')} />
          </label>
          <label class="setting">
            <span class="what"><span>Presión de memoria máxima (%, últimos 10 s)</span></span>
            <input class="input" type="number" min="0" max="100" step="any" required bind:value={draft.memory_avg10} disabled={saving || !draft.pressure} />
          </label>
          <label class="setting">
            <span class="what"><span>Presión de CPU máxima (%, últimos 10 s)</span></span>
            <input class="input" type="number" min="0" max="100" step="any" required bind:value={draft.cpu_avg10} disabled={saving || !draft.pressure} />
          </label>
        </section>
        {#if error}<p role="alert">{error}</p>{/if}
        <div class="end">
          {#if submission?.invalid}<p role="status">Revisa los valores modificados y sus rangos.</p>
          {:else if notice}<p role="status">{notice}</p>{/if}
          <button class="btn primary" disabled={saving || !canSave}>{saving ? 'Guardando…' : 'Guardar cambios'}</button>
        </div>
      </form>
    {:else}
      <p class="blank" role="status">Cargando ajustes…</p>
    {/if}
  </div>
</section>

<style>
  .page-inner { max-width: 860px; }
  form { display: grid; gap: 16px; }
  p { margin: 0; }
  .end { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 12px; }
</style>
