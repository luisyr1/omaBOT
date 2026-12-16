<!--
  Mascota de un bot de omaBOT (#544): forma × color × estilo × ojos, en SVG y sin dependencias.
  La geometría está en mascotArt.ts; la paleta, en mascotPalette.ts. Todas se mueven igual:
  una sola animación CSS por mascota (respira, parpadea, piensa…), cuyo reloj lleva anim.ts
  a 24 fps y parado con la ventana oculta. Los ojos miran al puntero (gaze.ts) y al pulsarla se
  aplasta y cambia de expresión un momento. Con movimiento reducido no se mueve nada.
-->
<script module lang="ts">
  // Propiedades animables: sin registrar, los navegadores las cambian a saltos.
  const PROPS: [string, string, string][] = [
    ['--by', '<length>', '0px'],
    ['--ex', '<length>', '0px'],
    ['--ey', '<length>', '0px'],
    ['--glint', '<length>', '0px'],
    ['--sc', '<number>', '1'],
    ['--blink', '<number>', '1'],
  ];
  if (typeof CSS !== 'undefined' && 'registerProperty' in CSS) {
    for (const [name, syntax, initialValue] of PROPS) {
      try {
        CSS.registerProperty({ name, syntax, inherits: true, initialValue });
      } catch {
        // Ya registrada (recarga en caliente).
      }
    }
  }
</script>

<script lang="ts">
  import type { BotState } from './types';
  import { KIND_LABELS, STATE_LABELS, normalizeShape } from './mascot';
  import { MOTION, SHAPES, SIDE_GAZE, browPaths, expression, eyeScale, eyeShapes, frowns, paint, phase, type Pt } from './mascotArt';
  import { contrast, mascotThemeColor, mascotThemeOpacity, nearestColor } from './mascotPalette';
  import { skinState } from './skin';
  import { bringToLife } from './mascotLife';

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
    /** Desfase del reloj (el `mascot_seed` del bot), para que no se muevan a la vez. */
    seed?: number;
    /** Heredados de #117: se aceptan, pero ya no se pintan. */
    accent?: string;
    accessory?: string;
    /** Lado del SVG en px. */
    size?: number;
    /** Margen alrededor. */
    pad?: number;
    /** Quieta (sin reloj ni mirada): para las mascotas pequeñas que se repiten mucho. */
    still?: boolean;
  }

  let {
    kind,
    material,
    eyes,
    gaze,
    state: botState = 'idle',
    color = '#7aa2f7',
    seed,
    size = 200,
    pad = 20,
    still = false,
  }: Props = $props();

  const look = $derived(normalizeShape({ kind, material, eyes, gaze }));
  const swatch = $derived(nearestColor(color));
  const shape = $derived(SHAPES[look.kind]);
  const p = $derived.by(() => {
    const theme = $skinState.theme;
    const hex = mascotThemeColor(swatch, theme?.tokens);
    const result = paint(look.material, hex);
    if (theme) {
      if (look.material === 'solido') {
        result.eye = contrast(hex, '#000000') >= 4.5 ? '#000000' : '#ffffff';
      } else {
        const { bg, surface, user } = theme.tokens;
        result.fillOpacity = mascotThemeOpacity(hex, result.fillOpacity, [bg, surface, user, theme.tokens['bg-dark']]);
      }
    }
    return result;
  });
  const k = $derived(eyeScale(size));
  const center = $derived<Pt>(
    look.gaze === 'lado' ? [shape.eye[0] + SIDE_GAZE[0], shape.eye[1] + SIDE_GAZE[1]] : shape.eye,
  );

  let pressed = $state(false);
  const els = $derived(eyeShapes(expression(look.eyes, botState, pressed), center, shape.gap, k));
  const brows = $derived(frowns(botState) ? browPaths(center, shape.gap, k) : []);
  const label = $derived(`Mascota ${KIND_LABELS[look.kind].toLowerCase()} ${swatch.name.toLowerCase()}, ${STATE_LABELS[botState] ?? botState}`);

  let svg: SVGSVGElement | undefined = $state();
  let root: SVGGElement | undefined = $state();
  let gx = $state(0);
  let gy = $state(0);

  // Reloj, mirada y reacción al pulsarla; nada de eso con movimiento reducido.
  $effect(() => {
    if (!svg || !root || still) return;
    return bringToLife({
      svg,
      root,
      offset: phase(seed),
      // Más pequeñas no se aprecia.
      follow: size >= 32,
      onGaze: (x, y) => {
        gx = x;
        gy = y;
      },
      onPress: (on) => (pressed = on),
    });
  });
</script>

<div class="mascot" style:width="{size + pad * 2}px" style:height="{size + pad * 2}px">
  <svg
    bind:this={svg}
    viewBox="-8 -8 116 116"
    width={size}
    height={size}
    role="img"
    aria-label={label}
    style:--px="{gx}px"
    style:--py="{gy}px"
  >
    <g bind:this={root} class="m {MOTION[botState] ?? 'breathe'}" class:still>
      <g class="body" class:pressed>
        <path
          d={shape.d}
          fill={p.fill}
          fill-opacity={p.fillOpacity}
          stroke={p.stroke}
          stroke-width={p.strokeWidth}
          stroke-linejoin="round"
        />
        {#if botState === 'working'}
          <path class="glint" d={shape.d} pathLength="100" fill="none" stroke="var(--paper)" stroke-width="3" stroke-linecap="round" />
        {/if}
        <g class="eyes" fill={p.eye}>
          {#each els as e, i (i)}
            {#if e.t === 'rect'}
              <rect class="eye" x={e.x} y={e.y} width={e.w} height={e.h} rx={e.r} />
            {:else if e.t === 'circle'}
              <circle class="eye" cx={e.cx} cy={e.cy} r={e.r} />
            {:else}
              <path d={e.d} fill="none" stroke={p.eye} stroke-width={3 * k} stroke-linecap="round" />
            {/if}
          {/each}
          {#each brows as d, i (i)}
            <path {d} fill="none" stroke={p.eye} stroke-width={2.6 * k} stroke-linecap="round" />
          {/each}
        </g>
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
  }

  /* Una sola animación por mascota: mueve propiedades que heredan el cuerpo y los ojos.
     Va en pausa: su tiempo lo pone anim.ts. */
  .m {
    --by: 0px;
    --ex: 0px;
    --ey: 0px;
    --glint: 0px;
    --sc: 1;
    --blink: 1;
    transform: translateY(var(--by)) scale(var(--sc));
    transform-box: fill-box;
    transform-origin: 50% 100%;
    animation-duration: 4.4s;
    animation-timing-function: ease-in-out;
    animation-iteration-count: infinite;
    animation-play-state: paused;
  }
  .m.breathe {
    animation-name: breathe;
  }
  .m.sleep {
    animation-name: sleep;
    animation-duration: 6.5s;
  }
  .m.think {
    animation-name: think;
    animation-duration: 3.2s;
  }
  .m.work {
    animation-name: work;
    animation-duration: 1.8s;
  }
  .m.pulse {
    animation-name: pulse;
    animation-duration: 2.6s;
  }
  .m.hop {
    animation-name: hop;
    animation-duration: 1.2s;
  }
  .m.patrol {
    animation-name: patrol;
    animation-duration: 4s;
  }
  .m.still {
    animation: none;
  }

  .body {
    transform-box: fill-box;
    transform-origin: 50% 100%;
    transition: transform 0.12s ease-out;
  }
  .body.pressed {
    transform: scale(1.1, 0.86);
  }
  .eyes {
    transform: translate(calc(var(--ex) + var(--px, 0px)), calc(var(--ey) + var(--py, 0px)));
    transition: transform 0.15s ease-out;
  }
  .eye {
    transform-box: fill-box;
    transform-origin: center;
    transform: scaleY(var(--blink));
  }
  .glint {
    stroke-dasharray: 12 88;
    stroke-dashoffset: var(--glint);
    opacity: 0.85;
  }

  @media (prefers-reduced-motion: reduce) {
    /* Las clases de cada movimiento (`.m.breathe`…) son más específicas. */
    .m {
      animation: none !important;
    }
    .body,
    .eyes {
      transition: none;
    }
    .body.pressed,
    .eyes {
      transform: none;
    }
  }

  /* Cada fotograma clave aparece una sola vez: WebKit no siempre mezcla los repetidos. */
  @keyframes breathe {
    0%,
    100% {
      --by: 0px;
      --blink: 1;
    }
    50% {
      --by: -2px;
    }
    66%,
    74% {
      --blink: 1;
    }
    70% {
      --blink: 0.1;
    }
  }
  @keyframes sleep {
    0%,
    100% {
      --by: 0px;
    }
    50% {
      --by: 1.5px;
    }
  }
  @keyframes think {
    0%,
    100% {
      --by: 0px;
      --ex: 0px;
      --ey: -3px;
    }
    25% {
      --ex: -3px;
      --ey: -3px;
    }
    50% {
      --by: -1px;
      --ex: 0px;
      --ey: -4px;
    }
    75% {
      --ex: 3px;
      --ey: -3px;
    }
  }
  @keyframes work {
    0% {
      --by: 0px;
      --glint: 0px;
    }
    50% {
      --by: -1.5px;
    }
    100% {
      --by: 0px;
      --glint: -100px;
    }
  }
  @keyframes pulse {
    0%,
    100% {
      --sc: 1;
    }
    50% {
      --sc: 1.05;
    }
  }
  @keyframes hop {
    0%,
    60%,
    100% {
      --by: 0px;
    }
    30% {
      --by: -5px;
    }
  }
  @keyframes patrol {
    0%,
    100% {
      --ex: 0px;
      --by: 0px;
      --blink: 1;
    }
    25% {
      --ex: -3px;
      --by: -1px;
    }
    50% {
      --ex: 0px;
      --by: 0px;
    }
    75% {
      --ex: 3px;
      --by: -1px;
    }
    86%,
    94% {
      --blink: 1;
    }
    90% {
      --blink: 0.1;
    }
  }
</style>
