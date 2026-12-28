<!--
  Editor de mascota (#544): forma, color, rasgo, estilo, ojos y mirada, con «Sorpréndeme». Lo
  usa AgentEditor.svelte al crear y al editar un agente.

  Cada grupo son botones de opción nativos: Tab va de grupo en grupo y las flechas cambian la
  opción. Las muestras están quietas hasta que se tocan. La vista previa viva de aquí, con sus
  estados, sale cuando la grande del editor no está al lado (editor estrecho).
-->
<script lang="ts">
  import Mascot from './Mascot.svelte';
  import {
    ACCESSORIES,
    ACCESSORY_LABELS,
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
  import { describeLook, remark, surprise, type EditedLook } from './mascotEdit';
  import { mascotThemeColor, MASCOT_COLORS, nearestColor } from './mascotPalette';
  import { skinState } from './skin';
  import type { BotState } from './types';

  interface Props {
    look: EditedLook;
    disabled?: boolean;
  }
  let { look = $bindable(), disabled = false }: Props = $props();

  interface Group {
    title: string;
    key: keyof MascotShape;
    values: readonly string[];
    labels: Record<string, string>;
  }
  const SHAPE: Group = { title: 'Forma', key: 'kind', values: KINDS, labels: KIND_LABELS };
  const OTHERS: Group[] = [
    { title: 'Rasgo', key: 'accessory', values: ACCESSORIES, labels: ACCESSORY_LABELS },
    { title: 'Estilo', key: 'material', values: MATERIALS, labels: MATERIAL_LABELS },
    { title: 'Ojos', key: 'eyes', values: EYES, labels: EYES_LABELS },
    { title: 'Mirada', key: 'gaze', values: GAZES, labels: GAZE_LABELS },
  ];

  /** El aspecto de ahora con un solo valor cambiado. */
  function withValue(key: keyof MascotShape, value: string): EditedLook {
    const { accessory, ...rest } = look;
    // El rasgo de serie es no llevar nada puesto.
    if (key === 'accessory') return (value === 'none' ? rest : { ...rest, accessory: value }) as EditedLook;
    return { ...look, [key]: value } as EditedLook;
  }

  const TRY: [BotState, string][] = [
    ['idle', 'Reposo'],
    ['listening', 'Escuchando'],
    ['thinking', 'Pensando'],
    ['working', 'Trabajando'],
    ['waiting_approval', 'Espera tu ok'],
    ['blocked', 'En pausa'],
    ['error', 'Error'],
    ['celebrating', '¡Bien!'],
    ['sleeping', 'Durmiendo'],
  ];
  let trying = $state<BotState>('idle');

  const colorId = $derived(nearestColor(look.color).id);

  /** Intro en una opción enviaría el formulario: guardaría y cerraría el editor a medias. */
  function keepOpen(e: KeyboardEvent) {
    if (e.key === 'Enter') e.preventDefault();
  }

  /** Resultado de «Sorpréndeme», para los lectores de pantalla. */
  let said = $state('');
  let comment = $state('');
  function surpriseMe() {
    look = surprise(look);
    comment = remark(comment);
    said = `${describeLook(look)}. ${comment}`;
  }
</script>

{#snippet options(g: Group, size: number)}
  {#each g.values as v (v)}
    <label class="option">
      <input
        type="radio"
        {disabled}
        name="mascot-{g.key}"
        value={v}
        checked={(look[g.key] ?? 'none') === v}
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
    <h2>Mascota</h2>
    {#if comment}{#key comment}<span class="comment" aria-hidden="true">{comment}</span>{/key}{/if}
    <button type="button" class="btn" {disabled} onclick={surpriseMe}>Sorpréndeme</button>
    <span class="sr-only" role="status">{said}</span>
  </div>

  <div class="mini">
    <span class="stage" aria-hidden="true" style:--c={look.color}><Mascot {...look} state={trying} size={148} pad={16} /></span>
    <div class="chipset" role="group" aria-label="Probar estados en la vista previa">
      {#each TRY as [st, label] (st)}
        <button type="button" aria-pressed={trying === st} onclick={() => (trying = st)}>{label}</button>
      {/each}
    </div>
  </div>

  <fieldset>
    <legend class="label">{SHAPE.title}</legend>
    <div class="shapes">{@render options(SHAPE, 54)}</div>
  </fieldset>

  <fieldset>
    <legend class="label">Color</legend>
    <div class="swatches">
      {#each MASCOT_COLORS as c (c.id)}
        <label class="swatch" style:background={mascotThemeColor(c, $skinState.mascotTheme?.tokens)} title={c.name}>
          <input
            type="radio"
            {disabled}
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
  h2 {
    margin: 0;
    font-size: 17px;
    color: var(--text-strong);
  }
  .head .btn {
    margin-left: auto;
    flex: none;
  }
  .comment {
    color: var(--muted);
    font-size: 13px;
    animation: comment var(--t-3) var(--ease-out);
  }
  @keyframes comment {
    from {
      opacity: 0;
      transform: translateX(6px);
    }
  }
  .mini {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 8px 20px;
    margin-top: 8px;
  }
  .mini .stage {
    border-radius: 50%;
    background: radial-gradient(closest-side, color-mix(in srgb, var(--c) 16%, transparent), transparent);
  }
  .mini .chipset {
    flex: 1 1 220px;
  }
  .mini .chipset button {
    min-height: 32px;
    padding: 5px 10px;
    font-size: 12.5px;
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
    transition: border-color var(--t-1), background-color var(--t-1);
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
  /* La muestra va por encima para que responda a la mano; al ser de la etiqueta, elige igual. */
  .option > [aria-hidden] {
    position: relative;
    z-index: 1;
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
