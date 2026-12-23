<!-- Corregir un contacto en su sitio (#916): datos, baja y permiso, y puesto. Cada cambio vale al momento. -->
<script lang="ts">
  import { tick } from 'svelte';
  import { guardDecisions } from './decision-guard';
  import {
    FIELDS, FIELD_LABELS, INTERESTS, correctField, describe, drop, exclusionsOf, fieldCorrection, fileSays, keyOf, moveContact, originalValue, parseDate, parseInterest, put,
    reasonProblem, rowList, type ContactsTable, type Correction, type Corrections, type Evaluation, type Field, type PersonRow,
  } from './contacts-corrections';

  let { table, corrections, evaluation, person, onchange, onclose, onshow }: {
    table: ContactsTable;
    corrections: Corrections;
    evaluation: Evaluation;
    person: PersonRow;
    /** `key`: cambios seguidos de lo mismo cuentan como uno al deshacer. */
    onchange: (next: Corrections, said: string, key?: string) => void;
    onclose: () => void;
    onshow: (row: number) => void;
  } = $props();

  const uid = $derived(`contact-${person.row}`);
  let box: HTMLElement | undefined = $state();
  let dateProblem = $state('');

  const fields = $derived(FIELDS.map((field) => {
    const own = fieldCorrection(corrections, person.rows, field);
    const original = originalValue(table, own?.row ?? person.row, field);
    const value = own?.value ?? originalValue(table, person.row, field);
    // «alto» y «high» son «Alto»: se elige en la lista, sin contarlo como un cambio.
    const level = field === 'interest' ? parseInterest(value) : null;
    return { field, own, original, value: level === null ? value : INTERESTS[level] };
  }));
  function correct(field: Field, input: HTMLInputElement | HTMLSelectElement) {
    if (field === 'date') {
      dateProblem = (input.value && !parseDate(input.value)) || (input as HTMLInputElement).validity.badInput ? 'Escribe la fecha completa: año, mes y día.' : '';
      if (dateProblem) return;
    }
    const next = correctField(table, corrections, person, field, input.value);
    onchange(next, `Fila ${person.row}, corregido: ${FIELD_LABELS[field].toLowerCase()}.`, `${field}:${person.row}`);
  }
  async function undo(correction: Correction, focus: string) {
    onchange(drop(corrections, keyOf(correction)), `Deshecho: ${describe(table, correction)}.`);
    await tick();
    box?.querySelector<HTMLElement>(focus)?.focus();
  }

  // Baja y permiso. Solo se pregunta por lo que falta en las filas de este contacto.
  type Clear = Extract<Correction, { kind: 'clear' }>;
  const clears = $derived([...evaluation.active.values()].filter((item): item is Clear => item.kind === 'clear' && item.rows.some((row) => person.rows.includes(row))));
  const mark = $derived([...corrections.values()].find((item) => item.kind === 'unsubscribe' && item.rows.some((row) => person.rows.includes(row))));
  const facts = $derived(person.rows.map((row) => evaluation.facts.get(row)!));
  const asks = $derived({
    unsubscribe: facts.some((item) => item.unsubscribe !== false || item.distrust),
    permission: facts.some((item) => item.permission !== true || item.distrust),
  });
  /** La causa no está en este contacto, sino en otra persona con el mismo correo. */
  const elsewhere = $derived(person.causeRows.length > 0 && !person.causeRows.some((row) => person.rows.includes(row)));
  /** Ya dijiste que queda fuera: para decir otra cosa, antes se deshace. */
  const declared = $derived(clears.some((item) => Object.keys(exclusionsOf(item)).length > 0));
  const canClear = $derived(!person.eligible && person.cause !== 'invalid_email' && !elsewhere && !mark && !declared);
  let answers = $state<{ unsubscribe?: 'yes' | 'no'; permission?: 'yes' | 'no' }>({});
  let reason = $state('');
  let clearProblem = $state('');
  const said = (column: 'unsubscribe' | 'permission') => `${fileSays(table, person.rows, column).replace('el archivo', 'El archivo').replace('decía', 'dice')}.`;
  async function saveClear(event: SubmitEvent) {
    event.preventDefault();
    const missing = !(asks.unsubscribe && answers.unsubscribe) && !(asks.permission && answers.permission);
    clearProblem = missing ? 'Elige una respuesta.' : reasonProblem(reason) ?? '';
    if (clearProblem) {
      await tick();
      box?.querySelector<HTMLElement>(missing ? 'input[type=radio]' : 'textarea')?.focus();
      return;
    }
    const answer = (value: 'yes' | 'no' | undefined) => (value === undefined ? undefined : value === 'yes');
    // Si ya se aclaró una parte de este mismo contacto, lo nuevo se suma.
    const before = clears.find((item) => item.rows.join() === person.rows.join());
    const why = reason.trim().replace(/\s+/g, ' ');
    onchange(put(corrections, {
      ...before, kind: 'clear', rows: person.rows, reason: before && before.reason !== why ? `${before.reason}; ${why}` : why,
      ...(asks.unsubscribe && answers.unsubscribe ? { unsubscribe: answer(answers.unsubscribe) } : {}),
      ...(asks.permission && answers.permission ? { permission: answer(answers.permission) } : {}),
    }), `Fila ${person.row}: aclaración guardada.`);
    answers = {};
    reason = '';
    await tick();
    box?.querySelector<HTMLElement>('.verdict')?.focus();
  }
  async function markUnsubscribed() {
    onchange(put(corrections, { kind: 'unsubscribe', rows: person.rows }), `Fila ${person.row}: marcada como baja. Queda fuera de los aptos.`);
    await tick();
    box?.querySelector<HTMLElement>('.verdict')?.focus();
  }

  const pin = $derived([...corrections.values()].find((item) => item.kind === 'order' && person.rows.includes(item.row)));
  function move(input: HTMLInputElement) {
    const position = Math.min(Math.max(1, Math.trunc(Number(input.value) || person.position || 1)), evaluation.eligible);
    input.value = String(position);
    if (position !== person.position) onchange(moveContact(corrections, person, position), `Fila ${person.row}: ahora en el puesto ${position}.`, `order:${person.contact}`);
  }
  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.isComposing) return;
    event.stopPropagation();
    onclose();
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="editor appear" id="{uid}-editor" role="group" aria-label="Corregir la fila {person.row}" bind:this={box} onkeydown={keydown}>
  {#if person.rows.length > 1}<p class="hint">Este contacto reúne las {rowList(person.rows)}. Lo que corrijas vale para todas.</p>{/if}
  <div class="fields">
    {#each fields as { field, own: correction, original, value } (field)}
      <div class="field" class:wide={field === 'next'}>
        <label for="{uid}-{field}">{FIELD_LABELS[field]}</label>
        {#if field === 'interest'}
          <select id="{uid}-{field}" {value} onchange={(event) => correct(field, event.currentTarget)}>
            <option value="">Sin indicar</option>
            {#if value && !INTERESTS.includes(value)}<option {value}>{value}</option>{/if}
            {#each INTERESTS as option (option)}<option value={option}>{option}</option>{/each}
          </select>
        {:else if field === 'date'}
          <input id="{uid}-{field}" type="date" placeholder="AAAA-MM-DD" value={parseDate(value) ?? ''} aria-invalid={!!dateProblem}
            aria-describedby="{uid}-date-note" onchange={(event) => correct(field, event.currentTarget)} />
          <p class="note" id="{uid}-date-note">{dateProblem || (value && !parseDate(value) ? `El archivo dice «${value}», que no se reconoce.` : '')}</p>
        {:else}
          <input id="{uid}-{field}" type="text" autocomplete="off" maxlength="200" {value} onchange={(event) => correct(field, event.currentTarget)} />
        {/if}
        {#if correction}
          <p class="was"><span>Corregido. Antes: {original || 'vacío'}</span>
            <button class="undo" type="button" aria-label="Deshacer {FIELD_LABELS[field].toLowerCase()}" onclick={() => undo(correction, `#${uid}-${field}`)}>Deshacer</button></p>
        {/if}
      </div>
    {/each}
  </div>

  <div class="contactable">
    <p class="verdict" tabindex="-1"><strong class:good={person.eligible}>{person.eligible ? 'Se le puede escribir.' : 'No se le puede escribir.'}</strong> {person.reason}</p>
    {#if elsewhere}
      <p><button class="btn" type="button" onclick={() => onshow(person.causeRows[0])}>Ir a la fila {person.causeRows[0]}</button></p>
    {/if}
    {#each clears as clear (keyOf(clear))}
      <p class="was"><span>{clear.rows.join() === person.rows.join() ? '' : `${rowList(clear.rows).replace('f', 'F')}. `}{describe(table, clear)}</span>
        <button class="undo" type="button" aria-label="Deshacer la aclaración" onclick={() => undo(clear, '.verdict')}>Deshacer</button></p>
    {/each}
    {#if mark}
      <p class="was"><span>Marcada como baja por ti.</span>
        <button class="undo" type="button" aria-label="Deshacer la baja" onclick={() => undo(mark, '.verdict')}>Deshacer</button></p>
    {/if}
    {#if canClear}
      <form class="clear" onsubmit={saveClear} use:guardDecisions data-decision="clear:{person.contact}" novalidate>
        <p class="ask">¿Sabes algo que el archivo no dice? Acláralo solo para este contacto.</p>
        {#if asks.unsubscribe}
          <fieldset>
            <legend>¿Se ha dado de baja?</legend>
            <p class="hint">{said('unsubscribe')}</p>
            <label><input class="bare" type="radio" name="{uid}-unsubscribe" value="no" bind:group={answers.unsubscribe} /> No, sigue de alta</label>
            <label><input class="bare" type="radio" name="{uid}-unsubscribe" value="yes" bind:group={answers.unsubscribe} /> Sí, es baja</label>
          </fieldset>
        {/if}
        {#if asks.permission}
          <fieldset>
            <legend>¿Ha dado permiso?</legend>
            <p class="hint">{said('permission')}</p>
            <label><input class="bare" type="radio" name="{uid}-permission" value="yes" bind:group={answers.permission} /> Sí, lo dio</label>
            <label><input class="bare" type="radio" name="{uid}-permission" value="no" bind:group={answers.permission} /> No lo ha dado</label>
          </fieldset>
        {/if}
        <div class="field wide">
          <label for="{uid}-reason">Cómo lo sabes (obligatorio)</label>
          <textarea id="{uid}-reason" rows="2" maxlength="300" bind:value={reason} aria-describedby="{uid}-clear-problem"></textarea>
        </div>
        <p class="problem" id="{uid}-clear-problem" role="alert">{clearProblem}</p>
        <button class="btn" type="submit">Guardar la aclaración</button>
      </form>
    {/if}
    {#if !mark && person.cause !== 'unsubscribed' && person.cause !== 'invalid_email'}
      <p><button class="btn danger" type="button" onclick={markUnsubscribed}>Marcar como baja</button></p>
    {/if}
  </div>

  {#if person.position}
    <div class="order">
      <label for="{uid}-position">Puesto</label>
      <input id="{uid}-position" type="number" inputmode="numeric" min="1" max={evaluation.eligible} value={person.position} onchange={(event) => move(event.currentTarget)} />
      <span class="hint">de {evaluation.eligible}</span>
      {#if pin}<button class="undo" type="button" aria-label="Deshacer el puesto" onclick={() => undo(pin, `#${uid}-position`)}>Volver al propuesto</button>{/if}
    </div>
  {/if}
  <div><button class="btn primary" type="button" onclick={onclose}>Listo</button></div>
</div>

<style>
  .editor { display: grid; grid-template-columns: minmax(0, 1fr); gap: 20px; padding: 6px 0 14px; }
  p { margin: 0; }
  .hint, .note { color: var(--soft); font-size: 13px; line-height: 1.45; }
  .note:empty, .problem:empty { display: none; }
  .fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(200px, 100%), 1fr)); gap: 14px; }
  .field { display: grid; align-content: start; gap: 5px; }
  .field > :is(input, select, textarea) { width: 100%; }
  .wide { grid-column: 1 / -1; }
  label, legend { color: var(--text-strong); font-size: 14px; font-weight: 700; }
  .was { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 10px; color: var(--soft); font-size: 13px; line-height: 1.45; overflow-wrap: anywhere; }
  .undo { min-height: 32px; padding: 0 6px; border: 0; border-radius: var(--r-1); background: none; color: var(--blue); font: inherit; font-size: 13px; font-weight: 700; cursor: pointer; }
  .undo:hover { background: var(--neutral-tint); }
  .contactable { display: grid; gap: 12px; padding-top: 18px; border-top: 1px solid var(--line); line-height: 1.5; }
  .verdict { font-size: 14.5px; overflow-wrap: anywhere; }
  .verdict:focus { outline: none; }
  .verdict strong { color: var(--red); }
  .verdict .good { color: var(--green); }
  .clear { display: grid; gap: 14px; justify-items: start; padding: 16px; border-radius: var(--r-2); background: var(--neutral-wash); }
  .clear .field { width: 100%; }
  .ask { color: var(--soft); font-size: 14px; }
  fieldset { display: grid; gap: 4px; min-width: 0; margin: 0; padding: 0; border: 0; }
  legend { padding: 0; }
  fieldset label { display: flex; align-items: center; gap: 9px; min-height: 32px; font-weight: 500; }
  fieldset input { flex: none; width: 16px; height: 16px; margin: 0; accent-color: var(--blue); }
  .problem { color: var(--red); font-size: 14px; font-weight: 700; }
  .order { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; }
  .order input { width: 92px; }
</style>
