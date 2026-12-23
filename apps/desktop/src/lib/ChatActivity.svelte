<!-- Lo que hace el bot mientras responde. Los puntos van a pasos (pocos repintados en WebKitGTK),
     solo existen durante el turno y se paran con la ventana oculta. -->
<script lang="ts">
  let { label, name }: { label: string; name?: string } = $props();
</script>

<span class="activity" aria-label={name}>
  <span class="beat" aria-hidden="true"><i></i><i></i><i></i></span>
  {#key label}<span class="what" title={label}>{label}</span>{/key}
</span>

<style>
  .activity {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    min-width: 0;
    max-width: 100%;
    color: var(--muted);
    font-size: 14px;
  }
  .beat {
    display: inline-flex;
    flex: none;
    gap: 4px;
  }
  i {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--bot-accent, var(--soft));
    animation: beat 1.2s steps(6) infinite alternate;
  }
  i:nth-child(2) { animation-delay: -0.4s; }
  i:nth-child(3) { animation-delay: -0.8s; }
  .what {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    animation: swap var(--t-2) var(--ease-out);
  }
  @keyframes beat {
    from { opacity: 1; }
    to { opacity: 0.25; }
  }
  @keyframes swap {
    from { opacity: 0; transform: translateY(4px); }
  }
  @media (prefers-reduced-motion: reduce) {
    i, .what { animation: none; }
  }
</style>
