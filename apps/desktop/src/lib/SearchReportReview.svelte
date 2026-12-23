<!--
  Evaluar informes de búsqueda (#920): compara dos exportaciones CSV y explica en llano qué
  páginas pierden clics, cuáles se ven mucho y se pulsan poco y cuáles compiten entre sí. Las
  reglas son del daemon; los textos y el orden, de search-report.ts. Los archivos y el resultado
  solo viven en memoria mientras la vista está abierta: ni se guardan ni van al chat.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from './api';
  import { csvBytes, decodeCsv, formatKiB, plural } from './contacts-review';
  import {
    CONTENT_COLUMN, CONTENT_TITLE, DECLINE_CLICKS, DECLINE_PERCENT, DEFAULT_SMALL_SAMPLE, DEFAULT_VOLUME, MAX_SEARCH_REPORT_BYTES, SEARCH_FILTERS, SEARCH_ORDERS,
    amount, clicksChange, clicksPerHundred, competitionKnown, figure, filterComparisons, flagged, groupCompetition, orderComparisons, reportContent, rowName, searchReportProblem,
    searchSizeProblem, searchSummary, segmentLabel, shortList, signals, thresholdProblem, truncationNotice,
    type SearchEvaluation, type SearchFilter, type SearchOrder, type SearchPeriod,
  } from './search-report';

  let { onclose }: { onclose: () => void } = $props();

  type Slot = { name: string; csv: string; bytes: number; note: string; token: number };
  type Period = SearchPeriod;
  const PERIODS: Period[] = ['previous', 'current'];
  const TITLES: Record<Period, string> = { previous: 'Periodo anterior', current: 'Periodo actual' };
  const HELP: Record<Period, string> = { previous: 'El de antes, con el que se compara.', current: 'El más reciente.' };
  const empty = (): Slot => ({ name: '', csv: '', bytes: 0, note: '', token: 0 });

  let slots = $state<Record<Period, Slot>>({ previous: empty(), current: empty() });
  let smallSample = $state<number | null>(DEFAULT_SMALL_SAMPLE);
  let volume = $state<number | null>(DEFAULT_VOLUME);
  let result = $state<SearchEvaluation | null>(null);
  /** Umbral con el que se calculó `result`. */
  let usedVolume = $state(DEFAULT_VOLUME);
  let filter = $state<SearchFilter>('flagged');
  let order = $state<SearchOrder>('priority');
  let allCompetition = $state(false);
  /** Sube con cada cambio de los datos: una respuesta que llega tarde es de otros y se descarta. */
  let version = 0;
  let busy = $state(false);
  let notice = $state('');
  let error = $state('');
  /** Archivos a los que se refiere `error`: su ficha lo marca. */
  let faulty = $state<Period[]>([]);
  /** Hay un problema con los umbrales: se marca al intentar evaluar. */
  let checked = $state(false);
  let reads = 0;

  let heading: HTMLElement | undefined = $state();
  let resultHeading: HTMLElement | undefined = $state();
  let listHeading: HTMLElement | undefined = $state();
  let competitionHeading: HTMLElement | undefined = $state();
  let inputs = $state<Record<Period, HTMLInputElement | undefined>>({ previous: undefined, current: undefined });
  let smallInput: HTMLInputElement | undefined = $state();
  let volumeInput: HTMLInputElement | undefined = $state();

  const COMPETITION_SHOWN = 5;
  const bytes = $derived(slots.previous.bytes + slots.current.bytes);
  const tooBig = $derived(searchSizeProblem(bytes));
  const loaded = $derived(PERIODS.some((period) => slots[period].name));
  const smallProblem = $derived(checked ? thresholdProblem(smallSample) : null);
  const volumeProblem = $derived(checked ? thresholdProblem(volume) : null);

  const comparisons = $derived(result?.report.comparisons ?? []);
  const counts = $derived(Object.fromEntries(
    SEARCH_FILTERS.map(({ id }) => [id, filterComparisons(comparisons, id).length]),
  ) as Record<SearchFilter, number>);
  /** Con todo el cupo señalado puede haber más de las que se cuentan. */
  const partial = $derived(!!result && result.report.total_comparisons > comparisons.length && comparisons.every(flagged));
  const shown = $derived(orderComparisons(filterComparisons(comparisons, filter), order));
  const competition = $derived(result ? groupCompetition(result.report.possible_internal_competition) : []);
  const content = $derived(result ? reportContent(result) : 'both');
  const truncated = $derived(result ? truncationNotice(result) : null);
  /** Nada llega al mínimo de apariciones: solo se sabe si están todas las filas. */
  const nothingSeen = $derived(!!result && usedVolume > 0 && result.report.total_comparisons === comparisons.length
    && comparisons.length > 0 && !comparisons.some((row) => (row.current.impressions ?? 0) >= usedVolume));

  async function focusAfterChange(target: () => HTMLElement | null | undefined) {
    await tick();
    target()?.focus();
  }
  onMount(() => { heading?.focus(); });

  /** Los datos cambian: retira lo que hablaba de los anteriores, incluida una evaluación en curso. */
  function invalidate() {
    const pending = busy || !!result;
    version++;
    busy = false;
    result = null;
    error = '';
    faulty = [];
    notice = pending ? 'Has cambiado los datos. Pulsa «Comparar» para ver el resultado nuevo.' : '';
  }

  async function load(event: Event, period: Period) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    invalidate();
    // La lectura es de este hueco: si se intercambian los periodos mientras tanto, va con él.
    slots[period] = { ...empty(), name: file.name, bytes: file.size, token: ++reads };
    const { token } = slots[period];
    const place = () => PERIODS.find((candidate) => slots[candidate].token === token);
    // Así se puede volver a elegir el mismo archivo tras corregirlo.
    const drop = (problem: string) => {
      const now = place();
      if (!now) return;
      slots[now] = empty();
      notice = '';
      error = problem;
    };
    try {
      if (file.size > MAX_SEARCH_REPORT_BYTES) {
        // Un archivo que por sí solo no cabe ni se lee.
        drop(`«${file.name}» ocupa ${formatKiB(file.size)} y el máximo es ${formatKiB(MAX_SEARCH_REPORT_BYTES)} entre los dos. Exporta un periodo más corto o menos filas.`);
        return;
      }
      const raw = new Uint8Array(await file.arrayBuffer());
      if ((raw[0] === 0xff && raw[1] === 0xfe) || (raw[0] === 0xfe && raw[1] === 0xff)) {
        drop(`«${file.name}» está en un formato de Excel que no se puede leer aquí. Guárdalo como «CSV UTF-8».`);
        return;
      }
      const decoded = decodeCsv(raw);
      if (!decoded.text.replace(/^﻿/, '').trim()) {
        drop(`«${file.name}» está vacío.`);
        return;
      }
      const now = place();
      if (!now) return;
      slots[now] = {
        name: file.name, csv: decoded.text, bytes: csvBytes(decoded.text), token,
        note: decoded.warning ? 'Guardado con el formato antiguo de Excel. Si luego ves tildes raras, guárdalo como «CSV UTF-8».' : '',
      };
      const other = now === 'previous' ? 'current' : 'previous';
      notice = slots[other].csv ? `Ya están los dos archivos${slots[other].name === file.name ? ' y se llaman igual: comprueba que cada uno es de su periodo' : ''}. Pulsa «Comparar».` : `Cargado en «${TITLES[now]}». Falta el otro periodo.`;
    } catch {
      drop(`No se ha podido leer «${file.name}».`);
    } finally {
      input.value = '';
    }
  }

  function remove(period: Period) {
    invalidate();
    slots[period] = empty();
    notice = `Has quitado el archivo de «${TITLES[period]}».`;
    void focusAfterChange(() => inputs[period]);
  }

  function swap() {
    invalidate();
    slots = { previous: slots.current, current: slots.previous };
    notice = `Intercambiados. Anterior: ${slots.previous.name || 'sin archivo'}. Actual: ${slots.current.name || 'sin archivo'}.`;
  }

  /** Lo que impide comparar y dónde se arregla. */
  function problem(): { text: string; at: HTMLElement | undefined } | null {
    for (const period of PERIODS) {
      if (!slots[period].name) return { text: `Falta el archivo del ${TITLES[period].toLowerCase()}.`, at: inputs[period] };
      if (!slots[period].csv) return { text: `«${slots[period].name}» todavía se está leyendo.`, at: undefined };
    }
    if (tooBig) return { text: tooBig, at: inputs.current };
    if (slots.previous.csv === slots.current.csv) {
      return { text: 'Los dos archivos tienen exactamente lo mismo. Elige otro para uno de los periodos.', at: inputs.current };
    }
    if (thresholdProblem(volume)) return { text: 'Revisa el número de «Se ve mucho».', at: volumeInput };
    if (thresholdProblem(smallSample)) return { text: 'Revisa el número de «Pocos datos».', at: smallInput };
    return null;
  }

  async function run() {
    if (busy) return;
    checked = true;
    const blocked = problem();
    if (blocked) {
      error = blocked.text;
      notice = '';
      blocked.at?.focus();
      return;
    }
    const sent = ++version;
    const volumeSent = volume!;
    busy = true;
    result = null;
    error = '';
    faulty = [];
    notice = '';
    try {
      const reply = await api.evaluateSearchReport({
        previous: { name: slots.previous.name, csv: slots.previous.csv },
        current: { name: slots.current.name, csv: slots.current.csv },
        smallSample: smallSample!, volume: volumeSent,
      });
      if (sent !== version) return;
      result = reply;
      usedVolume = volumeSent;
      order = 'priority';
      allCompetition = false;
      filter = reply.report.comparisons.some(flagged) ? 'flagged' : 'all';
      notice = searchSummary(reply);
      void focusAfterChange(() => resultHeading);
    } catch (reason) {
      if (sent !== version) return;
      ({ text: error, periods: faulty } = searchReportProblem(reason));
    } finally {
      if (sent === version) busy = false;
    }
  }

  function clear() {
    invalidate();
    slots = { previous: empty(), current: empty() };
    smallSample = DEFAULT_SMALL_SAMPLE;
    volume = DEFAULT_VOLUME;
    checked = false;
    notice = 'Se han quitado los archivos y el resultado.';
    void focusAfterChange(() => heading);
  }

  /** Del resumen a la lista, ya filtrada. */
  function show(next: SearchFilter) {
    filter = next;
    void focusAfterChange(() => listHeading);
  }
</script>

{#snippet icon(d: string, size = 18)}
  <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path {d} /></svg>
{/snippet}

<section class="search-report" aria-labelledby="search-report-heading">
  <header>
    <h3 id="search-report-heading" tabindex="-1" bind:this={heading}>Evaluar informes de búsqueda</h3>
    <button class="btn quiet" type="button" onclick={onclose}>Cerrar</button>
  </header>
  <p class="lead">Compara cómo aparecía tu web en Google en dos periodos y mira qué conviene revisar.</p>

  <div class="files">
    {#each PERIODS as period (period)}
      {@const slot = slots[period]}
      <div class="slot" class:full={!!slot.name} class:wrong={faulty.includes(period)}>
        <p class="period" id="search-{period}-title">{TITLES[period]}</p>
        {#if slot.name}
          <p class="name">{slot.name}</p>
          <p class="hint">{slot.csv ? formatKiB(slot.bytes) : 'Leyendo…'}</p>
          {#if faulty.includes(period)}<p class="hint bad" id="search-{period}-wrong">Aquí está el problema. Mira el aviso de abajo.</p>{/if}
          {#if slot.note}<p class="hint">{slot.note}</p>{/if}
        {:else}
          <p class="hint">{HELP[period]}</p>
        {/if}
        <div class="slot-actions">
          <!-- El campo real sigue ahí para el teclado y el lector; el nombre lo enseña la ficha, que
               también vale tras intercambiar. -->
          <label class="btn pick">
            <input id="search-{period}-file" type="file" accept=".csv,text/csv" bind:this={inputs[period]}
              aria-invalid={faulty.includes(period)} aria-describedby="search-{period}-title{faulty.includes(period) ? ` search-${period}-wrong` : ''}" onchange={(event) => load(event, period)} />
            {slot.name ? 'Cambiar' : 'Elegir archivo CSV'}
          </label>
          {#if slot.name}
            <button class="btn quiet" type="button" aria-label="Quitar {slot.name} del {TITLES[period].toLowerCase()}" onclick={() => remove(period)}>Quitar</button>
          {/if}
        </div>
      </div>
      {#if period === 'previous'}
        <button class="swap" type="button" disabled={!loaded} aria-label="Intercambiar los periodos" title="Intercambiar los periodos" onclick={swap}>
          {@render icon('M7 8h13l-4-4M17 16H4l4 4', 20)}
        </button>
      {/if}
    {/each}
  </div>
  <details class="help">
    <summary>¿Qué archivos necesito?</summary>
    <p>La descarga normal de Search Console, una vez por cada periodo:</p>
    <ol>
      <li>Abre <b>Rendimiento</b> y elige las fechas del periodo.</li>
      <li>Pulsa <b>Exportar</b> y luego <b>CSV</b>. Se descarga un archivo zip.</li>
      <li>Ábrelo y saca <b>Consultas.csv</b>, para ver búsquedas, o <b>Páginas.csv</b>, para ver páginas de tu web.</li>
      <li>Repítelo con el otro periodo, de la misma duración, y elige <b>el mismo archivo</b> en los dos.</li>
    </ol>
    <p>Los dos se llamarán igual: cámbiales el nombre para no confundirlos. Entre los dos, hasta {formatKiB(MAX_SEARCH_REPORT_BYTES)}.</p>
    <p>Si tienes un informe con la búsqueda y la página en cada fila, también vale, y además dice qué páginas tuyas compiten entre sí.</p>
  </details>

  <fieldset>
    <legend>Qué se considera importante</legend>
    <div class="field">
      <label for="search-report-volume">«Se ve mucho» a partir de</label>
      <span class="number"><input class="input" id="search-report-volume" type="number" min="0" step="1" inputmode="numeric" bind:this={volumeInput}
        aria-invalid={!!volumeProblem} aria-describedby="search-report-volume-hint" bind:value={volume} oninput={invalidate} /> veces</span>
      <p class="hint" class:bad={!!volumeProblem} id="search-report-volume-hint">{volumeProblem
        ?? 'Veces que salió en Google. Desde ahí se mira si se pulsa menos de la mitad de lo habitual. Con 0 no se mira.'}</p>
    </div>
    <div class="field">
      <label for="search-report-small">«Pocos datos» por debajo de</label>
      <span class="number"><input class="input" id="search-report-small" type="number" min="0" step="1" inputmode="numeric" bind:this={smallInput}
        aria-invalid={!!smallProblem} aria-describedby="search-report-small-hint" bind:value={smallSample} oninput={invalidate} /> veces</span>
      <p class="hint" class:bad={!!smallProblem} id="search-report-small-hint">{smallProblem
        ?? 'Con tan pocas apariciones, un cambio puede ser casualidad: no se avisa de caídas.'}</p>
    </div>
  </fieldset>

  <div class="actions">
    <!-- No se desactiva al trabajar: perdería el foco. -->
    <button class="btn primary" type="button" onclick={run} aria-disabled={busy} aria-busy={busy}>{busy ? 'Comparando…' : 'Comparar'}</button>
    {#if loaded}<button class="btn quiet" type="button" onclick={clear}>Empezar de cero</button>{/if}
    <span class="hint private">Se hace en este equipo. No se guarda ni se envía al chat.</span>
  </div>
  {#if tooBig && !error}<p class="problem" role="alert">{tooBig}</p>{/if}
  {#if error}<p class="problem" role="alert">{error}</p>{/if}
  <!-- Siempre presente: una región viva que nace con el texto no se anuncia. -->
  <p class="status" role="status">{notice}</p>

  {#if result}
    <section class="result" aria-labelledby="search-report-result-heading">
      <h4 id="search-report-result-heading" tabindex="-1" bind:this={resultHeading}>Qué ha pasado</h4>
      {#if !comparisons.length}
        <p>Los archivos no tienen ninguna fila que comparar.</p>
      {:else}
        <div class="cards">
          <button class="card decline" type="button" disabled={!counts.decline} onclick={() => show('decline')}>
            <strong>{amount(counts.decline)}{partial && counts.decline ? ' o más' : ''}</strong>
            <span class="card-title">{counts.decline === 1 ? 'pierde clics' : 'pierden clics'}</span>
            <span class="hint">Al menos {DECLINE_CLICKS} clics y un {DECLINE_PERCENT} % menos que antes.</span>
          </button>
          <button class="card ignored" type="button" disabled={!counts.ignored} onclick={() => show('ignored')}>
            {#if usedVolume === 0}
              <strong>—</strong>
              <span class="card-title">se ven mucho y se pulsan poco</span>
              <span class="hint">No se ha mirado: has puesto 0 en «Se ve mucho».</span>
            {:else}
              <strong>{amount(counts.ignored)}{partial && counts.ignored ? ' o más' : ''}</strong>
              <span class="card-title">{counts.ignored === 1 ? 'se ve mucho y se pulsa poco' : 'se ven mucho y se pulsan poco'}</span>
              <span class="hint">{counts.ignored ? 'Quizá el título o el texto que enseña Google no invitan a entrar.' : 'Ninguna con el número que has puesto.'}</span>
            {/if}
          </button>
          <button class="card compete" type="button" disabled={!competition.length} onclick={() => competitionHeading?.focus()}>
            {#if competitionKnown(result)}
              <strong>{amount(competition.length)}</strong>
              <span class="card-title">{competition.length === 1 ? 'búsqueda con páginas que compiten' : 'búsquedas con páginas que compiten'}</span>
              <span class="hint">Varias páginas tuyas salen para lo mismo.</span>
            {:else}
              <strong aria-hidden="true">—</strong>
              <span class="card-title">páginas que compiten</span>
              <span class="hint">Con este archivo no se puede saber: haría falta uno con la búsqueda y la página en cada fila.</span>
            {/if}
          </button>
        </div>
        <p class="hint">Son pistas para revisar, no conclusiones.</p>

        {#if truncated || nothingSeen || result.unevaluated_segments.length}
          <ul class="notes">
            {#if truncated}<li>{truncated}</li>{/if}
            {#if nothingSeen}
              <li>Ninguna fila llega a {amount(usedVolume)} apariciones, así que no se ha podido buscar cuáles se ven mucho y se pulsan poco. Prueba con un número más bajo.</li>
            {/if}
            {#if result.unevaluated_segments.length}
              {@const places = result.unevaluated_segments.map(segmentLabel).filter(Boolean)}
              <li>
                {places.length ? `En ${shortList(places)} no` : 'No'} se ha podido mirar qué se ve mucho y se pulsa poco: hacen falta al menos
                3 filas con {amount(usedVolume)} apariciones o más para saber qué es lo habitual.
              </li>
            {/if}
          </ul>
        {/if}

        <div class="list-head">
          <h5 id="search-report-list" tabindex="-1" bind:this={listHeading}>{CONTENT_TITLE[content]}</h5>
          <label for="search-report-order">Ordenar por</label>
          <select id="search-report-order" bind:value={order}>
            {#each SEARCH_ORDERS as option (option.id)}<option value={option.id}>{option.label}</option>{/each}
          </select>
        </div>
        <div class="filters" role="group" aria-label="Mostrar">
          {#each SEARCH_FILTERS as option (option.id)}
            {#if counts[option.id] || option.id === filter || option.id === 'flagged'}
              <button type="button" aria-pressed={filter === option.id} onclick={() => (filter = option.id)}>{option.label} <span>{amount(counts[option.id])}</span></button>
            {/if}
          {/each}
        </div>

        {#if shown.length}
          <!-- En estrecho cada fila es una ficha: con roles explícitos sigue siendo una tabla para el lector. -->
          <div class="table" role="table" aria-labelledby="search-report-list" aria-rowcount={shown.length + 1}>
            <div class="row head" role="row">
              <span role="columnheader">{CONTENT_COLUMN[content]}</span>
              <span role="columnheader">Clics</span>
              <span role="columnheader">Veces que salió</span>
              <span role="columnheader">Clics por cada 100 veces</span>
            </div>
            {#each shown as row (JSON.stringify([row.key.query, row.key.page, row.key.device, row.key.country]))}
              {@const place = segmentLabel(row.key)}
              {@const name = rowName(row)}
              <div class="row" role="row">
                <div role="rowheader" class="what">
                  <strong class="query">{name.title}</strong>
                  {#if name.page !== null}<span class="address">{name.page}</span>{/if}
                  {#if place}<span class="hint">{place}</span>{/if}
                  {#each signals(row) as signal (signal.kind)}
                    <span class="signal {signal.kind}"><b>{signal.title}.</b> {signal.text}</span>
                  {/each}
                </div>
                <div role="cell"><span class="label" aria-hidden="true">Clics</span>
                  <span class="values">{@render period(figure(row.previous, row.previous.clicks), figure(row.current, row.current.clicks))}</span>
                  {#if clicksChange(row)}<span class="hint">{clicksChange(row)}</span>{/if}</div>
                <div role="cell"><span class="label" aria-hidden="true">Veces que salió</span>
                  <span class="values">{@render period(figure(row.previous, row.previous.impressions), figure(row.current, row.current.impressions))}</span></div>
                <div role="cell"><span class="label" aria-hidden="true">Clics por cada 100 veces</span>
                  <span class="values">{@render period(clicksPerHundred(row.previous), clicksPerHundred(row.current))}</span></div>
              </div>
            {/each}
          </div>
        {:else}
          <p class="nothing">{filter === 'flagged' ? 'Nada que revisar con estos números. Puedes ver todas las filas o bajar los límites de arriba.' : 'No hay filas de este tipo.'}</p>
        {/if}

        {#if competition.length}
          {@const visible = allCompetition ? competition : competition.slice(0, COMPETITION_SHOWN)}
          <h5 tabindex="-1" bind:this={competitionHeading}>Páginas que compiten por la misma búsqueda</h5>
          <p class="hint">Google enseña varias páginas tuyas para lo mismo y pueden quitarse clics. Mira si conviene dejar una como principal.</p>
          <ul class="competition">
            {#each visible as group, index (index)}
              <li>
                <strong class="query">{group.query}</strong>
                <ul>{#each group.pages as page (page)}<li class="address">{page}</li>{/each}</ul>
                {#if group.segments.length}<span class="hint">{shortList(group.segments)}</span>{/if}
              </li>
            {/each}
          </ul>
          {#if competition.length > COMPETITION_SHOWN}
            <button class="btn quiet more" type="button" aria-expanded={allCompetition} onclick={() => (allCompetition = !allCompetition)}>
              {allCompetition ? 'Ver menos' : `Ver las ${amount(competition.length)}`}
            </button>
          {/if}
        {/if}
      {/if}
    </section>
  {/if}
</section>

{#snippet period(before: string, after: string)}
  <span><span class="sr">Antes:</span> {before}</span>
  <span class="to" aria-hidden="true">→</span>
  <b><span class="sr">Ahora:</span> {after}</b>
{/snippet}

<style>
  .search-report {
    container-type: inline-size;
    display: grid;
    gap: 16px;
    max-width: 960px;
    margin: 0 auto 20px;
  }
  .search-report > *, .result > * { min-width: 0; }
  header { display: flex; align-items: center; gap: 12px; }
  h3, h4, h5, p { margin: 0; }
  h3, h4, h5 { color: var(--text-strong); }
  h3 { margin-right: auto; font-size: 20px; }
  h4 { font-size: 18px; }
  h5 { font-size: 16px; }
  :is(h3, h4, h5):focus-visible { outline-offset: 4px; border-radius: 4px; }
  .lead { color: var(--soft); max-width: 80ch; line-height: 1.5; }
  .hint { color: var(--muted); font-size: 13px; line-height: 1.45; }
  .hint.bad { color: var(--red); }

  .files { display: grid; grid-template-columns: 1fr auto 1fr; align-items: center; gap: 10px; }
  .slot {
    display: flex;
    flex-direction: column;
    align-self: stretch;
    gap: 4px;
    min-width: 0;
    padding: 16px;
    border: 1.5px dashed var(--control-line);
    border-radius: var(--r-3);
  }
  .slot.full { border: 1.5px solid var(--line); background: var(--surface); }
  .slot.wrong { border: 1.5px solid var(--red); }
  .period { font-weight: 800; color: var(--text-strong); }
  .name { overflow-wrap: anywhere; }
  .slot-actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: auto; padding-top: 10px; }
  .pick { position: relative; }
  .pick input { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: pointer; }
  .pick:focus-within { outline: 2px solid var(--cyan); outline-offset: 2px; }
  .btn[aria-disabled='true'] { opacity: 0.6; cursor: default; }
  .swap {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border: 1px solid var(--line);
    border-radius: 50%;
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
    transition: border-color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .swap:hover:not(:disabled) { border-color: var(--control-line); }
  .swap:active:not(:disabled) { transform: rotate(180deg); }
  .swap:disabled { opacity: 0.45; cursor: default; }
  .help summary { width: fit-content; min-height: 32px; align-content: center; color: var(--soft); font-size: 14px; cursor: pointer; }
  .help p { max-width: 70ch; margin-top: 6px; color: var(--soft); font-size: 14px; line-height: 1.5; }

  .help ol { max-width: 70ch; margin: 6px 0 0; padding-left: 22px; color: var(--soft); font-size: 14px; line-height: 1.6; }
  .help b { color: var(--text-strong); }

  fieldset { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; min-width: 0; margin: 0; padding: 0; border: 0; }
  legend { padding: 0; margin-bottom: 10px; font-weight: 800; color: var(--text-strong); }
  .field { gap: 6px; }
  .field label { font-size: 14px; }
  .number { display: flex; align-items: center; gap: 8px; color: var(--soft); font-size: 14px; }
  .number input { width: 8.5em; }
  .number input[aria-invalid='true'] { border-color: var(--red); }

  .actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .actions .btn { min-height: 44px; }
  .private { margin-left: 4px; }
  .problem { padding: 12px 16px; border-radius: var(--r-2); background: var(--error-bg); color: var(--error-text); line-height: 1.5; overflow-wrap: anywhere; }
  .status { color: var(--soft); font-size: 14px; }
  .status:empty { position: absolute; }

  .result { display: grid; gap: 14px; padding-top: 20px; border-top: 1px solid var(--line); animation: arrive var(--t-3) var(--ease-out); }
  @keyframes arrive { from { transform: translateY(10px); } }
  .cards { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
  .card {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding: 16px 18px;
    border-radius: var(--r-3);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: border-color var(--t-1), transform var(--t-2) var(--ease-spring);
  }
  .card:hover:not(:disabled) { border-color: var(--control-line); }
  .card:active:not(:disabled) { transform: scale(0.98); }
  .card:disabled { cursor: default; background: transparent; }
  .card strong { font-size: 28px; line-height: 1.2; font-weight: 800; color: var(--text-strong); font-variant-numeric: tabular-nums; }
  .card:not(:disabled).decline strong { color: var(--red); }
  .card:not(:disabled).ignored strong { color: var(--yellow); }
  .card-title { font-weight: 700; }
  .card .hint { margin-top: 4px; }
  .notes { display: grid; gap: 8px; margin: 0; padding: 12px 16px; border-radius: var(--r-2); background: var(--warning-wash); list-style: none; font-size: 14px; line-height: 1.5; overflow-wrap: anywhere; }

  .list-head { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; margin-top: 10px; }
  .list-head h5 { margin-right: auto; }
  .list-head label { color: var(--soft); font-size: 14px; }
  .list-head select { width: auto; min-height: 36px; border-radius: 10px; font-size: 14px; }
  .filters { display: flex; flex-wrap: wrap; gap: 6px; }
  .filters button {
    min-height: 34px;
    padding: 4px 14px;
    border: 1px solid var(--line);
    border-radius: 999px;
    background: transparent;
    color: var(--soft);
    font-size: 13.5px;
    font-weight: 700;
    cursor: pointer;
    transition: border-color var(--t-1), background var(--t-1), color var(--t-1);
  }
  .filters button:hover { border-color: var(--control-line); }
  .filters button[aria-pressed='true'] { border-color: var(--blue); background: var(--surface); color: var(--text-strong); }
  .filters span { margin-left: 4px; color: var(--muted); font-variant-numeric: tabular-nums; }

  .table { border: 1px solid var(--line); border-radius: var(--r-3); overflow: hidden; }
  .row { display: grid; grid-template-columns: minmax(0, 1fr) 145px 165px 150px; gap: 4px 16px; padding: 14px 18px; border-top: 1px solid var(--line); }
  .row > * { min-width: 0; }
  .row.head { padding-block: 10px; border-top: 0; background: var(--bg-dark); color: var(--soft); font-size: 13px; font-weight: 700; }
  .row [role='cell'] { display: flex; flex-direction: column; gap: 2px; }
  .what { display: flex; flex-direction: column; align-items: flex-start; gap: 3px; }
  .query { color: var(--text-strong); font-weight: 800; overflow-wrap: anywhere; }
  .address { color: var(--soft); font-size: 13.5px; overflow-wrap: anywhere; }
  .signal { margin-top: 4px; padding-left: 10px; border-left: 3px solid var(--line); font-size: 14px; line-height: 1.4; }
  .signal.decline { border-color: var(--red); }
  .signal.ignored { border-color: var(--yellow); }
  .signal.small { color: var(--soft); }
  .values { display: flex; flex-wrap: wrap; gap: 0 6px; font-size: 15px; font-variant-numeric: tabular-nums; }
  .values > span { color: var(--muted); }
  .values b { color: var(--text-strong); }
  .label { display: none; color: var(--muted); font-size: 12.5px; }
  .nothing { padding: 20px; border: 1px dashed var(--line); border-radius: var(--r-3); color: var(--soft); }

  .competition { display: grid; gap: 8px; margin: 0; padding: 0; list-style: none; }
  .competition > li { padding: 14px 18px; border-radius: var(--r-3); background: var(--surface); }
  .competition ul { margin: 6px 0; padding-left: 1.2em; }
  .more { justify-self: start; }
  .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }

  @container (max-width: 640px) {
    .files, fieldset, .cards { grid-template-columns: minmax(0, 1fr); }
    .swap { justify-self: center; rotate: 90deg; }
    .row { grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 12px; }
    .row.head { position: absolute; width: 1px; height: 1px; padding: 0; overflow: hidden; clip: rect(0 0 0 0); }
    .row.head + .row { border-top: 0; }
    .what { grid-column: 1 / -1; }
    .label { display: block; }
    .list-head h5 { flex-basis: 100%; }
    .private { flex-basis: 100%; margin: 0; }
  }
  @media (prefers-reduced-motion: reduce) {
    .result { animation: none; }
  }
</style>
