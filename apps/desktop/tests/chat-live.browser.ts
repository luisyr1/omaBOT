// La conversación en vivo con el componente y la tienda reales (datos ficticios): sigue el final al
// llegar texto, no mueve lo que se lee, cuenta lo nuevo y pliega las preguntas respondidas.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('la conversación llega con continuidad y las preguntas se pliegan al responder', async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false }, logLevel: 'error',
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let driverPort = 0;
  const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
    const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, {
      method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const result = await response.json() as { value?: any };
    if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
    return result.value;
  };
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
      return;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome',
      'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1000,800'] } } } })).sessionId;
    const run = (script: string) => wd('POST', `/session/${session}/execute/sync`, { script, args: [] });
    /** Espera dos fotogramas: el desplazamiento se corrige antes de pintar. */
    const frames = () => wd('POST', `/session/${session}/execute/async`, {
      script: 'const done = arguments[0]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)));', args: [] });
    const fromEnd = () => run('const v = document.querySelector(".thread"); return Math.round(v.scrollHeight - v.scrollTop - v.clientHeight)');
    const moving = () => run('return document.getAnimations().filter((a) => a.effect.target?.matches?.(".row, .inner")).length');
    const open = async (scene: string) => {
      await wd('POST', `/session/${session}/url`, { url: `http://127.0.0.1:${appPort}/tests/fixtures/chat-live.html` });
      await until(() => run('return !!window.__chat && !!document.querySelector("#msg")'));
      await run(`window.__chat.scene(${JSON.stringify(scene)})`);
      await frames();
    };

    await open('largo');
    assert.equal(await run('return document.querySelectorAll(".row").length'), 200);
    assert.ok(await fromEnd() <= 1, 'se abre por el final');
    assert.equal(await moving(), 0, 'al abrir, el historial no se anima');
    await new Promise((resolve) => setTimeout(resolve, 600));

    // Texto que llega: sigue abajo con cada trozo, también si un trozo trae muchas líneas.
    await run('window.__chat.delta("vivo", "")');
    await frames();
    assert.match(await run('return document.querySelector("[data-msg=vivo] .activity").textContent'), /Pensando…/);
    await run('window.__chat.tool("vivo", "Read", "informe.md")');
    await frames();
    assert.match(await run('return document.querySelector("[data-msg=vivo] .activity").textContent'), /Read · informe\.md/);
    for (let i = 0; i < 6; i++) {
      await run(`window.__chat.delta("vivo", ${JSON.stringify(`Párrafo ${i}.\n\n`.repeat(i + 1))})`);
      await frames();
      assert.ok(await fromEnd() <= 1, `el trozo ${i} deja el final fuera de la vista`);
    }
    const height = () => run('return document.querySelector(".inner").offsetHeight');
    await run('window.__chat.done("vivo", "Una línea.")');
    await frames();
    const before = await height();
    await run('window.__chat.delta("otro", "Una línea.")');
    await frames();
    const streaming = await height();
    await run('window.__chat.done("otro", "Una línea.")');
    await frames();
    assert.equal(await height(), streaming, 'al terminar de escribir, nada cambia de sitio');
    assert.ok(streaming > before);

    // Subir poco a poco mientras llega texto: nadie devuelve al final; al llegar abajo, se vuelve a seguir.
    await run('window.__chat.delta("largo", "Línea.\\n\\n".repeat(20))');
    await frames();
    const middle = await run('const r = document.querySelector(".thread").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }');
    for (const step of [20, 40]) {
      await run('const v = document.querySelector(".thread"); v.scrollTop = v.scrollHeight');
      await frames();
      assert.ok(await fromEnd() <= 1);
      await run('window.__writing = setInterval(() => window.__chat.delta("largo", "Más.\\n\\n"), 30)');
      for (let i = 0; i < 3; i++) {
        await wd('POST', `/session/${session}/goog/cdp/execute`, { cmd: 'Input.dispatchMouseEvent', params: { type: 'mouseWheel', ...middle, deltaX: 0, deltaY: -step } });
        await new Promise((resolve) => setTimeout(resolve, 120));
      }
      await new Promise((resolve) => setTimeout(resolve, 300));
      const at = await run('return document.querySelector(".thread").scrollTop');
      await new Promise((resolve) => setTimeout(resolve, 300));
      assert.equal(await run('return document.querySelector(".thread").scrollTop'), at, `pasos de ${step} px: se queda donde se lee`);
      assert.ok(await fromEnd() > 100, `pasos de ${step} px: devuelve al final`);
      await run('const v = document.querySelector(".thread"); v.scrollTop = v.scrollHeight');
      await new Promise((resolve) => setTimeout(resolve, 300));
      await run('clearInterval(window.__writing)');
      await frames();
      assert.ok(await fromEnd() <= 1, 'al final se vuelve a seguir');
    }
    await run('window.__chat.done("largo", "Una línea.")');
    await frames();
    await new Promise((resolve) => setTimeout(resolve, 400));

    // Subir mientras lo último aún se desliza: lo que se empieza a leer no sigue moviéndose.
    const drift = await wd('POST', `/session/${session}/execute/async`, { args: [], script: `const done = arguments[0], view = document.querySelector('.thread');
      window.__chat.delta('tarde', 'Línea.\\n\\n'.repeat(6));
      const next = (n, run) => requestAnimationFrame(() => (n ? next(n - 1, run) : run()));
      next(2, () => {
        const sliding = document.getAnimations().some((a) => a.effect.target.matches?.('.inner'));
        view.scrollTop -= 400;
        next(1, () => {
          const row = [...document.querySelectorAll('.row')].find((r) => r.getBoundingClientRect().bottom > view.getBoundingClientRect().top + 50);
          const top = row.getBoundingClientRect().top;
          setTimeout(() => done({ sliding, moved: Math.abs(row.getBoundingClientRect().top - top) }), 450);
        });
      });` });
    assert.equal(drift.sliding, true, 'se prueba a mitad del deslizamiento');
    assert.ok(drift.moved < 1, `lo que se lee se mueve ${drift.moved} px al terminar de deslizarse`);
    await run('window.__chat.done("tarde", "Una línea."); document.querySelector(".to-end button")?.click()');
    await frames();

    // Leyendo arriba: ni lo que llega ni lo que se recupera por encima mueve lo que se mira.
    await run('document.querySelector(".thread").scrollTo(0, 3000)');
    await until(() => run('return !!document.querySelector(".to-end button")'));
    await frames();
    const reading = `const v = document.querySelector('.thread').getBoundingClientRect().top;
      const row = window.__row ??= [...document.querySelectorAll('.row')].find((r) => r.getBoundingClientRect().bottom > v);
      return Math.round(row.getBoundingClientRect().top - v);`;
    const place = await run(reading);
    await run('window.__chat.message("coordi", "Uno"); window.__chat.message("coordi", "Dos"); window.__chat.message(null, "Mío")');
    await frames();
    assert.ok(Math.abs(await run(reading) - place) <= 1, 'lo que llega por abajo mueve lo que se lee');
    assert.equal(await run('return document.querySelector(".to-end button").getAttribute("aria-label")'), 'Bajar al final: 2 mensajes nuevos');
    await run('window.__chat.prepend(15)');
    await frames();
    assert.ok(Math.abs(await run(reading) - place) <= 1, 'recuperar mensajes por arriba mueve lo que se lee');
    await run('document.querySelector(".to-end button").click()');
    await frames();
    assert.ok(await fromEnd() <= 1);
    assert.equal(await run('return !document.querySelector(".to-end") && document.activeElement.id === "msg"'), true, 'el foco pasa al mensaje');

    // Copiar un mensaje lo confirma.
    await run(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.__copied = text; } } });
      [...document.querySelectorAll('[aria-label="Copiar el mensaje"]')].at(-1).click()`);
    await until(() => run('return document.body.textContent.includes("Mensaje copiado")'));
    assert.equal(await run('return window.__copied'), 'Mío');

    const settled = async (selector: string, label: string) => {
      await frames();
      await until(async () => await moving() === 0);
      const bounds = () => run(`const view = document.querySelector('.thread').getBoundingClientRect();
        const message = document.querySelector(${JSON.stringify(selector)});
        if (!message) return null;
        const rect = message.getBoundingClientRect();
        return { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right,
          visible: rect.top >= view.top && rect.bottom <= view.bottom && rect.left >= view.left && rect.right <= view.right };`);
      const before = await bounds();
      await frames();
      const after = await bounds();
      assert.ok(before && after && after.visible, `${label}: el mensaje no está completamente visible`);
      for (const edge of ['top', 'bottom', 'left', 'right']) {
        assert.ok(Math.abs(before[edge] - after[edge]) < 1, `${label}: la posición sigue cambiando`);
      }
      assert.ok(await fromEnd() <= 1, `${label}: el final queda fuera de la vista`);
    };

    // Quitar un adjunto y enviar varias veces en un historial largo, también después del deslizamiento.
    for (let i = 0; i < 5; i++) {
      await run('window.__chat.attach()');
      await until(() => run('return document.querySelectorAll(".drafts button.x").length === 3'));
      await run('document.querySelectorAll(".drafts button.x").forEach((button) => button.click())');
      await until(() => run('return !document.querySelector(".drafts")'));
      await run(`const input = document.querySelector('#msg'); input.value = 'Envío ${i}'; input.dispatchEvent(new Event('input', { bubbles: true }));`);
      await frames();
      if (i === 4) {
        // Confirma en el mismo fotograma en que se observa la animación de la fila pendiente.
        const confirmedWhileMoving = await wd('POST', `/session/${session}/execute/async`, { args: [], script: `
          const done = arguments[0], deadline = performance.now() + 2000;
          const check = () => {
            const pending = document.querySelector('.pending');
            const row = pending?.querySelector('.bubble')?.textContent.trim() === 'Envío ${i}' ? pending.closest('.row') : null;
            if (row?.getAnimations().some((animation) => animation.playState === 'running')) {
              window.__chat.confirmSend('enviado-${i}');
              done(true);
            } else if (performance.now() >= deadline) done(false);
            else requestAnimationFrame(check);
          };
          document.querySelector('form.composer').requestSubmit();
          check();` });
        assert.equal(confirmedWhileMoving, true, 'la confirmación rápida necesita una fila pendiente en movimiento');
      } else {
        await run('document.querySelector("form.composer").requestSubmit()');
        await until(() => run(`return [...document.querySelectorAll('.pending')].some((el) => el.textContent.includes('Envío ${i}'))`));
        await settled('.pending .bubble', `envío ${i} pendiente`);
        await run(`window.__chat.confirmSend('enviado-${i}')`);
      }
      await until(() => run(`return !document.querySelector('.pending') && !!document.querySelector('[data-msg="enviado-${i}"] .bubble')`));
      assert.equal(await run(`return [...document.querySelectorAll('.bubble')].filter((el) => el.textContent.trim() === 'Envío ${i}').length`), 1);
      await settled(`[data-msg="enviado-${i}"] .bubble`, `envío ${i} confirmado`);
    }

    // Un permiso: si falla, la tarjeta sigue; respondido, se pliega a una línea y el foco no se pierde.
    await open('charla');
    await run('window.__chat.ask("permiso"); window.__chat.failNextAnswer()');
    await until(() => run('return !!document.querySelector("section.question")'));
    await run('document.querySelector("button.option").focus(); document.activeElement.click()');
    await until(() => run('return !!document.querySelector("section.question [role=alert]")'));
    assert.equal(await run('return document.querySelectorAll(".settled").length'), 0);
    await run('document.querySelector("button.option").click()');
    await until(() => run('return !document.querySelector("section.question")'));
    assert.match(await run('return document.querySelector(".settled summary").textContent.replace(/\\s+/g, " ").trim()'),
      /^Respondiste «Permitir» Abre una página de «calendario\.example»$/);
    assert.equal(await run('return document.activeElement.id'), 'msg');
    await frames();
    assert.ok(await fromEnd() <= 1);
    // Con riesgo alto no se empuja a permitir: las dos opciones pesan igual.
    await run('window.__chat.ask("riesgo")');
    await until(() => run('return !!document.querySelector("section.question")'));
    assert.equal(await run('return document.querySelectorAll(".option.main").length'), 0);

    // Parar: un solo botón principal en la caja; el mensaje dice qué cancela y la cabecera solo
    // lo ofrece con las páginas abiertas, cuando no hay ni caja ni mensaje.
    await open('charla');
    await run('window.__chat.state("coordi", "working"); window.__chat.delta("turno", "> cita\\n\\n- uno\\n  - dos")');
    await until(() => run('return !!document.querySelector(".composer .stop")'));
    const controls = () => run(`return [...document.querySelectorAll('main button')].map((b) => b.getAttribute('aria-label') || b.textContent.trim())
      .filter((name) => /^(Cancelar|Parar)/.test(name))`);
    assert.deepEqual(await controls(), ['Cancelar este turno de Coordi', 'Parar a Coordi']);
    assert.equal(await run('return document.querySelector("[data-msg=turno] .cancel-turn").textContent.trim()'), 'Cancelar este turno');
    assert.equal(await run('return !!document.querySelector("[data-msg=turno] blockquote") && !!document.querySelector("[data-msg=turno] li li")'), true);
    await run('document.querySelector("button[aria-label=Páginas]").click()');
    await until(() => run('return !document.querySelector(".composer")'));
    assert.deepEqual(await controls(), ['Cancelar este turno de Coordi', 'Parar']);

    // Con movimiento reducido, lo nuevo aparece en su sitio.
    await wd('POST', `/session/${session}/goog/cdp/execute`, { cmd: 'Emulation.setEmulatedMedia',
      params: { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] } });
    await open('charla');
    await new Promise((resolve) => setTimeout(resolve, 600));
    await run('window.__chat.message("coordi", "Sin moverse")');
    await frames();
    assert.equal(await moving(), 0);
    assert.ok(await fromEnd() <= 1);
  } finally {
    if (session) await wd('DELETE', `/session/${session}`).catch(() => {});
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function until(probe: () => Promise<unknown>): Promise<void> {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error('Se agotó la espera');
}
