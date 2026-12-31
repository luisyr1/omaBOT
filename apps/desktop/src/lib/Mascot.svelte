<!--
  Mascota de un bot de omaBOT (#544): forma × color × estilo × ojos × rasgo, en SVG y sin
  dependencias. Un cuerpo con peso: mascotRig.ts decide la postura con muelles, mascotDraw.ts la
  escribe aquí y mascotLife.ts le pone el reloj común (24 fps, parado si no se ve) y las manos de
  la persona. Quieta (`still`) enseña la postura de su estado y solo se mueve si la tocan o
  cambia de estado. Con movimiento reducido no se mueve nada.
-->
<script lang="ts">
  import { untrack } from 'svelte';
  import type { BotState } from './types';
  import { normalizeShape } from './mascot';
  import { language, t } from './i18n';
  import { MOTION, paint } from './mascotArt';
  import { Painter, figure } from './mascotDraw';
  import { bringToLife, type LifeHandle } from './mascotLife';
  import { EYE_INK, blend, contrast, mascotThemeColor, mascotThemeOpacity, nearestColor } from './mascotPalette';
  import { MascotRig, type Gesture, type Pose } from './mascotRig';
  import { reducedMotion } from './anim';
  import { skinState, type mascotThemeFor } from './skin';
  import type { Tone, TraitPart } from './mascotTraits';

  interface Props {
    /** Forma; también entiende las de la familia anterior (#117). */
    kind?: string;
    /** Estilo: trazo, solido o mixto (o un material antiguo). */
    material?: string;
    eyes?: string;
    gaze?: string;
    state?: BotState;
    /** `#rrggbb`: se pinta con el color de la paleta más cercano. */
    color?: string;
    /** Carácter y azar propios (el `mascot_seed` del bot), para que cada una vaya a lo suyo. */
    seed?: number;
    /** Lo que lleva puesto; sin valor, el rasgo de serie de su forma (mascotTraits.ts). */
    accessory?: string;
    /** Heredado de #117: se acepta, pero ya no se pinta. */
    accent?: string;
    /** Lado del SVG en px. */
    size?: number;
    /** Margen alrededor. */
    pad?: number;
    /** Quieta (sin reloj ni mirada): para las que se repiten mucho. Solo se mueve al tocarla. */
    still?: boolean;
    /** Paleta explícita para previsualizaciones; por defecto se usa la piel activa. */
    mascotTheme?: ReturnType<typeof mascotThemeFor>;
  }

  let {
    kind,
    material,
    eyes,
    gaze,
    accessory,
    state: botState = 'idle',
    color = '#7aa2f7',
    seed,
    size = 200,
    pad = 20,
    still = false,
    mascotTheme,
  }: Props = $props();

  const look = $derived(normalizeShape({ kind, material, eyes, gaze, accessory }));
  const swatch = $derived(nearestColor(color));
  const drawingTheme = $derived(mascotTheme === undefined ? $skinState.mascotTheme : mascotTheme);
  const p = $derived.by(() => {
    const theme = drawingTheme;
    const hex = mascotThemeColor(swatch, theme?.tokens);
    const result = paint(look.material, hex);
    if (theme) {
      if (look.material === 'solido') {
        // En claro, ojos blancos en todo el equipo; negros si el color no los deja leer.
        const white = contrast(hex, '#ffffff');
        result.eye = white >= (theme.scheme === 'light' ? 3 : 4.7) ? '#ffffff' : '#000000';
      } else {
        const { bg, surface, user } = theme.tokens;
        result.fillOpacity = mascotThemeOpacity(hex, result.fillOpacity, [bg, surface, user, theme.tokens['bg-dark']]);
      }
    }
    return result;
  });
  /** Colores de los trazos del rasgo. Lo que lleva puesto contrasta con el fondo y con el cuerpo. */
  const tones = $derived.by<Record<Tone, string>>(() => {
    const light = drawingTheme?.scheme === 'light';
    const dark = blend(EYE_INK, p.fill, 0.62);
    return {
      body: p.fill,
      eye: p.eye,
      cut: EYE_INK,
      // En claro, oscura; pero no sobre un cuerpo que ya es casi tinta.
      gear: !light ? blend('#ffffff', p.fill, 0.72) : contrast(dark, p.fill) >= 1.6 ? dark : blend('#ffffff', p.fill, 0.5),
      pad: blend('#ffffff', p.fill, 0.8),
      cloth: look.material === 'solido' ? blend(EYE_INK, p.fill, 0.5) : p.fill,
    };
  });
  const fig = $derived(figure(look, size));
  const label = $derived(t('mascot.label', {
    shape: t(`mascot.shape.${look.kind}`, {}, $language),
    color: t(`mascot.color.${swatch.id}`, {}, $language),
    state: t(`activity.bot.${botState}`, {}, $language),
  }, $language));

  let svg: SVGSVGElement | undefined = $state();
  let body: SVGGElement | undefined = $state();
  let face: SVGGElement | undefined = $state();
  let eyesEl: SVGPathElement | undefined = $state();
  let browsEl: SVGPathElement | undefined = $state();
  let glintEl: SVGPathElement | undefined = $state();
  let shadowEl: SVGGElement | undefined = $state();
  const partEls: (SVGGElement | undefined)[] = $state([]);

  const rig = $derived(new MascotRig(seed, untrack(() => botState), untrack(() => still)));
  let painter: Painter | undefined;
  let life: LifeHandle | undefined;

  // El dibujo: se rehace al cambiar de aspecto, en la misma postura.
  $effect(() => {
    if (!body || !face || !eyesEl || !browsEl) return;
    const parts = fig.parts.map((_, i) => partEls[i]);
    painter = new Painter({ body, face, eyes: eyesEl, brows: browsEl, glint: glintEl, shadow: shadowEl, parts }, fig);
    painter.paint(rig.pose);
  });

  $effect(() => {
    if (!svg) return;
    const current = rig;
    current.quiet = still;
    const handle = bringToLife({
      svg,
      body: {
        step(now) {
          current.step(now);
          painter?.paint(current.pose);
        },
        get lively() {
          return current.lively;
        },
      },
      quiet: still,
      // Más pequeñas no se aprecia, y estorbarían a lo que las contiene.
      follow: size >= 32,
      touch: size >= 32 || !still,
      settled: () => current.settled,
      onGaze: (x, y) => current.gaze(x, y),
      onPress: (on) => current.press(on),
      onHover: (on) => current.hover(on),
      onDrag: (offset) => current.drag(offset),
      onStop(reset) {
        if (reset) {
          current.snap();
          painter?.paint(current.pose);
        } else current.pause();
      },
    });
    life = handle;
    return () => {
      life = undefined;
      handle.stop();
    };
  });

  // Va después: al montar, el estado ya es el del cuerpo y no hace nada.
  $effect(() => {
    if (rig.setState(botState)) life?.wake();
  });

  // Otro aspecto en la misma mascota (el editor): se nota que ha cambiado de cuerpo.
  let shown = '';
  $effect(() => {
    const now = `${look.kind} ${look.accessory ?? ''}`;
    if (shown && shown !== now && !still && !reducedMotion?.matches) rig.pop();
    shown = now;
  });

  /** Reacciona a algo que no es el puntero: el foco del teclado, una caricia o un gesto suelto. */
  export function react(what: 'focus' | 'pet' | Gesture) {
    if (reducedMotion?.matches) return;
    if (what === 'focus') rig.startle();
    else if (what === 'pet') rig.pat();
    else rig.play(what);
    life?.wake();
  }

  /** Enseña una postura suelta (tiras de fotogramas de la galería de desarrollo). */
  export function show(pose: Pose) {
    painter?.paint(pose);
  }
</script>

{#snippet trait(part: TraitPart, i: number)}
  <g bind:this={partEls[i]}>
    {#if part.root && look.material === 'solido'}
      <ellipse cx={part.pivot[0]} cy={part.pivot[1] + 5} rx={part.root} ry="8" fill={p.fill} />
    {/if}
    {#each part.strokes as s, n (n)}
      {#if s.skin}
        <path d={s.d} fill={p.fill} fill-opacity={p.fillOpacity} stroke={p.fill} stroke-width={p.strokeWidth || 5} stroke-linejoin="round" stroke-linecap="round" />
      {:else}
        <path d={s.d} fill={s.fill ? tones[s.fill] : 'none'} stroke={s.stroke ? tones[s.stroke] : 'none'} stroke-width={s.width}
          stroke-linejoin="round" stroke-linecap="round" />
      {/if}
    {/each}
  </g>
{/snippet}

<div class="mascot" style:width="{size + pad * 2}px" style:height="{size + pad * 2}px">
  <svg bind:this={svg} viewBox="-8 -8 116 116" width={size} height={size} role="img" aria-label={label} class:grab={!still && size >= 48} class:light={drawingTheme?.scheme === 'light'}>
    <g class="m {MOTION[botState] ?? 'breathe'}" class:still>
      {#if fig.shadow}
        <g bind:this={shadowEl} class="shadow">
          <ellipse rx="31" ry="4.2" opacity="0.22" />
          <ellipse rx="22" ry="2.8" opacity="0.34" />
        </g>
      {/if}
      <g bind:this={body}>
        {#each fig.parts as part, i (i)}{#if !part.front}{@render trait(part, i)}{/if}{/each}
        <path
          d={fig.d}
          fill={p.fill}
          fill-opacity={p.fillOpacity}
          stroke={p.stroke}
          stroke-width={p.strokeWidth}
          stroke-linejoin="round"
        />
        <g bind:this={face} class="eyes">
          <path bind:this={eyesEl} fill={p.eye} stroke={p.eye} stroke-width="0.8" stroke-linejoin="round" />
          {#if fig.glint && look.material === 'solido'}<path bind:this={glintEl} class="glint" />{/if}
          <path bind:this={browsEl} fill="none" stroke={p.eye} stroke-width={2.8 * fig.k} stroke-linecap="round" />
        </g>
        {#each fig.parts as part, i (i)}{#if part.front}{@render trait(part, i)}{/if}{/each}
      </g>
    </g>
  </svg>
</div>

<style>
  .mascot {
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  svg {
    overflow: visible;
    /* Arrastrarla no selecciona el texto de alrededor; el texto sí se selecciona a través. */
    user-select: none;
    -webkit-user-select: none;
  }
  svg.grab {
    cursor: grab;
  }
  svg.grab:active {
    cursor: grabbing;
  }
  /* Dentro de algo pulsable manda su cursor. */
  :global(:is(button, a, label, summary)) svg.grab {
    cursor: inherit;
  }
  .shadow {
    fill: #000;
  }
  svg.light .shadow {
    fill: #0006;
  }
  .glint {
    fill: #fff;
    opacity: 0.9;
  }
</style>
