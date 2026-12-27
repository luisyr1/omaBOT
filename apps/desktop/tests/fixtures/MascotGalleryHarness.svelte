<!--
  Galería de mascotas para revisar el dibujo y el movimiento (#124, #544). No es parte de la app.
  /tests/fixtures/mascot-gallery.html?v=<vista>&skin=<piel>&kind=…&seed=…
    formas     vista fija: 16 formas × 3 estilos, con su rasgo de serie (?v=formas)
    rasgos     las 16 formas × lo que pueden llevar puesto
    ojos       ojos × estados
    tamanos    de 16 a 148 px
    tiras      un movimiento por fila, fotograma a fotograma (?tira=nombre para uno solo)
    forma      una forma (?kind=nube) × estilo × tamaño en los estados que la aplastan
    accesorios lo que llevan puesto × forma, en un estilo (?material=, ?size=, ?hex=)
    coordi     un bot concreto (?kind=, ?material=, ?hex=, ?accessory=) a todos los tamaños y estados
    colores    los 16 colores en los tres estilos (?skin=omarchy: tema claro)
    viva       doce sueltas y grandes, para tocarlas
    perf       doce visibles, para medir el coste (?mix=1, ?size=40, ?still=1)
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Mascot from '../../src/lib/Mascot.svelte';
  import MascotEditor from '../../src/lib/MascotEditor.svelte';
  import PetButton from '../../src/lib/PetButton.svelte';
  import { ACCESSORIES, EYES, KINDS, KIND_LABELS, MATERIALS, STATE_LABELS } from '../../src/lib/mascot';
  import type { EditedLook } from '../../src/lib/mascotEdit';
  import { MASCOT_COLORS } from '../../src/lib/mascotPalette';
  import { MascotRig, temperOf, type Gesture, type Pose } from '../../src/lib/mascotRig';
  import { omarchyTheme } from '../../src/lib/omarchyTheme';
  import { setSkin, updateOmarchyTheme } from '../../src/lib/skin';
  import type { Bot, BotState } from '../../src/lib/types';

  const q = new URLSearchParams(location.search);
  const view = q.get('v') ?? 'formas';
  // Un tema claro de Omarchy sin colores legibles: el caso más difícil.
  if (q.get('skin') === 'omarchy') {
    updateOmarchyTheme(omarchyTheme({ colors: { background: '#ffffff', foreground: '#000000', accent: '#6e6e6e' } }));
    setSkin('omarchy');
  } else if (q.get('skin')) document.documentElement.dataset.skin = q.get('skin')!;
  const STATES = Object.keys(STATE_LABELS) as BotState[];
  const color = (i: number) => MASCOT_COLORS[(i * 5 + 10) % 16].hex;
  const material = (i: number) => MATERIALS[(i + 1) % 3];
  /** Semilla de cada carácter. */
  const seeds = ['tranquila', 'curiosa', 'inquieta', 'seca'].map((n) => {
    let s = 0;
    while (temperOf(s).name !== n) s++;
    return s;
  });

  // ── Tiras ──
  const COUNT = 14;
  interface Strip {
    name: string;
    /** Segundos entre fotogramas. */
    gap: number;
    seed?: number;
    from?: BotState;
    /** Lo que pasa en cada instante (se llama 60 veces por segundo). */
    run?: (rig: MascotRig, t: number, once: (at: number, f: () => void) => void) => void;
  }
  const gesture = (name: Gesture, gap: number): Strip => ({ name, gap, seed: seeds[1], run: (r, _t, once) => once(0.05, () => r.play(name)) });
  const enter = (state: BotState, gap: number, from: BotState = 'idle'): Strip => ({
    name: `${from} → ${state}`, gap, from, run: (r, _t, once) => once(0.05, () => r.setState(state)),
  });
  const STRIPS: Strip[] = [
    ...(['mirar', 'estirarse', 'suspirar', 'ladear', 'saltito', 'sacudirse', 'reojo', 'rasgo'] as const).map((g) =>
      gesture(g, { saltito: 0.07, sacudirse: 0.08, rasgo: 0.14 }[g as string] ?? 0.2)),
    enter('listening', 0.16), enter('thinking', 0.4), enter('working', 0.12), enter('waiting_approval', 0.1),
    enter('blocked', 0.45), enter('error', 0.09), enter('celebrating', 0.09), enter('sleeping', 0.12),
    enter('idle', 0.1, 'sleeping'), enter('patrolling', 0.25),
    { name: 'pulsar', gap: 0.05, run: (r, _t, once) => { once(0.05, () => { r.hover(true); r.press(true); }); once(0.45, () => r.press(false)); } },
    { name: 'coger y soltar', gap: 0.08, run: (r, t, once) => {
      if (t > 0.05 && t < 0.62) r.drag([Math.min(1, t / 0.4) * 60, -Math.min(1, t / 0.4) * 70]);
      once(0.62, () => r.drag(undefined));
    } },
    { name: 'marearla', gap: 0.18, run: (r, t, once) => {
      if (t < 1.1) r.drag([Math.sin(t * 22) * 45, -6]);
      once(1.1, () => r.drag(undefined));
    } },
    { name: 'hartarla', gap: 0.2, run: (r, _t, once) => [0.05, 0.35, 0.65, 0.95].forEach((at) => { once(at, () => r.press(true)); once(at + 0.15, () => r.press(false)); }) },
    { name: 'despertarla un poco', gap: 0.12, from: 'sleeping', run: (r, _t, once) => { once(0.05, () => r.hover(true)); once(0.9, () => r.hover(false)); } },
  ];
  const wanted = q.get('tira');
  const strips = STRIPS.filter((s) => !wanted || wanted.split(',').some((w) => s.name.includes(w)));
  const lookOf = (i: number) => ({
    kind: q.get('kind') ?? ['nube', 'circulo', 'hexagono', 'gota', 'escudo', 'baldosa'][i % 6],
    material: q.get('material') ?? material(i + 1), eyes: q.get('eyes') ?? undefined,
    accessory: q.get('accessory') ?? undefined, color: q.get('color') ? `#${q.get('color')}` : color(i),
  });
  function simulate(s: Strip): Pose[] {
    const rig = new MascotRig(Number(q.get('seed') ?? s.seed ?? seeds[1]), s.from ?? 'idle');
    const done = new Set<number>();
    const poses: Pose[] = [];
    const FPS = 60;
    for (let n = 0; poses.length < COUNT; n++) {
      const t = n / FPS;
      s.run?.(rig, t, (at, f) => { if (t >= at && !done.has(at)) { done.add(at); f(); } });
      rig.step(t);
      if (n % Math.max(1, Math.round(s.gap * FPS)) === 0) poses.push({ ...rig.pose });
    }
    return poses;
  }
  const cells: Record<string, Mascot> = $state({});
  onMount(async () => {
    await tick();
    // El fotograma más aplastado de una pulsación.
    const squashed = simulate({ name: 'pulsar', gap: 1 / 60, run: STRIPS.find((s) => s.name === 'pulsar')!.run })
      .reduce((a, b) => (b.stretch < a.stretch ? b : a));
    for (const [key, cell] of Object.entries(cells)) if (key.endsWith('pulsada')) cell?.show(squashed);
    if (view !== 'tiras') return;
    strips.forEach((s, i) => simulate(s).forEach((pose, n) => cells[`${i}-${n}`]?.show(pose)));
  });

  let edited = $state<EditedLook>({ kind: 'nube', material: 'solido', eyes: 'pastillas', gaze: 'frente', color: '#7aa2f7' });
  const bot = { id: 'bot-prueba', name: 'Coordi de prueba', mascot_seed: 3, engine: 'fake', created_at_ms: 0, is_front: true } as Bot;
</script>

{#if view === 'perf'}
  <div class="flow">
    {#each { length: 12 } as _, i (i)}
      <Mascot kind={KINDS[i]} material={MATERIALS[i % 3]} color={MASCOT_COLORS[i].hex} seed={i * 7919}
        state={q.get('mix') ? STATES[i % 10] : 'idle'} size={Number(q.get('size') ?? 76)} pad={4} still={!!q.get('still')} />
    {/each}
  </div>
{:else if view === 'formas'}
  <div class="grid" style:--n={16}>
    {#each MATERIALS as m, r (m)}
      {#each KINDS as k, i (k)}
        <figure><Mascot kind={k} material={m} color={color(i + r)} size={96} pad={8} still /><figcaption>{KIND_LABELS[k]}</figcaption></figure>
      {/each}
    {/each}
  </div>
{:else if view === 'rasgos'}
  <div class="grid" style:--n={16}>
    {#each ACCESSORIES as a, r (a)}
      {#each KINDS as k, i (k)}<Mascot kind={k} accessory={a} material={material(i + r)} color={color(i + r)} eyes={i === 7 ? 'uno' : undefined} size={92} pad={10} still />{/each}
    {/each}
  </div>
{:else if view === 'forma'}
  {#each [148, 46, 24, 16] as size (size)}
    {#each ['c99a74', '7aa2f7'] as hex (hex)}
      <div class="flow">
        {#each MATERIALS as m (m)}
          {#each ['idle', 'blocked', 'sleeping', 'pulsada'] as s (s)}
            <Mascot bind:this={cells[`${size}-${hex}-${m}-${s}`]} kind={q.get('kind') ?? 'nube'} material={m} color={`#${hex}`} accessory={q.get('accessory') ?? undefined}
              state={s === 'pulsada' ? 'idle' : (s as BotState)} {size} pad={4} still />
          {/each}
        {/each}
      </div>
    {/each}
  {/each}
{:else if view === 'accesorios'}
  <div class="grid" style:--n={16}>
    {#each ACCESSORIES.slice(1) as a, r (a)}
      {#each KINDS as k, i (k)}
        <Mascot kind={k} accessory={a} material={q.get('material') ?? 'solido'} color={q.get('hex') ? `#${q.get('hex')}` : color(i + r)}
          size={Number(q.get('size') ?? 96)} pad={8} still />
      {/each}
    {/each}
  </div>
{:else if view === 'coordi'}
  {#each [148, 84, 46, 34, 28, 26, 22] as size (size)}
    <div class="flow">
      {#each STATES as s (s)}
        <Mascot kind={q.get('kind') ?? 'nube'} material={q.get('material') ?? 'solido'} color={`#${q.get('hex') ?? '7aa2f7'}`} accessory={q.get('accessory') ?? 'headset'}
          state={s} {size} pad={8} still />
      {/each}
    </div>
  {/each}
{:else if view === 'colores'}
  <div class="grid" style:--n={16}>
    {#each MASCOT_COLORS as c (c.id)}<b>{c.name}</b>{/each}
    {#each [96, 40, 22] as size (size)}
      {#each MATERIALS as m (m)}{#each MASCOT_COLORS as c (c.id)}<Mascot kind="nube" material={m} color={c.hex} {size} pad={5} still />{/each}{/each}
    {/each}
  </div>
{:else if view === 'ojos'}
  <div class="grid" style:--n={10}>
    {#each STATES as s (s)}<b>{STATE_LABELS[s]}</b>{/each}
    {#each EYES as e, r (e)}
      {#each STATES as s, i (s)}
        <Mascot kind={['nube', 'circulo', 'escudo', 'arco', 'octogono'][r]} material={material(r)} color={color(r)} eyes={e} state={s} size={104} pad={10} still
          accessory={i % 2 && r > 2 ? 'glasses' : undefined} />
      {/each}
    {/each}
  </div>
{:else if view === 'tamanos'}
  {#each [16, 18, 20, 22, 24, 28, 32, 40, 56, 76, 148] as size (size)}
    <div class="flow"><b>{size}</b>
      {#each KINDS.slice(0, size > 100 ? 6 : 16) as k, i (k)}
        <Mascot kind={k} {size} material={material(i)} color={color(i)} accessory={ACCESSORIES[i % 5]} state={STATES[i % 10]} pad={size > 60 ? 6 : 2} still />
      {/each}
    </div>
  {/each}
{:else if view === 'tiras'}
  {#each strips as s, i (s.name)}
    <div class="strip"><b>{s.name}<small>{Math.round(s.gap * 1000)} ms</small></b>
      {#each { length: COUNT } as _, n (n)}<Mascot bind:this={cells[`${i}-${n}`]} {...lookOf(i)} size={Number(q.get('size') ?? 72)} pad={14} still />{/each}
    </div>
  {/each}
{:else if view === 'editor'}
  <div class="editor"><MascotEditor bind:look={edited} /></div>
{:else}
  <div class="flow">
    {#each { length: 12 } as _, i (i)}
      <figure><Mascot {...lookOf(i)} seed={i * 7919} state={STATES[i % 10]} size={150} pad={30} /><figcaption>{STATE_LABELS[STATES[i % 10]]}</figcaption></figure>
    {/each}
    <PetButton {bot} state="idle" size={148} pad={12} still />
    <button type="button" class="holder" onclick={() => (document.title = 'clic')}>
      <Mascot kind="arco" color="#9ece6a" size={60} pad={4} /> Botón que la contiene
    </button>
  </div>
{/if}

<style>
  :global(body) { overflow: auto; height: auto; background: var(--bg); color: var(--muted); font: 12px var(--sans); }
  :global(#app) { height: auto; padding: 16px; }
  .flow { display: flex; flex-wrap: wrap; align-items: center; }
  .grid { display: grid; grid-template-columns: repeat(var(--n), max-content); justify-items: center; }
  .grid b { font-weight: 500; }
  .strip { display: flex; align-items: center; }
  .strip b, .flow b { width: 96px; flex: none; font-weight: 500; }
  small { display: block; opacity: 0.7; }
  figure { margin: 0; text-align: center; }
  .editor { container: agent-editor / inline-size; max-width: 760px; }
</style>
