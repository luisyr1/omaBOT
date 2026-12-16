<!--
  Editor de mascota (#544): forma, color, estilo, ojos y mirada, con «Sorpréndeme». Lo usa
  AgentEditor.svelte al crear y al editar un agente.

  Cada grupo son botones de opción nativos: Tab va de grupo en grupo y las flechas cambian la
  opción. Las muestras están quietas; solo se mueve la vista previa. La pequeña de aquí sale
  cuando la grande del editor no está al lado (editor estrecho).
-->
<script lang="ts">
  import Mascot from './Mascot.svelte';
  import {
    EYES,
    EYES_LABELS,
    GAZES,
    GAZE_LABELS,
    KINDS,
    KIND_LABELS,
    MATERIALS,
    MATERIAL_LABELS,
    type MascotShape,
  } from './mascot';
  import { describeLook, surprise, type EditedLook } from './mascotEdit';
  import { mascotThemeColor, MASCOT_COLORS, nearestColor } from './mascotPalette';
  import { skinState } from './skin';

  interface Props {
    look: EditedLook;
  }
  let { look = $bindable() }: Props = $props();

  interface Group {
    title: string;
    key: keyof MascotShape;
    values: readonly string[];
    labels: Record<string, string>;
  }
  const SHAPE: Group = { title: 'Forma', key: 'kind', values: KINDS, labels: KIND_LABELS };
  const OTHERS: Group[] = [
    { title: 'Estilo', key: 'material', values: MATERIALS, labels: MATERIAL_LABELS },
    { title: 'Ojos', key: 'eyes', values: EYES, labels: EYES_LABELS },
    { title: 'Mirada', key: 'gaze', values: GAZES, labels: GAZE_LABELS },
  ];

  /** El aspecto de ahora con un solo valor cambiado. */
  const withValue = (key: keyof MascotShape, value: string) => ({ ...look, [key]: value }) as EditedLook;

  const colorId = $derived(nearestColor(look.color).id);

  /** Intro en una opción enviaría el formulario: guardaría y cerraría el editor a medias. */
  function keepOpen(e: KeyboardEvent) {
    if (e.key === 'Enter') e.preventDefault();
  }

  /** Resultado de «Sorpréndeme», para los lectores de pantalla. */
  let said = $state('');
  function surpriseMe() {
    look = surprise(look);
    said = describeLook(look);
  }
</script>

{#snippet options(g: Group, size: number)}
  {#each g.values as v (v)}
    <label class="option">
      <input
        type="radio"
        name="mascot-{g.key}"
        value={v}
        checked={look[g.key] === v}
        onchange={() => (look = withValue(g.key, v))}
        onkeydown={keepOpen}
      />
      <span aria-hidden="true"><Mascot {...withValue(g.key, v)} still {size} pad={2} /></span>
      <span>{g.labels[v]}</span>
    </label>
  {/each}
{/snippet}

<section class="card">
  <div class="head">
    <span class="label">Mascota</span>
    <span class="mini" aria-hidden="true"><Mascot {...look} size={72} pad={2} /></span>
    <button type="button" class="btn" onclick={surpriseMe}>Sorpréndeme</button>
    <span class="sr-only" role="status">{said}</span>
  </div>

  <fieldset>
    <legend class="label">{SHAPE.title}</legend>
    <div class="shapes">{@render options(SHAPE, 54)}</div>
  </fieldset>

  <fieldset>
    <legend class="label">Color</legend>
    <div class="swatches">
      {#each MASCOT_COLORS as c (c.id)}
        <label class="swatch" style:background={mascotThemeColor(c, $skinState.theme?.tokens)} title={c.name}>
          <input
            type="radio"
            name="mascot-color"
            value={c.id}
            aria-label={c.name}
            checked={colorId === c.id}
            onchange={() => (look = { ...look, color: c.hex })}
            onkeydown={keepOpen}
          />
        </label>
      {/each}
    </div>
    <small class="hint">Se usa en la mascota y en las burbujas de sus respuestas.</small>
  </fieldset>

  {#each OTHERS as g (g.key)}
    <fieldset>
      <legend class="label">{g.title}</legend>
      <div class="row">{@render options(g, 34)}</div>
    </fieldset>
  {/each}
</section>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .head .btn {
    margin-left: auto;
  }
  fieldset {
    border: 0;
    margin: 14px 0 0;
    padding: 0;
    min-width: 0;
  }
  legend {
    padding: 0;
    margin-bottom: 8px;
  }
  .shapes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(84px, 1fr));
    gap: 8px;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .option {
    position: relative;
    display: flex;
    align-items: center;
    border-radius: 14px;
    border: 2px solid var(--line);
    background: var(--bg-dark);
    color: var(--soft);
    font-weight: 800;
    font-size: 13px;
  }
  .shapes .option {
    flex-direction: column;
    padding: 2px 0 8px;
  }
  .row .option {
    gap: 4px;
    padding: 2px 14px 2px 6px;
  }
  .option:hover {
    border-color: var(--control-line);
  }
  .option:has(input:checked) {
    border-color: var(--blue);
    background: var(--surface);
    color: var(--text-strong);
  }
  .swatches {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    margin-bottom: 8px;
  }
  .swatch {
    position: relative;
    width: 34px;
    height: 34px;
    border-radius: 50%;
  }
  .swatch:has(input:checked) {
    box-shadow:
      0 0 0 3px var(--surface-2),
      0 0 0 5px var(--text-strong);
  }
  /* El control nativo ocupa toda la opción, transparente: recibe el clic y el foco. */
  input {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .option:has(input:focus-visible) {
    outline: 2px solid var(--cyan);
    outline-offset: 2px;
  }
  /* Por fuera del anillo de «elegido»: el color con foco casi siempre es el elegido. */
  .swatch:has(input:focus-visible) {
    outline: 2px solid var(--cyan);
    outline-offset: 7px;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  /* Con la vista previa grande al lado (mismo corte que AgentEditor.svelte), sobra. */
  @container agent-editor (min-width: 960.01px) {
    .mini {
      display: none;
    }
  }
</style>
