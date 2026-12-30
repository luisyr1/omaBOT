import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { createServer } from './vite-server.ts';
import { COLUMNS, DISPATCH_LABELS, TASK_LABELS, duration, taskBotLine, taskStatus, taskActionFailureMessage, when } from '../src/lib/tasks.ts';
import { KINDS, STATE_LABELS } from '../src/lib/mascot.ts';
import { MASCOT_COLORS } from '../src/lib/mascotPalette.ts';
import { CATEGORIES } from '../src/lib/timeline-view.ts';
import { TURN_ORIGIN_LABELS } from '../src/lib/types.ts';
import { turnLineLabel } from '../src/lib/right-panel.ts';
import { parse } from 'svelte/compiler';
import { detectLanguage, formatMessage, translate } from '../src/lib/i18n-core.ts';

const spanish = JSON.parse(readFileSync(new URL('../src/locales/es.json', import.meta.url), 'utf8')) as Record<string, string>;
const english = JSON.parse(readFileSync(new URL('../src/locales/en.json', import.meta.url), 'utf8')) as Record<string, string>;

test('los diccionarios de traducción contienen las mismas claves', () => {
  assert.deepEqual(Object.keys(english).sort(), Object.keys(spanish).sort());
  const params = (text: string) => (text.match(/\{[^{}]+\}/g) ?? []).sort();
  for (const key of Object.keys(spanish)) {
    assert.ok(spanish[key].trim() && english[key].trim(), key);
    assert.deepEqual(params(english[key]), params(spanish[key]), key);
  }
});

const families = new Map<string, readonly string[]>([
  ['activity.category.', CATEGORIES],
  ['activity.origin.', Object.keys(TURN_ORIGIN_LABELS)],
  ['activity.bot.', Object.keys(STATE_LABELS)],
  ['activity.dispatch.', Object.keys(DISPATCH_LABELS)],
  ['tasks.bot.', Object.keys(STATE_LABELS)],
  ['tasks.dispatch.', Object.keys(DISPATCH_LABELS)],
  ['tasks.state.', Object.keys(TASK_LABELS)],
  ['tasks.column.', COLUMNS.map(column => column.id)],
  ['workInbox.state.', ['pending', 'in_progress', 'waiting', 'resolved']],
  ['workInbox.ask.', ['done', 'waiting']],
  ['workInbox.asked.', ['done', 'waiting']],
  ['workInbox.wanted.', ['done', 'waiting']],
  ['workInbox.failure.', ['unfinished', 'unchanged', 'failed', 'stopped', 'interrupted']],
  ['tasks.panel.', ['activity', 'files', 'diff', 'checkpoints', 'terminal', 'merge']],
]);

// Recorrer solo el marcado evita confundir clases, eventos y código con texto visible.
function untranslated(source: string, es = spanish, en = english): string[] {
  const issues: string[] = [];
  function checkKey(key: string) {
    if (!Object.hasOwn(es, key) || !Object.hasOwn(en, key)) issues.push(String(key));
  }
  function visit(value: unknown): void {
    if (!value || typeof value !== 'object') return;
    const node = value as Record<string, unknown>;
    if (node.type === 'StyleDirective') return;
    if (node.type === 'Attribute' && !['aria-label', 'aria-description', 'title', 'alt', 'placeholder'].includes(String(node.name))) return;
    if (node.type === 'Text' && /\p{L}/u.test(String(node.data))) issues.push(String(node.data).trim());
    if (node.type === 'ExpressionTag') {
      checkExpression(node.expression);
      return;
    }
    Object.values(node).forEach(visit);
  }
  function checkExpression(value: unknown): void {
    const node = value as Record<string, any>;
    if (node.type === 'Literal' && typeof node.value === 'string' && /\p{L}/u.test(node.value)) issues.push(node.value);
    if (node.type === 'TemplateLiteral') {
      for (const part of node.quasis) if (/\p{L}/u.test(part.value.raw)) issues.push(part.value.raw);
      node.expressions.forEach(checkExpression);
    }
    if (node.type === 'ConditionalExpression') {
      checkExpression(node.consequent);
      checkExpression(node.alternate);
    }
    if (node.type === 'LogicalExpression') {
      if (node.operator !== '&&') checkExpression(node.left);
      checkExpression(node.right);
    }
    if (node.type === 'CallExpression' && ['t', 'tr'].includes(node.callee.name)) {
      const arg = node.arguments[0];
      if (arg?.type === 'TemplateLiteral' && arg.expressions.length === 1) {
        const prefix = arg.quasis[0].value.raw;
        const values = families.get(prefix);
        if (!values || arg.quasis[1].value.raw) issues.push(prefix);
        else for (const value of values) checkKey(prefix + value);
        return;
      }
      checkKey(arg?.value);
    }
  }
  visit(parse(source, { modern: true }).fragment);
  return issues;
}

test('detecta texto, atributos, expresiones y claves ausentes sin confundir datos y clases', () => {
  const source = `<button class="btn" aria-label="Cerrar" title={\`Abrir \${name}\`}>Salir</button>
    <p>{busy ? 'Waiting' : name} {t('missing.key', {}, $language)}</p>`;
  assert.deepEqual(untranslated(source).sort(), ['Abrir ', 'Cerrar', 'Salir', 'Waiting', 'missing.key']);
});

test('detecta alternativas visibles, incluidas las anidadas en atributos', () => {
  const source = `<p class={kind || 'normal'} style:height="{height}px" title={hint ?? 'Ayuda'}>
    {result || '(vacío)'} {ready && (name ?? 'Sin nombre')}
    {result || t('activity.emptyResult', {}, $language)} {value ?? t('missing.key')}
  </p>`;
  assert.deepEqual(untranslated(source), ['Ayuda', '(vacío)', 'Sin nombre', 'missing.key']);
});

test('detecta una categoría ausente en ambos idiomas aunque existan las demás', () => {
  const es = { ...spanish };
  const en = { ...english };
  delete es['activity.category.error'];
  delete en['activity.category.error'];
  const source = '<span>{t(`activity.category.${category}`, {}, $language)}</span>';
  assert.deepEqual(untranslated(source, es, en), ['activity.category.error']);
});

// taskStatus calcula estas dos familias fuera del marcado de Svelte.
function missingStatusKeys(es = spanish, en = english) {
  const states = [...Object.keys(TASK_LABELS), 'blocked', 'seen', 'unseen', 'unknown'];
  return states.flatMap(key => [`tasks.state.${key}`, `tasks.guidance.${key}`])
    .filter(key => !Object.hasOwn(es, key) || !Object.hasOwn(en, key));
}

test('taskStatus tiene etiqueta y guía en ambos idiomas incluso para entregas y estados desconocidos', () => {
  assert.deepEqual(missingStatusKeys(), []);
  const es = { ...spanish };
  const en = { ...english };
  for (const key of ['tasks.guidance.pending', 'tasks.state.blocked', 'tasks.guidance.seen', 'tasks.state.unseen', 'tasks.guidance.unknown']) {
    delete es[key];
    delete en[key];
    assert.deepEqual(missingStatusKeys(es, en), [key]);
    es[key] = spanish[key];
    en[key] = english[key];
  }
  for (const lang of ['es', 'en'] as const) {
    const dict = lang === 'es' ? spanish : english;
    for (const status of [
      ...Object.keys(TASK_LABELS).map(state => taskStatus(state, undefined, lang)),
      taskStatus('assigned', { state: 'blocked' }, lang),
      taskStatus('assigned', { state: 'done', seen: true }, lang),
      taskStatus('assigned', { state: 'done' }, lang),
      taskStatus('future', undefined, lang),
    ]) {
      assert.equal(status.label, dict[`tasks.state.${status.key}`]);
      assert.equal(status.guidance, dict[`tasks.guidance.${status.key}`]);
    }
  }
});

test('las formas y los colores de las mascotas tienen traducción', () => {
  for (const dict of [spanish, english]) {
    for (const kind of KINDS) assert.ok(dict[`mascot.shape.${kind}`], kind);
    for (const { id } of MASCOT_COLORS) assert.ok(dict[`mascot.color.${id}`], id);
  }
});

test('los paneles traducidos no conservan literales visibles', () => {
  for (const file of [
    'TerminalPanel.svelte', 'WorktreeFiles.svelte', 'TasksView.svelte', 'ActivityPanel.svelte',
    'TaskCi.svelte', 'TaskBot.svelte', 'GoalPanel.svelte', 'PublishedWorkView.svelte', 'PublishedWorkSources.svelte', 'WorkOrderTitle.svelte',
  ]) {
    const source = readFileSync(new URL(`../src/lib/${file}`, import.meta.url), 'utf8');
    assert.deepEqual(untranslated(source), [], file);
  }
});

test('Tareas y Actividad traducen estados y conservan el idioma predeterminado y los detalles externos', () => {
  const work = { state: 'done' } as const;
  const line = { id: 1, ts_ms: 1, kind: 'done', count: 2 } as const;
  const date = new Date(2020, 0, 5, 12).getTime();
  assert.deepEqual(taskStatus('assigned', work), taskStatus('assigned', work, 'es'));
  assert.equal(taskStatus('assigned', work, 'en').label, 'report to review');
  assert.equal(taskStatus('awaiting_merge', undefined, 'en').guidance, 'The PR is ready. You decide whether to merge it.');
  assert.deepEqual(turnLineLabel(line), turnLineLabel(line, 'es'));
  assert.equal(turnLineLabel(line, 'en').text, '2 turns finished');
  assert.equal(when(date), when(date, 'es'));
  assert.match(when(date, 'en'), /Jan/);
  assert.equal(duration(1500), '1,5 s');
  assert.equal(duration(1500, 'en'), '1.5 s');
  assert.equal(taskActionFailureMessage(null, 'en'), 'check the task status');
  for (const language of ['es', 'en'] as const) {
    const detail = 'motor: {error} || ??';
    assert.equal(taskActionFailureMessage(detail, language), detail);
    assert.ok(translate('activity.saveError', language, { error: detail }).endsWith(detail));
  }
});

test('renderiza Tareas y Actividad en ambos idiomas, incluidas órdenes y etiquetas accesibles', async () => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  try {
    const { render } = await vite.ssrLoadModule('svelte/server');
    const { languagePreference } = await vite.ssrLoadModule('/src/lib/i18n.ts');
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    const { default: Tasks } = await vite.ssrLoadModule('/src/lib/TasksView.svelte');
    const { default: Activity } = await vite.ssrLoadModule('/src/lib/ActivityPanel.svelte');
    Object.assign(store, { connection: { state: 'connected', socket: '' }, tasks: [], bots: [], taskLoadState: 'ready' });
    const target = { kind: 'bot', id: 'demo' };
    const bot = { id: 'demo', name: 'Luna', engine: 'fake', mascot_seed: 1, created_at_ms: 1, channel_id: 'canal',
      mascot: { kind: 'circulo', color: '#7aa2f7' } };
    const task = {
      id: 'demo-pr', title: 'Revisar guía', state: 'pr_open', pr_number: 42, assigned_bot_id: bot.id,
      created_at_ms: 1, updated_at_ms: 1,
    };
    for (const [lang, empty, label, filter, commands] of [
      ['es', 'Todavía no hay tareas', 'Panel de tareas y bots', 'Filtrar por tipo', 'No hay órdenes en la actividad cargada.'],
      ['en', 'No tasks yet', 'Tasks and bots panel', 'Filter by type', 'No commands in the loaded activity.'],
    ] as const) {
      languagePreference.set(lang);
      store.tasks = [];
      store.bots = [bot];
      const tasks = render(Tasks, { props: { taskId: null, botId: null } }).body;
      assert.ok(tasks.includes(empty) && tasks.includes(`aria-label="${label}"`), lang);
      const group = lang === 'es' ? 'Actividad por bot' : 'Activity by bot';
      assert.ok(tasks.includes(`role="group" aria-label="${group}"`), lang);
      const pet = lang === 'es' ? 'Mascota círculo azul, en reposo' : 'blue circle mascot, idle';
      assert.ok(tasks.includes(`aria-label="${pet}"`), lang);
      assert.ok(render(Activity, { props: { target } }).body.includes(`aria-label="${filter}"`), lang);
      assert.ok(render(Activity, { props: { target, commandsOnly: true } }).body.includes(commands), lang);

      store.tasks = [task];
      const selected = render(Tasks, { props: { taskId: task.id, botId: null } }).body;
      const checks = lang === 'es' ? 'Comprobaciones · Esperando la versión del PR' : 'Checks · Waiting for the PR revision';
      const goal = lang === 'es' ? 'Seguir hasta cumplir el objetivo' : 'Keep working until the goal is met';
      assert.ok(selected.includes(checks) && selected.includes(`aria-label="${goal}"`), lang);
      assert.ok(selected.includes(bot.name) && selected.includes(task.title), lang);
      assert.equal(translate('tasks.checks.retry', lang, { number: 42 }), lang === 'es'
        ? 'Reintentar consulta de controles del PR #42' : 'Retry loading checks for PR #42');
      const at = { task_id: task.id, bot_id: bot.id, place: 'here', since_ms: 1 } as const;
      assert.equal(taskBotLine(at, bot.name, undefined, 120001, lang).text, lang === 'es'
        ? 'Luna trabaja en esta tarea desde hace 2 min.' : 'Luna is working on this task (2 min).');
    }
  } finally {
    await vite.close();
  }
});

test('la tarjeta de preguntas actualiza el origen de eventos al cambiar de idioma', async () => {
  const vite = await createServer({ server: { middlewareMode: true, hmr: false, ws: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    const { render } = await vite.ssrLoadModule('svelte/server');
    const { languagePreference } = await vite.ssrLoadModule('/src/lib/i18n.ts');
    const { default: Card } = await vite.ssrLoadModule('/src/lib/QuestionCard.svelte');
    const question = { id: 'q', bot_id: 'b', question: '¿Continuar?', urgency: 'normal', state: 'pending', created_at_ms: 1, origin: 'event' };
    for (const [lang, label] of [['es', 'Servicio de proyectos'], ['en', 'Project service']] as const) {
      languagePreference.set(lang);
      assert.ok(render(Card, { props: { question } }).body.includes(label), lang);
    }
  } finally {
    await vite.close();
  }
});

test('Ficheros traduce el árbol, el estado vacío y el editor sin alterar la ruta', () => {
  assert.equal(translate('files.tree', 'en'), 'Working folder tree · read-only');
  assert.equal(translate('files.empty', 'en'), 'No files in the working folder.');
  assert.equal(translate('files.label', 'en'), 'Files in the working folder');
  const params = { path: 'docs/guía.md' };
  assert.equal(translate('files.editor', 'es', params), 'Editor Markdown de docs/guía.md');
  assert.equal(translate('files.editor', 'en', params), 'Markdown editor for docs/guía.md');
});

test('la terminal traduce la etiqueta y conserva el detalle del error', () => {
  assert.equal(translate('terminal.label', 'es'), 'Terminal en solo lectura');
  assert.equal(translate('terminal.label', 'en'), 'Read-only terminal');
  const params = { error: 'E42' };
  assert.equal(translate('terminal.openError', 'es', params), 'No se pudo abrir la terminal: E42');
  assert.equal(translate('terminal.openError', 'en', params), 'Could not open the terminal: E42');
});

test('detecta inglés y usa español para otros idiomas del sistema', () => {
  assert.equal(detectLanguage('en-GB'), 'en');
  assert.equal(detectLanguage('es-ES'), 'es');
  assert.equal(detectLanguage(undefined), 'es');
});

test('traduce mensajes y sustituye parámetros', () => {
  assert.equal(translate('appearance.title', 'en'), 'Appearance');
  assert.equal(translate('language.label', 'en'), 'Interface language');
  assert.equal(formatMessage('Hola, {name}. Tienes {count} avisos.', { name: 'Ada', count: 2 }), 'Hola, Ada. Tienes 2 avisos.');
});
