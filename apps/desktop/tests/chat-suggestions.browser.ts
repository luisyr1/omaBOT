import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('Chat: los botones reales conservan trabajo y una captura pendiente vuelve a su canal', async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }

  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') {
        t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
        return;
      }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, {
        method,
        headers: { 'content-type': 'application/json' },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await waitUntil(async () => {
      try { return (await wd('GET', '/status')).ready; } catch { return false; }
    }, driver);
    const created = await wd('POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'],
      } } },
    });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const click = async (using: 'css selector' | 'xpath', value: string) => {
      const found = await command('POST', '/element', { using, value });
      await command('POST', `/element/${found['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    };
    const key = async (value: string) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }],
    });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/chat-suggestions.html` });
    await waitUntil(() => execute('return document.querySelectorAll("button.chip").length > 0'));

    await click('xpath', "//button[normalize-space()='Ver ejemplo con datos simulados']");
    await click('xpath', "//button[normalize-space()='Ver este ejemplo en el chat']");
    await waitUntil(() => execute('return !!document.querySelector(".pack-trial-result")'));
    assert.equal(await execute('return window.__test.trialChannel()'), 'canal-general', 'el ejemplo se liga al canal abierto');
    assert.match(await execute('return document.querySelector(".pack-trial-result").textContent'), /Ejemplo fijo · datos simulados/);
    assert.equal(await execute('return document.activeElement.matches(".pack-trial-result")'), true, 'el chat desplaza y enfoca la tarjeta');
    assert.deepEqual(await execute('return window.__test.sends'), [], 'mostrar el ejemplo no llama a sendMessage');
    await execute("window.__test.setChannel('otro')");
    assert.equal(await execute('return !!document.querySelector(".pack-trial-result")'), false, 'no se muestra en otro canal');
    await execute("window.__test.setChannel('general')");
    await waitUntil(() => execute('return !!document.querySelector(".pack-trial-result")'));
    await click('xpath', "//button[normalize-space()='Cerrar resultado']");
    assert.equal(await execute('return !!document.querySelector(".pack-trial-result")'), false, 'se puede cerrar');
    assert.deepEqual(await execute('return window.__test.sends'), [], 'cerrar tampoco envía un mensaje');

    await click('css selector', 'button.chip');
    await waitUntil(async () => (await execute('return window.__test.sends.length')) === 1);
    // El primer envío simulado ya terminó cuando llega el segundo clic del doble clic.
    await execute('document.querySelector("button.chip").dispatchEvent(new MouseEvent("click", {bubbles:true, detail:2}))');
    assert.deepEqual(await execute('return window.__test.sends'), [{
      channel: 'canal-general', text: 'Explícame omaBOT con un ejemplo',
    }], 'el envío desde vacío debe ser único y usar el ID del canal abierto');

    await execute("const input=document.querySelector('textarea#msg'); input.value='borrador de prueba'; input.dispatchEvent(new Event('input',{bubbles:true}))");
    await click('css selector', 'button.chip');
    await waitUntil(() => execute('return !!document.querySelector(".suggestion-confirm")'));
    assert.match(await execute('return document.querySelector("#suggestion-description").textContent'), /Explícame omaBOT con un ejemplo/);
    assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Volver al borrador');
    assert.equal(await execute('return window.__test.sends.length'), 1, 'el texto preparado no se envía al pulsar una sugerencia');
    await click('xpath', "//button[normalize-space()='Volver al borrador']");
    assert.equal(await execute('return document.querySelector("textarea#msg").value'), 'borrador de prueba');
    assert.equal(await execute('return !!document.querySelector(".suggestion-confirm")'), false);

    await execute(`return import('/src/lib/store.svelte.ts').then(async ({store}) => {
      await window.__test.unmountChat();
      store.setDraft('canal-general', '', 'cita-ficticia');
      window.__test.mountChat();
    })`);
    await waitUntil(() => execute('return !!document.querySelector(".replying")'));
    await click('css selector', 'button.chip');
    await click('xpath', "//button[normalize-space()='Volver al borrador']");
    assert.equal(await execute('return !!document.querySelector(".replying")'), true);
    assert.equal(await execute('return document.querySelector("textarea#msg").value'), '');
    await click('css selector', 'button.chip');
    const connect = (state: 'connected' | 'disconnected') => execute(
      `return import('/src/lib/store.svelte.ts').then(({store}) => { store.connection.state = '${state}'; })`,
    );
    await connect('disconnected');
    await waitUntil(() => execute('return !!document.querySelector(".offline-title")'));
    assert.equal(await execute('return document.activeElement.id'), 'msg');
    const serviceCommands = [
      '/usr/bin/omabot service enable --ahora',
      '"$HOME/.local/bin/omabot" service install',
      '"$HOME/.local/bin/omabot" service enable --ahora',
    ];
    assert.deepEqual(await execute('return [...document.querySelectorAll(".offline-command code")].map((el) => el.textContent)'),
      serviceCommands, 'las órdenes no dependen del PATH de la terminal');
    assert.deepEqual(await execute(`const copied = [];
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { copied.push(text); } } });
      document.querySelectorAll('.offline-command button').forEach((button) => button.click());
      delete navigator.clipboard;
      return copied;`), serviceCommands, 'cada botón copia la orden que muestra');
    await connect('connected');
    await waitUntil(() => execute('return !!document.querySelector("button.chip:enabled")'));
    assert.equal(await execute('return document.activeElement.id'), 'msg');
    assert.equal(await execute('return !!document.querySelector(".suggestion-confirm")'), false);
    assert.equal(await execute('return window.__test.sends.length'), 1);

    await execute(`const input = document.querySelector('#msg');
      input.value = 'respuesta de prueba';
      input.dispatchEvent(new Event('input', {bubbles:true}));
      window.__test.addReadyFile();`);
    for (const replace of [false, true]) {
      await click('css selector', 'button.chip');
      if (replace) await execute('document.querySelector(".suggestion-confirm .btn").focus()');
      assert.equal(await execute('return document.activeElement.textContent.trim()'),
        replace ? 'Sustituir texto y cita' : 'Volver al borrador');
      await key('\uE007');
      await waitUntil(() => execute('return document.activeElement.id === "msg"'));
      const prevented = await execute(`return !document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'Enter', repeat: true, bubbles: true, cancelable: true,
      }))`);
      assert.equal(prevented, true);
      assert.equal(await execute('return window.__test.sends.length'), 1, 'mantener Intro no envía el borrador');
      assert.equal(await execute('return document.activeElement.value'),
        replace ? 'Explícame omaBOT con un ejemplo' : 'respuesta de prueba');
      assert.equal(await execute('return !!document.querySelector(".replying")'), !replace);
      assert.match(await execute('return document.querySelector(".drafts").innerText'), /listo\.txt/);
    }

    await key('\uE007');
    assert.equal(await execute('return window.__test.sends.length'), 2, 'una pulsación nueva sí envía');
    assert.equal(await execute('return window.__test.sends[1].text'), 'Explícame omaBOT con un ejemplo');
    await execute('window.__test.addReadyFile()');
    await waitUntil(async () => {
      const state = await execute('return {drafts:window.__test.drafts(), body:document.body.innerText.slice(-400)}');
      if (state.drafts['canal-general']?.some((d: { name: string }) => d.name === 'listo.txt')) return state;
      return false;
    });
    assert.match(await execute('return document.querySelector(".drafts").innerText'), /listo\.txt/);
    await click('css selector', 'button.chip');
    await waitUntil(() => execute('return !!document.querySelector(".suggestion-confirm")'));
    assert.equal(await execute('return window.__test.sends.length'), 2, 'el adjunto listo no se envía con la sugerencia');
    await click('xpath', "//button[normalize-space()='Volver al borrador']");
    assert.match(await execute('return document.querySelector(".drafts").innerText'), /listo\.txt/);

    await execute('window.__test.addPendingFile()');
    await waitUntil(() => execute('return Array.from(document.querySelectorAll(".draft")).some((draft) => draft.innerText.includes("subiendo…"))'));
    await click('css selector', 'button.chip');
    await waitUntil(() => execute('return !!document.querySelector(".suggestion-confirm")'));
    assert.equal(await execute('return window.__test.sends.length'), 2, 'el adjunto que está subiendo no se envía');
    await click('xpath', "//button[normalize-space()='Volver al borrador']");
    assert.match(await execute('return document.querySelector(".drafts").innerText'), /subiendo…/);
    await execute('window.__test.releaseFile()');

    await execute("window.__test.clearDrafts(); const input=document.querySelector('textarea#msg'); input.value=''; input.dispatchEvent(new Event('input',{bubbles:true})); window.__test.setChannel('general'); window.__pasteStarted=false");
    await execute("document.querySelector('textarea#msg').dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:new DataTransfer()}))");
    await waitUntil(() => execute('return window.__pasteStarted === true'));
    await execute('window.__test.unmountChat()');
    await waitUntil(() => execute('return !document.querySelector("textarea#msg")'));
    await execute('window.__test.mountChat()');
    await waitUntil(() => execute('return document.querySelectorAll("button.chip").length > 0'));
    await click('css selector', 'button.chip');
    await waitUntil(() => execute('return !!document.querySelector(".suggestion-confirm")'));
    assert.equal(await execute('return window.__test.sends.length'), 2, 'la captura de Wayland pendiente bloquea el envío directo');
    await click('xpath', "//button[normalize-space()='Volver al borrador']");
    await execute("window.__test.setChannel('otro')");
    await execute('window.__test.releasePaste()');
    await waitUntil(() => execute('return window.__test.drafts()["canal-general"]?.some((d) => d.name === "captura.png")'));
    assert.deepEqual(await execute('return window.__test.drafts()["canal-otro"] ?? []'), [], 'el adjunto queda en el canal que originó el pegado');
    assert.equal(await execute('return window.__test.sends.length'), 2);

    const endedAt = Date.UTC(2026, 2, 1, 10, 15);
    await execute("window.__test.setChatView(); window.__test.setChannel('general'); window.__test.setTask(); window.__test.setBotState('bot-forja','working'); window.__test.setDispatches([{id:'encargo-prueba',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-forja',attempt:1,state:'running',started_at_ms:1}])");
    await waitUntil(() => execute('return !!document.querySelector("button.dispatch-badge")'));
    assert.match(await execute('return document.querySelector("button.dispatch-badge").getAttribute("aria-label")'), /Coordi de prueba encarga la tarea a Forja de prueba/);
    const runningState = await execute('const b=document.querySelector("button.dispatch-badge"); return document.getElementById(b.getAttribute("aria-describedby")).textContent');
    assert.match(runningState, /Forja de prueba · Comprueba delegación · En curso/);
    await execute("window.__test.setBotState('bot-forja','waiting_approval')");
    await new Promise((resolve) => setTimeout(resolve, 100));
    assert.equal(await execute('return window.__test.botState("bot-forja")'), 'waiting_approval');
    assert.match(await execute('return document.querySelectorAll("button.dispatch-badge .bot-pill .m")[1].getAttribute("class")'), /pulse/, 'la mascota refleja la espera');

    // Tab debe alcanzar la chapa y Enter debe abrir la actividad, igual que pulsarla.
    await execute('document.activeElement?.blur()');
    let focused = false;
    for (let i = 0; i < 100 && !focused; i++) {
      await key('\uE004');
      focused = await execute('return document.activeElement?.classList.contains("dispatch-badge") ?? false');
    }
    assert.equal(focused, true, 'Tab alcanza la chapa');
    await key('\uE007');
    assert.deepEqual(await execute('return window.__test.view()'), { kind: 'tasks', taskId: 'tarea-prueba', botId: 'bot-forja', tab: null }, 'Enter abre la actividad del destinatario y la tarea');

    // Dos encargos del mismo bot comparten una sola mascota animada; reduce debe detenerla.
    await execute("window.__test.setChatView(); window.__test.setBotState('bot-forja','working'); window.__test.setDispatches([{id:'encargo-antiguo',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-forja',attempt:1,state:'running',started_at_ms:1},{id:'encargo-prueba',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-forja',attempt:2,state:'running',started_at_ms:2}])");
    await waitUntil(() => execute('return document.querySelectorAll("button.dispatch-badge").length === 2'));
    assert.equal(await execute('return document.querySelectorAll(".dispatch-badge .m:not(.still)").length'), 1);
    await wd('POST', `/session/${session}/goog/cdp/execute`, {
      cmd: 'Emulation.setEmulatedMedia', params: { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] },
    });
    await waitUntil(() => execute('return matchMedia("(prefers-reduced-motion: reduce)").matches'));
    assert.equal(await execute('return [...document.querySelectorAll(".dispatch-badge .m")].every((el) => getComputedStyle(el).animationName === "none")'), true);

    await execute(`window.__test.setDispatches([{id:'encargo-antiguo',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-forja',attempt:1,state:'done',started_at_ms:1,ended_at_ms:${endedAt}},{id:'encargo-prueba',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-forja',attempt:2,state:'done',started_at_ms:2,ended_at_ms:${endedAt}}])`);
    const endedState = await execute(`const b=document.querySelectorAll("button.dispatch-badge")[1]; const d=document.getElementById(b.getAttribute("aria-describedby")); return {live:d.getAttribute("aria-live"), text:d.textContent.trim(), date:new Date(${endedAt}).toLocaleDateString("es-ES",{day:"numeric",month:"short"})+" "+new Date(${endedAt}).toLocaleTimeString("es-ES",{hour:"2-digit",minute:"2-digit",hourCycle:"h23"}), label:b.getAttribute("aria-label"), lines:document.querySelectorAll(".dispatch-msg")[1].textContent.split("Comprueba delegación").length - 1}`);
    assert.equal(endedState.live, 'polite');
    assert.match(endedState.text, /^Forja de prueba · Comprueba delegación · Terminado · /);
    assert.ok(endedState.text.endsWith(endedState.date), `la hora de fin está visible en 24 h: ${endedState.text}`);
    assert.match(endedState.date, / \d{2}:\d{2}$/);
    assert.equal(endedState.lines, 1, 'el título de la tarea sale una sola vez en la tarjeta');
    assert.match(endedState.label, /Comprueba delegación/);

    await execute("window.__test.setDispatches([{id:'bot-eliminado',task_id:'tarea-prueba',dispatched_by:'bot-prueba',bot_id:'bot-retirado',attempt:1,state:'done',started_at_ms:1,ended_at_ms:2}])");
    await waitUntil(() => execute('return document.querySelector(".dispatch-badge")?.textContent.includes("Bot desconocido") ?? false'));
    assert.match(await execute('return document.querySelector("button.dispatch-badge").getAttribute("aria-label")'), /a Bot desconocido/);

    await execute("window.__test.setChatView(); window.__test.setChannel('general'); window.__test.setMentionMessage()");
    await waitUntil(() => execute('return document.querySelectorAll(".bot-mention").length === 2'));
    assert.equal(await execute('return document.querySelector(".bot-mention").textContent.trim()'), 'Forja de prueba');
    assert.match(await execute('return document.querySelector(".message-route").getAttribute("aria-label")'), /Forja de prueba responde a Coordi de prueba/);
    await click('css selector', '.message-route');
    assert.equal(await execute('return window.__test.current()'), 'general', 'la respuesta bot a bot abre el chat de quien la recibió');
    await click('css selector', '.bot-mention');
    assert.equal(await execute('return window.__test.current()'), 'otro', 'la mención abre el chat del bot mencionado');
    await execute("window.__test.setChannel('general'); window.__test.setReviewNotice()");
    await waitUntil(() => execute('return !!document.querySelector("button.reviewer-link")'));
    assert.match(await execute('return document.querySelector("[data-msg=revision-prueba] .sys-more summary").textContent'), /Forja de prueba/);
    await click('css selector', 'button.reviewer-link');
    assert.equal(await execute('return window.__test.current()'), 'otro', 'el aviso de revisión abre al revisor');
    await execute('window.__test.setDirectDuringReview()');
    await waitUntil(() => execute('return !!document.querySelector("[data-msg=directo] .message-route-label")'));
    assert.equal(await execute('return document.querySelector("[data-msg=directo] .message-route-label").textContent.trim()'),
      'Coordi de prueba → Forja de prueba · mensaje');
    await execute('window.__test.setGeneralMessages()');
    await waitUntil(() => execute('return !!document.querySelector("[data-msg=grupo-general]")'));
    assert.equal(await execute('return document.querySelector("[data-msg=directo-general] .message-route-label").textContent.trim()'),
      'Forja de prueba → Coordi de prueba · mensaje');
    assert.equal(await execute('return document.querySelector("[data-msg=directo-general] .message-ai-label").textContent.trim()'),
      'IA: fake · modelo-prueba');
    assert.equal(await execute('return document.querySelector("[data-msg=grupo-general] .message-ai-label")'), null);
    assert.doesNotMatch(await execute('return document.querySelector("[data-msg=grupo-general]").textContent'), /IA desconocida/);
    assert.equal(await execute('return document.querySelector("[data-msg=motor-sin-modelo] .message-ai-label").textContent.trim()'), 'IA: fake');
    assert.equal(await execute('return document.querySelector("[data-msg=grupo-general] .message-route-label")'), null);
    const ids = await execute('return window.__test.setAnsweredNotices()');
    await waitUntil(() => execute('return document.querySelectorAll(".message-route-label[data-question-id]").length === 2'));
    assert.deepEqual(await execute('return [...document.querySelectorAll(".message-route-label[data-question-id]")].map(el => [el.dataset.questionId, el.textContent.trim()])'), [
      [ids[0], 'Coordi de prueba pregunta a Forja de prueba'],
      [ids[1], 'Lupa de prueba pregunta a Forja de prueba'],
    ]);

    // El modo se consulta sin cambiar permisos; solo la pulsación explícita lo reactiva.
    await execute(`return Promise.all([import('/src/lib/api.ts'), import('/src/lib/store.svelte.ts')]).then(async ([{api}, {store}]) => {
      await window.__test.unmountChat();
      store.current = 'general';
      window.__modeCalls = [];
      window.__reads = 0;
      window.__modeStatus = {global:'ask', override_mode:'ask', effective:'ask', pause_reason:'tres denegaciones'};
      api.permissionMode = async () => { window.__reads++; return window.__modeStatus; };
      api.setPermissionMode = async (id, mode) => {
        window.__modeCalls.push([id, mode]);
        window.__modeStatus = {global:'ask', override_mode:'auto', effective:'auto'};
        return window.__modeStatus;
      };
      window.__test.mountChat();
    })`);
    await waitUntil(() => execute('return !!document.querySelector(".permission-pause")'));
    const bot = await execute(`return import('/src/lib/store.svelte.ts').then(({store}) => store.activeBot.id)`);
    assert.match(await execute('return document.querySelector(".permission-pause").textContent'), /tres denegaciones/);
    assert.deepEqual(await execute('return window.__modeCalls'), []);
    await click('xpath', "//button[normalize-space()='Volver a activar']");
    assert.match(await command('GET', '/alert/text'), /excepción/);
    await command('POST', '/alert/dismiss', {});
    assert.deepEqual(await execute('return window.__modeCalls'), []);
    assert.match(await execute('return document.querySelector(".permission-pause").textContent'), /tres denegaciones/);
    await click('xpath', "//button[normalize-space()='Volver a activar']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return !document.querySelector(".permission-pause")'));
    assert.deepEqual(await execute('return window.__modeCalls'), [[bot, 'auto']]);
    await execute(`return import('/src/lib/store.svelte.ts').then(({store}) => {
      window.__modeStatus = {global:'ask', override_mode:'ask', effective:'ask', pause_reason:'otra pausa', pause_id:'pausa-1'};
      store.apply({type:'timeline_entry', entry:{id:999, ts_ms:1, bot_id:'${bot}', kind:'error', message:'Permisos automáticos en pausa: otra pausa'}});
    })`);
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("otra pausa") ?? false'));
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      api.setPermissionMode = async () => { throw new Error('fallo simulado'); };
    })`);
    await click('xpath', "//button[normalize-space()='Volver a activar']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("No se pudo volver a activar") ?? false'));
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      api.permissionMode = async () => { throw new Error('lectura fallida'); };
      window.dispatchEvent(new Event('focus'));
    })`);
    await waitUntil(() => execute('return [...document.querySelectorAll("p[role=alert]")].some(el => el.checkVisibility() && el.textContent.includes("No se pudo consultar el modo"))'));
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      api.permissionMode = async () => window.__modeStatus;
      window.dispatchEvent(new Event('focus'));
    })`);
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("No se pudo volver a activar") ?? false'));
    await execute(`window.__modeStatus = {...window.__modeStatus, pause_id:'pausa-2'}; window.dispatchEvent(new Event('focus'))`);
    await waitUntil(() => execute('return document.querySelector(".permission-pause") && !document.querySelector(".permission-pause").textContent.includes("No se pudo volver a activar")'));
    assert.match(await execute('return document.querySelector(".permission-pause").textContent'), /otra pausa/);
    await click('xpath', "//button[normalize-space()='Volver a activar']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("No se pudo volver a activar") ?? false'));
    await execute(`window.__modeStatus = {global:'ask', override_mode:'ask', effective:'ask', pause_reason:'pausa distinta'}; window.dispatchEvent(new Event('focus'))`);
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("pausa distinta") ?? false'));
    assert.doesNotMatch(await execute('return document.querySelector(".permission-pause").textContent'), /No se pudo volver a activar/);
    await click('xpath', "//button[normalize-space()='Volver a activar']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("No se pudo volver a activar") ?? false'));
    await execute(`window.__modeStatus = {global:'ask', override_mode:'auto', effective:'auto'}; window.dispatchEvent(new Event('focus'))`);
    await waitUntil(() => execute('return !document.querySelector(".permission-pause")'));
    await execute(`window.__modeStatus = {global:'ask', override_mode:'ask', effective:'ask', pause_reason:'pausa nueva'}; window.dispatchEvent(new Event('focus'))`);
    await waitUntil(() => execute('return document.querySelector(".permission-pause")?.textContent.includes("pausa nueva") ?? false'));
    assert.doesNotMatch(await execute('return document.querySelector(".permission-pause").textContent'), /No se pudo volver a activar/);
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      api.permissionMode = (id) => id === '${bot}'
        ? new Promise(resolve => { window.__lateMode = resolve; })
        : Promise.resolve({global:'ask', effective:'ask'});
      window.dispatchEvent(new Event('focus'));
      window.__test.setChannel('otro');
    })`);
    await execute("window.__lateMode({global:'ask', effective:'ask', pause_reason:'respuesta antigua'})");
    assert.equal(await execute('return document.querySelector(".permission-pause")?.textContent.includes("respuesta antigua") ?? false'), false);

    // Una propuesta o una sugerencia se ve y se decide en el chat; con muchas, se pliegan.
    await execute(`return import('/src/lib/store.svelte.ts').then(({store}) => {
      store.channels = [{id:'canal-general', name:'general', created_at_ms:1}];
      store.current = 'general';
      store.loadAttention = async () => {};
      store.attentionLoad = {kind:'ready'};
      store.answeredKeys = [];
      store.questions = [];
      window.__decision = (id) => ({key:'suggestion:'+id, kind:'suggestion', title:'Sugerencia '+id, detail:'Detalle '+id,
        bot_id:'${bot}', ref_id:id, options:[], urgency:'normal', created_at_ms:1});
      store.attention = [window.__decision('s1')];
    })`);
    for (const width of [480, 1280]) {
      await command('POST', '/window/rect', { width, height: 900 });
      await waitUntil(() => execute('return document.querySelector(".chat-decisions summary")?.textContent.includes("1 decisión") ?? false'));
      assert.equal(await execute('return document.querySelector(".chat-decisions").open'), true, 'una sola decisión está a la vista');
      assert.equal(await execute('return !!document.querySelector(".chat-decisions [data-attention-key] button")'), true, 'se decide desde el chat');
      assert.equal(await execute('return document.documentElement.scrollWidth <= innerWidth'), true, 'sin desborde a ' + width);
    }
    await execute('document.querySelector("textarea#msg").focus()');
    await execute(`return import('/src/lib/store.svelte.ts').then(({store}) => {
      store.attention = ['s1','s2','s3'].map(window.__decision);
    })`);
    await waitUntil(() => execute('return document.querySelector(".chat-decisions summary")?.textContent.includes("3 decisiones") ?? false'));
    assert.equal(await execute('return document.querySelector(".chat-decisions").open'), false, 'muchas decisiones no tapan la conversación');
    assert.equal(await execute('return document.activeElement.id'), 'msg', 'las decisiones nuevas no roban el foco');
    await execute(`return import('/src/lib/store.svelte.ts').then(({store}) => { store.attention = []; })`);
    await waitUntil(() => execute('return !document.querySelector(".chat-decisions")'));

    // La ficha conserva los errores de escritura aunque una lectura posterior funcione.
    await execute(`return Promise.all([import('/tests/fixtures/chat-suggestions.ts'), import('/src/lib/api.ts')]).then(async ([fixture, {api}]) => {
      await window.__test.unmountChat();
      window.__modeCalls = [];
      window.__reads = 0;
      window.__modeStatus = {global:'ask', override_mode:'ask', effective:'ask', pause_reason:'tres denegaciones'};
      api.permissionMode = async () => { window.__reads++; return window.__modeStatus; };
      api.approvalReview = async () => ({enabled:true, used_today:0, daily_limit:10});
      api.listPermissionRules = async () => ({rules:[], claude_allowed_tools:[]});
      api.setPermissionMode = async (id, mode) => { window.__modeCalls.push([id, mode]); throw new Error('rechazo del modo'); };
      api.setApprovalReview = async () => { throw new Error('rechazo de revisión'); };
      fixture.mountPermissions();
    })`);
    await waitUntil(() => execute('return !![...document.querySelectorAll("button")].find(b => b.textContent.trim() === "Volver a activar Automático")'));
    await click('xpath', "//button[normalize-space()='Volver a activar Automático']");
    assert.match(await command('GET', '/alert/text'), /excepción/);
    await command('POST', '/alert/dismiss', {});
    assert.deepEqual(await execute('return window.__modeCalls'), []);
    assert.match(await execute('return document.getElementById("app").textContent'), /tres denegaciones/);
    await click('xpath', "//button[normalize-space()='Volver a activar Automático']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return document.getElementById("app").textContent.includes("rechazo del modo")'));
    assert.deepEqual(await execute('return window.__modeCalls'), [['bot-prueba', 'auto']]);
    assert.match(await execute('return document.getElementById("app").textContent'), /tres denegaciones/);
    await click('xpath', "//button[normalize-space()='Desactivar revisión automática de permisos']");
    await waitUntil(() => execute('return document.getElementById("app").textContent.includes("rechazo de revisión")'));
    const readsBeforeFocus = await execute('return window.__reads');
    await execute("window.dispatchEvent(new Event('focus'))");
    await waitUntil(() => execute(`return window.__reads > ${readsBeforeFocus}`));
    assert.match(await execute('return document.getElementById("app").textContent'), /rechazo del modo/);
    assert.match(await execute('return document.getElementById("app").textContent'), /rechazo de revisión/);
    assert.match(await execute('return document.getElementById("app").textContent'), /Activado/);
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      api.setPermissionMode = async (id, mode) => {
        window.__modeCalls.push([id, mode]);
        window.__modeStatus = {global:'ask', override_mode:'auto', effective:'auto'};
        return window.__modeStatus;
      };
    })`);
    await click('xpath', "//button[normalize-space()='Volver a activar Automático']");
    await command('POST', '/alert/accept', {});
    await waitUntil(() => execute('return !document.getElementById("app").textContent.includes("tres denegaciones")'));
    assert.deepEqual(await execute('return window.__modeCalls'), [['bot-prueba', 'auto'], ['bot-prueba', 'auto']]);
    await execute(`window.__modeStatus = {global:'ask', effective:'ask'}; window.dispatchEvent(new Event('focus'))`);
    await waitUntil(() => execute('return document.querySelector("[data-permission-mode] select.select")?.value === "inherit"'));
    assert.equal(await execute('return !!document.querySelector("[data-permission-mode]")'), true);
    assert.match(await execute('return document.querySelector("[data-permission-mode] .pill").textContent'), /Preguntar/);
    await execute(`return import('/src/lib/api.ts').then(({api}) => {
      window.__failNextRead = false;
      api.setPermissionMode = async (id, mode) => {
        window.__modeStatus = {...window.__modeStatus, global:mode, effective:mode};
        window.__failNextRead = true;
        return {global:mode, effective:mode};
      };
      api.permissionMode = async () => {
        if (window.__failNextRead) { window.__failNextRead = false; throw new Error('lectura fallida'); }
        return window.__modeStatus;
      };
      const select = document.querySelectorAll('[data-permission-mode] select.select')[1];
      select.value = 'auto'; select.dispatchEvent(new Event('change', {bubbles:true}));
    })`);
    await waitUntil(() => execute('return document.getElementById("app").textContent.includes("lectura fallida")'));
    assert.doesNotMatch(await execute('return document.getElementById("app").textContent'), /No se pudo cambiar el modo/);
    assert.equal(await execute('return !!document.querySelector("[data-permission-mode]")'), true);
    assert.equal(await execute('return document.querySelector("[data-permission-mode] .pill")'), null);
    assert.equal(await execute('return document.querySelector("[data-permission-mode] select.select")'), null);
    await execute("window.dispatchEvent(new Event('focus'))");
    await waitUntil(() => execute('return !document.getElementById("app").textContent.includes("lectura fallida") && document.querySelectorAll("[data-permission-mode] select.select")[1]?.value === "auto"'));
    assert.match(await execute('return document.querySelector("[data-permission-mode] .pill").textContent'), /Automático/);
    assert.equal(await execute('return document.querySelectorAll("[data-permission-mode] select.select")[0].value'), 'inherit');
  } finally {
    if (session && driver?.exitCode === null) {
      try {
        const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7);
        if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' });
      } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address() as { port: number };
  await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  return address.port;
}

async function waitUntil<T>(probe: () => Promise<T | false | null>, process?: ReturnType<typeof spawn>): Promise<T> {
  const deadline = Date.now() + 15_000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try {
      const value = await probe();
      if (value !== false && value !== null) return value as T;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}`);
}
