import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { build } from 'vite';

// Monta solo la ficha del chat. El doble nunca llega a Tauri ni al visor del sistema.
const scenario = `
  import { mount, tick, unmount } from 'svelte';
  import Attachments from '/src/lib/Attachments.svelte';
  import { api } from '/src/lib/api';
  import { store } from '/src/lib/store.svelte';
  import { setLanguagePreference } from '/src/lib/i18n';

  // Los textos que se comprueban son los españoles, sea cual sea el idioma del equipo.
  setLanguagePreference('es');

  export async function run() {
    const calls = [];
    api.openBotLibraryFile = (bot, file) => new Promise((resolve, reject) => {
      calls.push({ bot, file, resolve, reject });
    });
    const show = (botId, ...ids) => mount(Attachments, {
      target: document.body,
      props: { botId, items: ids.map(id => ({ id, name: 'acta.pdf', kind: 'file', mime: 'application/pdf', size: 80 })) },
    });
    const buttons = () => document.querySelectorAll('button.open');
    const open = (bot, id, index = 0) => {
      const count = calls.length;
      buttons()[index].click();
      const call = calls[count];
      if (calls.length !== count + 1 || call.bot !== bot ||
          call.file.source !== 'attachment' || call.file.id !== id) throw Error('Entrega incorrecta');
      return call;
    };
    const first = show('uno', 'a', 'c');
    open('uno', 'a').reject(Error('fallo simulado'));
    await tick();
    const warning = document.querySelector('[role=alert]')?.textContent;
    if (!warning?.includes('acta.pdf') || !/intentar/i.test(warning)) throw Error('Falta aviso de reintento');
    if (document.documentElement.scrollWidth > innerWidth) throw Error('Aviso fuera de pantalla');
    open('uno', 'a').resolve();
    await tick();
    if (document.querySelector('[role=alert]') || store.notice) throw Error('Persiste el aviso');

    const previous = open('uno', 'a');
    open('uno', 'a').resolve();
    await tick();
    previous.reject(Error('intento anterior'));
    await tick();
    if (document.querySelector('[role=alert]') || store.notice) throw Error('Aviso de un intento anterior');

    // Dos archivos homónimos del mismo mensaje deben conservar sus propios avisos.
    const checkWarnings = async (first, second) => {
      await tick();
      const warned = button => !!button.nextElementSibling?.matches('[role=alert]');
      const [a, c] = buttons();
      if (warned(a) !== first || warned(c) !== second || store.notice) {
        throw Error('Avisos incorrectos para los adjuntos A y C. Se esperaba ' + [first, second]);
      }
    };
    for (const failFirst of [true, false]) {
      const a = open('uno', 'a');
      const c = open('uno', 'c', 1);
      if (failFirst) {
        a.reject();
        await checkWarnings(true, false);
        c.resolve();
      } else {
        c.resolve();
        await checkWarnings(false, false);
        a.reject();
      }
      await checkWarnings(true, false);
    }
    const c = open('uno', 'c', 1);
    await checkWarnings(true, false);
    const a = open('uno', 'a');
    c.reject();
    a.reject();
    await checkWarnings(true, true);
    open('uno', 'a').resolve();
    await checkWarnings(false, true);

    const late = open('uno', 'a');
    await unmount(first);
    show('dos', 'b');
    open('dos', 'b').resolve();
    await tick();
    late.reject(Error('respuesta anterior'));
    await tick();
    if (document.querySelector('[role=alert]') || store.notice) throw Error('Aviso de otra entrega');

    // Lo que adjunta la persona no tiene bot: se abre por su identificador y dice por qué no (#1668).
    const own = [];
    api.openAttachment = async id => { own.push(id); if (own.length === 1) throw 'no se abren lanzadores ni ejecutables'; };
    document.body.replaceChildren();
    show(undefined, 'mio');
    buttons()[0].click();
    await tick(); await tick();
    const reason = document.querySelector('[role=alert]')?.textContent ?? '';
    if (own[0] !== 'mio' || !reason.includes('acta.pdf') || !reason.includes('ejecutables')) throw Error('No dice por qué: ' + reason);
    buttons()[0].click();
    await tick(); await tick();
    if (own.length !== 2 || document.querySelector('[role=alert]')) throw Error('Persiste el aviso propio');
    return innerWidth + ' OK';
  }
`;

test('recupera el adjunto del chat y descarta el fallo de otro mensaje', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'attachments-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(process.cwd(), 'tests/attachment-scenario.js');
  const result = await build({
    logLevel: 'error',
    plugins: [{
      name: 'attachment-test',
      resolveId: id => id === entry ? id : null,
      load: id => id === entry ? scenario : null,
    }],
    build: { write: false, manifest: false,
      lib: { entry, name: 'attachmentsTest', formats: ['iife'] } },
  });
  const { output } = Array.isArray(result) ? result[0] : result;
  for (const asset of output) {
    await writeFile(join(dir, asset.fileName), asset.type === 'chunk' ? asset.code : asset.source);
  }
  const page = `<!doctype html><link rel="stylesheet" href="${output.find(a => a.fileName.endsWith('.css')).fileName}">
    <body><script src="${output[0].fileName}"></script><script>
      const report = text => parent.document.querySelector('output').textContent = text;
      attachmentsTest.run().then(report, report);
    </script>`;
  for (const width of [480, 1280]) {
    await t.test(`${width} px`, async t => {
      const html = join(dir, `index-${width}.html`);
      await writeFile(html, `<!doctype html><output></output>
        <iframe width="${width}" height="800" srcdoc="${page.replaceAll('"', '&quot;')}"></iframe>`);
      try {
        const { stdout } = await promisify(execFile)('chromium', [
          '--headless', '--disable-background-networking', '--disable-dev-shm-usage',
          `--user-data-dir=${join(dir, 'profile')}`, '--dump-dom', pathToFileURL(html).href,
        ], { timeout: 20000 });
        assert.equal(stdout.match(/<output>(.*?)<\/output>/s)?.[1], `${width} OK`);
      } catch (error) {
        if (error.code === 'ENOENT' || String(error).includes('setsockopt: Operation not permitted')) {
          return t.skip('Chromium ausente o bloqueado');
        }
        throw error;
      }
    });
  }
});
