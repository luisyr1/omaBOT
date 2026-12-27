<script lang="ts">
  import { onDestroy } from 'svelte';
  import { captureRectangle } from './quick-capture';

  let { ondiscard, onpicking }: { ondiscard: () => void; onpicking: (value: boolean) => void } = $props();
  let canvas: HTMLCanvasElement;
  let ready = $state(false);
  let error = $state('');
  let generation = 0;
  let start: { x: number; y: number } | null = null;

  function point(event: PointerEvent) {
    const bounds = canvas.getBoundingClientRect();
    return { x: (event.clientX - bounds.left) * canvas.width / bounds.width, y: (event.clientY - bounds.top) * canvas.height / bounds.height };
  }

  async function choose(event: Event) {
    onpicking(false);
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    const revision = ++generation;
    error = '';
    ready = false;
    start = null;
    canvas.width = 0;
    canvas.height = 0;
    let bitmap: ImageBitmap | undefined;
    try {
      bitmap = await createImageBitmap(file);
      if (revision !== generation) return;
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      canvas.getContext('2d')?.drawImage(bitmap, 0, 0);
      ready = true;
    } catch {
      if (revision === generation) error = 'No se pudo abrir la imagen.';
    } finally {
      bitmap?.close();
    }
  }

  function down(event: PointerEvent) {
    if (!ready) return;
    start = point(event);
    canvas.setPointerCapture(event.pointerId);
  }

  function up(event: PointerEvent) {
    if (!start) return;
    const end = point(event);
    const rect = captureRectangle(start.x, start.y, end.x, end.y, canvas.width, canvas.height);
    const context = canvas.getContext('2d');
    if (context) {
      context.fillStyle = '#000';
      context.fillRect(rect.x, rect.y, rect.width, rect.height);
    }
    start = null;
  }

  onDestroy(() => { generation++; canvas.width = 0; canvas.height = 0; onpicking(false); });
</script>

<section class="capture" aria-label="Captura pendiente">
  <label>Elegir imagen de una región o ventana
    <input type="file" accept="image/*" onclick={() => onpicking(true)} oncancel={() => onpicking(false)} onchange={choose} />
  </label>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if ready}<p>Arrastra sobre la imagen para tapar una zona de forma irreversible.</p>{/if}
  <canvas bind:this={canvas} hidden={!ready} onpointerdown={down} onpointerup={up} onpointercancel={() => { start = null; }} aria-label="Vista previa de la captura"></canvas>
  <p>La captura no se puede enviar desde aquí todavía. Sigue pendiente hasta descartarla.</p>
  <button type="button" onclick={ondiscard}>Descartar captura</button>
</section>

<style>
  .capture { margin: 0 12px; padding: 8px; overflow: auto; border: 1px solid var(--line); color: var(--text); font-size: 12px; }
  p { margin: 4px 0; }
  label { display: block; }
  input { display: block; max-width: 100%; }
  canvas { display: block; max-width: 100%; max-height: 180px; object-fit: contain; touch-action: none; }
  canvas[hidden] { display: none; }
</style>
