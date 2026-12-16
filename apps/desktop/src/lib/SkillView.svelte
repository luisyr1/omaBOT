<!--
  Una skill de la biblioteca (#412), a la que se llega desde un resultado de la búsqueda
  (Ctrl+K): nombre, descripción, de dónde viene y su SKILL.md. Solo se lee; activarla o
  borrarla se hace en la pestaña «Skills» del editor de cada agente.
-->
<script lang="ts">
  import { api } from './api';
  import { renderMarkdown } from './markdown';
  import { store } from './store.svelte';
  import type { SkillDetail } from './types';

  interface Props {
    name: string;
  }
  let { name }: Props = $props();

  let skill = $state<SkillDetail | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    void store.skillsVersion;
    void load(name);
  });

  async function load(n: string) {
    try {
      skill = await api.getSkill(n);
      error = null;
    } catch (err) {
      skill = null;
      error = `No se pudo leer la skill «${n}»: ${err}`;
    }
  }
</script>

<div class="page">
  <div class="page-inner">
    <header>
      <h1 class="mono">{name}</h1>
      {#if skill}<p class="lede">{skill.description}</p>{/if}
    </header>

    {#if error}
      <p class="hint error" role="alert">{error}</p>
    {:else if !skill}
      <p class="hint">Leyendo la skill…</p>
    {:else}
      <section class="card">
        <div class="meta">
          <span class="pill">{skill.source === 'external' ? 'solo lectura' : 'biblioteca de omaBOT'}</span>
          {#if skill.license}<span class="pill">{skill.license}</span>{/if}
          {#if skill.files?.length}<span class="pill">+{skill.files.length} ficheros</span>{/if}
        </div>
        <p class="hint">
          Carpeta: <code>{skill.path}</code>. Para activarla en un agente, abre su editor y la pestaña «Skills».
        </p>
        <div class="body md">{@html renderMarkdown(skill.body)}</div>
        {#if skill.files?.length}
          <p class="label files">Ficheros de apoyo</p>
          <ul class="files">
            {#each skill.files as f (f)}<li class="mono">{f}</li>{/each}
          </ul>
        {/if}
      </section>
    {/if}
  </div>
</div>

<style>
  .card {
    margin-top: 16px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .mono {
    font-family: var(--mono);
  }
  code {
    word-break: break-all;
  }
  .body {
    margin-top: 12px;
    line-height: 1.55;
  }
  .files {
    margin: 12px 0 0;
  }
  ul.files {
    margin-top: 4px;
    padding-left: 18px;
    font-size: 13px;
  }
  .error {
    color: var(--red);
  }
</style>
