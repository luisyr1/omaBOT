import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

async function checkForm({ mount, unmount, tick, Fields, store }) {
  const target = document.body;
  const form = { prompt: 'Prepara el resumen', steps: true, fields: [
    { id: 'audience', label: 'Destinatarios' },
    { id: 'parts', label: 'Secciones', kind: 'multi', options: ['Acuerdos', 'Fechas'], other: true },
  ] };
  const question = { id: 'resumen', bot_id: 'redactor', state: 'pending', form };
  const show = (q) => mount(Fields, { target, props: { question: q, form: q.form } });
  const failures = [];
  const check = (ok, reason) => { if (!ok) failures.push(reason); };
  const get = selector => target.querySelector(selector);
  const write = async value => {
    get('input').value = value;
    get('input').dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
  };
  const submit = () => get('[type=submit]').click();
  const answers = [];
  let release;
  store.answerForm = (q, values) => new Promise(resolve => {
    answers.push([q.id, values]);
    release = resolve;
  });
  const view = show(question);
  await write('   ');
  submit();
  await tick();
  check(document.activeElement === get('input') && get('[role=alert]'), 'Falta el foco o el aviso de Destinatarios');
  await write(' Equipo ');
  submit();
  await tick();
  submit();
  await tick();
  check(document.activeElement === get('.choice') && get('[role=alert]'), 'Falta el foco o el aviso de Secciones');
  get('.choice').click();
  await write(' Riesgos ');
  check(!get('[role=alert]') && !answers.length, 'Validación incorrecta');
  get('.actions [type=button]').click();
  await tick();
  check(get('input').value === ' Equipo ', 'Se perdió el texto al retroceder');
  submit();
  await tick();
  const kept = () => get('.choice').ariaChecked === 'true' && get('input').value === ' Riesgos ';
  check(kept(), 'Se perdió la selección al volver');
  if (document.documentElement.clientWidth) {
    check(document.documentElement.scrollWidth <= innerWidth, 'Desbordamiento horizontal');
  }
  submit();
  submit();
  await tick();
  check(answers.length === 1 && get('input').disabled, 'Envío duplicado o editable');
  release(false);
  await tick();
  check(kept() && !get('input').disabled, 'No conserva los datos tras el fallo');
  submit();
  release(true);
  await tick();
  submit();
  const expected = ['resumen', { audience: ['Equipo'], parts: ['Acuerdos', 'Riesgos'] }];
  check(JSON.stringify(answers) === JSON.stringify([expected, expected]), 'Reintento incorrecto o repetido tras el acuse');
  await unmount(view);

  const flat = { ...form, steps: false, skippable: true };
  const deadline = Date.now() + 60000;
  const second = show({ ...question, expires_at_ms: deadline, form: flat });
  submit();
  await tick();
  check(document.activeElement === get('input'), 'No enfoca el primer error entre varios campos');
  await write('Equipo');
  get('.choice').click();
  await tick();
  // El plazo vence antes de que se ejecute el temporizador o llegue el evento del chat.
  const now = Date.now;
  Date.now = () => deadline;
  submit();
  get('.actions [type=button]').click();
  Date.now = now;
  await tick();
  check(answers.length === 2 && get('input').disabled && get('[role=status]'), 'Admite respuestas fuera de plazo');
  await unmount(second);
  show({ ...question, expires_at_ms: Date.now() - 1, form: flat });
  await tick();
  get('.actions [type=button]').click();
  check(answers.length === 2 && get('input').disabled, 'Se puede saltar una pregunta caducada');
  if (failures.length) throw Error(failures.join(' · '));
}

// Compila el componente real sin servidor ni conexión al daemon.
const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'question-form-fields',
    enforce: 'pre',
    resolveId: id => id === './store.svelte' ? '\0fake-store' : null,
    load(id) {
      if (id === '\0fake-store') return 'export const store = { connected: true };';
      if (id === import.meta.filename) return `
        export { mount, unmount, tick } from 'svelte';
        export { default as Fields } from '/src/lib/QuestionFormFields.svelte';
        export { store } from './store.svelte';
      `;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, name: 'FormTest', formats: ['iife'] },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code + `\n(${checkForm})(FormTest)`;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) {
  test(`Chat de Redactor, formulario por pasos a ${width} px`, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', { runScripts: 'outside-only' });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      await dom.window.eval(script);
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'qform-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'test.js'), script + `.then(() => parent.document.title = 'ok ' + innerWidth,
      error => parent.document.title = String(error));`);
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc="<!doctype html><style>${css}</style><body><script src='test.js'></script>"></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
