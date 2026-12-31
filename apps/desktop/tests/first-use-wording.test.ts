import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { taskBoardColumn, taskStatus } from '../src/lib/tasks.ts';

const onboarding = readFileSync(new URL('../src/lib/Onboarding.svelte', import.meta.url), 'utf8');
const tasks = readFileSync(new URL('../src/lib/tasks.ts', import.meta.url), 'utf8');

test('el origen de actividad identifica el servicio en español e inglés', () => {
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../src/locales/en.json', import.meta.url), 'utf8'));
  assert.equal(es['activity.origin.event'], 'Servicio de proyectos');
  assert.equal(en['activity.origin.event'], 'Project service');
});

test('la guía explica la terminal solo cuando ninguna IA está lista y sin recomendar marcas', () => {
  assert.match(onboarding, /\{#if !readyEngines\.length\}\s*<div class="guide-help">/);
  assert.match(onboarding, /Con una sola IA basta\. omaBOT no ejecuta estas órdenes por ti\./);
  assert.match(onboarding, /<ol>[\s\S]*?Abre la terminal, la aplicación para escribir órdenes: está en el menú de aplicaciones como «Terminal» o similar\./);
  assert.match(onboarding, /Copia la orden de una tarjeta, pégala en la terminal y pulsa Intro\./);
  assert.doesNotMatch(onboarding, /Claude|OpenAI|Codex|Gemini|Ollama\s+es\s+la\s+mejor/);
});

test('la primera tarjeta de instalación aparece desplegada solo sin IA lista', () => {
  assert.match(onboarding, /engineCard\(engine, false, !readyEngines\.length && index === 0\)/);
  assert.match(onboarding, /<details class="engine-details" open=\{openSetup\}>/);
});

test('las columnas agrupadas conservan el estado concreto en el detalle', () => {
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  for (const [state, column, label] of [
    ['changes_requested', 'doing', 'en corrección'],
    ['awaiting_merge', 'merge', 'espera tu aprobación'],
  ]) {
    assert.ok(tasks.includes(`${state}: translate('tasks.state.${state}', 'es')`));
    assert.equal(taskBoardColumn(state), column);
    assert.equal(taskStatus(state).label, label);
    assert.equal(es[`tasks.state.${state}`], label);
  }
  assert.equal(es['tasks.column.doing'], 'En marcha');
  assert.equal(es['tasks.column.merge'], 'Lista para aprobar');
  assert.doesNotMatch(tasks, /Hay que corregir|Cambios pedidos|Esperando que se integre|Esperando tu aprobación|cambios pedidos|esperando que se integre|esperando tu aprobación/);
});

// Textos visibles de #245 (corte): «daemon» pasa a «omaBOT» o «el servicio de omaBOT»,
// y «worktree» pasa a «la carpeta de trabajo de la tarea» (o su forma en la frase).
// Cada par es [fichero, texto antiguo, texto nuevo]; el antiguo no debe volver.
const visibleWording: Array<[string, string, string]> = [
  ['ApprovalStats.svelte', 'Este daemon no ofrece el resumen', 'Este servicio de omaBOT no ofrece el resumen'],
  ['AuxModelsView.svelte', 'quita esa variable del entorno del daemon.', 'quita esa variable del entorno del servicio de omaBOT.'],
  ['AuxModelsView.svelte', 'Actualiza el daemon para configurar', 'Actualiza omaBOT para configurar'],
  ['CheckSettingsView.svelte', 'Este daemon no permite configurar la cola', 'Este servicio de omaBOT no permite configurar la cola'],
  ['CheckSettingsView.svelte', 'se cambian al arrancar el daemon.', 'se cambian al arrancar el servicio de omaBOT.'],
  ['CheckpointsPanel.svelte', 'Comprobando el worktree…', 'Comprobando la carpeta de trabajo de la tarea…'],
  ['CheckpointsPanel.svelte', 'Se reemplazará el contenido del worktree.', 'Se reemplazará el contenido de la carpeta de trabajo de la tarea.'],
  ['PanelRoutines.svelte', 'Este daemon no permite activar', 'Este servicio de omaBOT no permite activar'],
  ['PermissionsTab.svelte', 'El conjunto se limita al worktree verificado de la tarea.', 'El conjunto se limita a la carpeta de trabajo verificada de la tarea.'],
  ['PermissionsTab.svelte', 'Solo en el worktree de la tarea.', 'Solo en la carpeta de trabajo de la tarea.'],
  ['RoutinesView.svelte', 'Sin conexión con el daemon.', 'Sin conexión con el servicio de omaBOT.'],
  ['RoutinesView.svelte', 'Este daemon no permite cambiar el estado', 'Este servicio de omaBOT no permite cambiar el estado'],
  ['TasksView.svelte', 'Conéctate con el daemon para cargar', 'Conéctate con el servicio de omaBOT para cargar'],
  // Segundo corte de #245: mismos criterios en el resto de textos visibles.
  ['AgentEditor.svelte', 'siempre en su worktree.', 'siempre en su carpeta de trabajo.'],
  ['AgentEditor.svelte', 'que permita el daemon.', 'que permita el servicio de omaBOT.'],
  ['CheckSettingsView.svelte', 'Este daemon todavía no permite cambiar dónde se comprueba.', 'Este servicio de omaBOT todavía no permite cambiar dónde se comprueba.'],
  ['CheckSettingsView.svelte', 'Se aplica al reiniciar el daemon.', 'Se aplica al reiniciar el servicio de omaBOT.'],
  ['Onboarding.svelte', 'Esta versión del daemon no admite', 'Esta versión del servicio de omaBOT no admite'],
  ['Onboarding.svelte', 'El daemon no ha podido confirmar', 'El servicio de omaBOT no ha podido confirmar'],
  ['SettingsView.svelte', 'Conecta con el daemon para revisar', 'Conecta con el servicio de omaBOT para revisar'],
  ['SystemView.svelte', 'Worktrees de tareas', 'Carpetas de trabajo de tareas'],
  ['SystemView.svelte', 'Logs del daemon', 'Logs del servicio de omaBOT'],
  ['SystemView.svelte', 'setup de worktree', 'preparación de la carpeta de trabajo'],
  ['SystemView.svelte', 'Borra los worktrees de tareas', 'Borra las carpetas de trabajo de tareas'],
  ['SystemView.svelte', 'de los worktrees que nadie está usando', 'de las carpetas de trabajo que nadie está usando'],
  ['TasksView.svelte', 'Conserva el PR y el worktree', 'Conserva el PR y la carpeta de trabajo'],
  ['UpdateNotice.svelte', 'El daemon instalado no admite', 'El servicio de omaBOT instalado no admite'],
  ['onboarding.ts', 'El daemon no puede conectar con D-Bus', 'El servicio de omaBOT no puede conectar con D-Bus'],
  ['onboarding.ts', 'El daemon usa el almacén temporal', 'El servicio de omaBOT usa el almacén temporal'],
  ['skill-file.ts', 'Actualiza el daemon de omaBOT para', 'Actualiza el servicio de omaBOT para'],
  ['task-grant.ts', 'si cambia el worktree verificado', 'si cambia la carpeta de trabajo verificada'],
  // Tercer corte de #245: «diff», «CI», «juez» y «fuera del prompt» en la interfaz.
  ['DiffPanel.svelte', 'Cargando el diff…', 'Cargando los cambios…'],
  ['DiffPanel.svelte', 'selecciona un fichero para ver su diff.', 'selecciona un fichero para ver sus cambios.'],
  ['DiffPanel.svelte', 'El diff es grande: algunos ficheros van sin trozos.', 'Hay muchos cambios: algunos ficheros aparecen sin el detalle de sus líneas.'],
  ['MergePanel.svelte', 'Ver el diff', 'Ver los cambios'],
  ['MergePanel.svelte', 'CI <strong', 'Comprobaciones del servidor <strong'],
  ['MergePanel.svelte', 'CI · Sin datos', 'Comprobaciones del servidor · Sin datos'],
  ['PrReadyCard.svelte', '(diff local)', '(en esta copia)'],
  ['PrReadyCard.svelte', 'Ficheros cambiados (diff local)', 'Ficheros cambiados en la tarea'],
  ['PrReadyCard.svelte', 'la base de la forja puede haber avanzado', 'la rama principal puede haber avanzado desde entonces'],
  ['CheckSettingsView.svelte', 'En la CI del repositorio', 'En el servidor del repositorio'],
  ['MemoryTab.svelte', 'fuera del prompt', 'el bot no la recibe'],
  ['PermissionsTab.svelte', 'juez de permisos', 'revisión automática de permisos'],
  // Cuarto corte de #245: la tarjeta «PR listo» dice «Comprobaciones», no «CI».
  ['pr-card.ts', "'CI en verde'", "'Comprobaciones en verde'"],
  ['pr-card.ts', "'CI en curso'", "'Comprobaciones en curso'"],
  ['pr-card.ts', "'CI en rojo'", "'Comprobaciones en rojo'"],
  ['pr-card.ts', "'Sin checks'", "'Sin comprobaciones'"],
  ['pr-card.ts', "'CI', detail", "'Comprobaciones', detail"],
  ['pr-card.ts', 'la forja no tiene checks para esta cabecera', 'el servidor no tiene comprobaciones para esta versión'],
  ['pr-card.ts', "ci: 'CI ✓'", "ci: 'Comprobaciones ✓'"],
  ['pr-card.ts', 'algún check ha fallado', 'alguna comprobación ha fallado'],
  ['CheckSettingsView.svelte', 'En modo CI se siguen', 'En modo servidor se siguen'],
  ['DiffPanel.svelte', 'Sin cambios respecto a la base.', 'Sin cambios respecto a la rama principal.'],
  // Quinto corte de #245: el indicador de controles de la tarea dice «Comprobaciones», no «CI».
  ['TaskCi.svelte', 'CI · {status.label}', 'Comprobaciones · {status}'],
];

test('Ficheros usa las traducciones de carpeta de trabajo de #245', () => {
  const source = readFileSync(new URL('../src/lib/WorktreeFiles.svelte', import.meta.url), 'utf8');
  const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
  for (const [key, wording] of [
    ['files.tree', 'Árbol de la carpeta de trabajo · solo lectura'],
    ['files.empty', 'Sin ficheros en la carpeta de trabajo.'],
    ['files.label', 'Ficheros de la carpeta de trabajo'],
  ]) {
    assert.ok(source.includes(`t('${key}', {}, $language)`), key);
    assert.equal(es[key], wording);
  }
});

test('los textos visibles de #245 nombran omaBOT y la carpeta de trabajo, no daemon ni worktree', () => {
  const files = new Map<string, string>();
  for (const [file] of visibleWording) {
    if (!files.has(file)) {
      files.set(file, readFileSync(new URL(`../src/lib/${file}`, import.meta.url), 'utf8'));
    }
  }
  for (const [file, oldText, newText] of visibleWording) {
    const source = files.get(file) ?? '';
    assert.ok(!source.includes(oldText), `${file} vuelve a mostrar «${oldText}»`);
    if (file === 'TaskCi.svelte') {
      const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
      assert.ok(source.includes("t('tasks.checks.title', { status: status.label }, $language)"));
      assert.equal(es['tasks.checks.title'], newText);
    } else if (file === 'TasksView.svelte') {
      const es = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8'));
      const key = newText.startsWith('Conéctate') ? 'tasks.offline' : 'tasks.resumeFailed';
      assert.ok(source.includes(`tr('${key}', {}, $language)`), key);
      assert.ok(es[key].includes(newText) && !es[key].includes(oldText), key);
    } else {
      assert.ok(source.includes(newText), `${file} debería mostrar «${newText}»`);
    }
  }
  // El identificador de entorno se conserva tal cual: solo cambia la frase que lo rodea.
  const aux = files.get('AuxModelsView.svelte') ?? '';
  assert.match(aux, /OMABOT_UTILITY_ENGINE fija/);
});
