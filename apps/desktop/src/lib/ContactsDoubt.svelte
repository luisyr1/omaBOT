<!-- Una duda cada vez: dos filas juntas y la pregunta de si son la misma persona (#916). -->
<script lang="ts">
  import { tick } from 'svelte';
  import { guardDecisions } from './decision-guard';
  import { FIELDS, FIELD_LABELS, pairProblem, type ContactsTable, type Corrections, type Doubt, type Evaluation } from './contacts-corrections';

  let { table, corrections, evaluation, ondecide }: {
    table: ContactsTable;
    corrections: Corrections;
    evaluation: Evaluation;
    ondecide: (doubt: Doubt, same: boolean) => void;
  } = $props();

  let index = $state(0);
  let problem = $state('');
  let heading: HTMLElement | undefined = $state();
  const doubts = $derived(evaluation.doubts);
  const at = $derived(Math.min(index, Math.max(0, doubts.length - 1)));
  const doubt = $derived(doubts[at]);
  const id = $derived(doubt ? `${doubt.first}-${doubt.second}` : '');

  const COMPARED = [['email', 'Correo'], ['name', 'Nombre'], ['company', 'Empresa'], ['unsubscribe', 'Baja'], ['permission', 'Permiso'],
    ...FIELDS.filter((field) => field !== 'name').map((field) => [field, FIELD_LABELS[field]] as const)] as const;
  const lines = $derived.by(() => {
    if (!doubt) return [];
    const [a, b] = [doubt.first, doubt.second].map((row) => table.byRow.get(row)!.cells);
    return COMPARED.flatMap(([column, label]) => {
      const cell = table.columns[column];
      if (cell === undefined) return [];
      const [first, second] = [a[cell]?.trim() ?? '', b[cell]?.trim() ?? ''];
      return first || second ? [{ label, first, second, differs: first.toLowerCase() !== second.toLowerCase() }] : [];
    });
  });
  const excluded = $derived(doubt ? [doubt.first, doubt.second].map((row) => evaluation.byRow.get(row)!).filter((row) => !row.eligible) : []);

  async function decide(same: boolean) {
    problem = pairProblem(table, corrections, doubt, same) ?? '';
    if (problem) return;
    ondecide(doubt, same);
    await tick();
    // Resuelta la última, el botón pulsado ya no está.
    if (!evaluation.doubts.length) heading?.focus();
  }
  function go(step: number) {
    problem = '';
    index = (at + step + doubts.length) % doubts.length;
  }
</script>

<section class="doubts" aria-labelledby="contacts-doubts-heading">
  <div class="head">
    <h5 id="contacts-doubts-heading" tabindex="-1" bind:this={heading}>{doubts.length ? '¿Son la misma persona?' : 'No quedan dudas por resolver'}</h5>
    {#if doubts.length > 1}
      <div class="turn">
        <span class="count">Duda {at + 1} de {doubts.length}</span>
        <button class="btn quiet" type="button" onclick={() => go(-1)}>Anterior</button>
        <button class="btn quiet" type="button" onclick={() => go(1)}>Siguiente</button>
      </div>
    {/if}
  </div>
  {#if doubt}
    <div class="card" data-decision={id} use:guardDecisions>
      <p class="hint">{doubt.kind === 'email'
        ? 'Tienen el mismo correo, pero algún dato no coincide.'
        : 'Tienen el mismo nombre y correos distintos. Solo se unen si tú lo dices.'}</p>
      {#key id}
        <table class="appear">
          <caption>Comparación de las filas {doubt.first} y {doubt.second}</caption>
          <thead><tr><td></td><th scope="col">Fila {doubt.first}</th><th scope="col">Fila {doubt.second}</th></tr></thead>
          <tbody>
            {#each lines as line (line.label)}
              <tr class:differs={line.differs}>
                <th scope="row">{line.label}{#if line.differs}<span class="sign">distinto</span>{/if}</th>
                <td>{line.first || '—'}</td><td>{line.second || '—'}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/key}
      {#if excluded.length}
        <p class="hint">{excluded.length === 1 ? `La fila ${excluded[0].row} está excluida` : 'Las dos filas están excluidas'}. Si las unes, el contacto entero queda fuera hasta que lo aclares.</p>
      {:else if doubt.kind === 'email'}
        <p class="hint">Si son distintas, saldrán como dos contactos con el mismo correo.</p>
      {/if}
      <div class="answers">
        <button class="btn" type="button" onclick={() => decide(true)}>Es la misma persona</button>
        <button class="btn" type="button" onclick={() => decide(false)}>Son distintas</button>
      </div>
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
    </div>
  {/if}
</section>

<style>
  .doubts, .card { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  .head { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; }
  h5, p { margin: 0; }
  h5 { margin-right: auto; color: var(--text-strong); font-size: 16px; }
  .turn { display: flex; align-items: center; margin-inline-end: -14px; }
  .count { margin-inline-end: 6px; color: var(--soft); font-size: 14px; font-variant-numeric: tabular-nums; }
  .card { padding: 18px; border-radius: var(--r-3); background: var(--surface); box-shadow: var(--edge), var(--lift-1); }
  .hint { color: var(--soft); font-size: 14px; line-height: 1.45; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; font-size: 14px; line-height: 1.4; }
  caption { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  th, td { padding: 7px 10px; text-align: start; vertical-align: top; overflow-wrap: anywhere; }
  th:first-child, td:first-child { width: 27%; padding-left: 0; }
  thead th { color: var(--text-strong); }
  tbody th { color: var(--soft); font-weight: 500; }
  tbody tr { border-top: 1px solid var(--line); }
  .differs td { background: var(--warning-wash); color: var(--text-strong); font-weight: 700; }
  .sign { display: block; color: var(--yellow); font-size: 12px; font-weight: 700; }
  @container (max-width: 640px) {
    .card { padding: 14px; }
    th, td { padding-inline: 6px; }
    th:first-child, td:first-child { width: 22%; }
    .turn { margin-inline: 0; }
    .turn .btn { padding-inline: 9px; }
  }
  .answers { display: grid; grid-template-columns: repeat(auto-fit, minmax(170px, 1fr)); gap: 10px; }
  .answers .btn { min-height: 44px; }
  .problem { padding: 10px 14px; border-radius: var(--r-2); background: var(--error-bg); color: var(--error-text); line-height: 1.5; }
</style>
