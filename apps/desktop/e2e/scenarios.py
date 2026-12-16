"""Escenarios de estado de bot y aprobación de una cabecera ficticia."""

import json
import subprocess
import time

from fake_forge import HEAD, NEW_HEAD, REPO, local_forge
from streaming import daemon_request, until


def ui(driver, session):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    def element(selector):
        found = driver.request("POST", session + "/element",
                               {"using": "css selector", "value": selector})
        return found["element-6066-11e4-a52e-4f735466cecf"]

    def write(selector, text):
        driver.request("POST", f"{session}/element/{element(selector)}/value", {"text": text})

    def click(selector):
        driver.request("POST", f"{session}/element/{element(selector)}/click", {})

    return script, write, click


def states(driver, session, child, _daemon_socket):
    script, write, click = ui(driver, session)

    def state(label):
        return script("""
            return [...document.querySelectorAll('main > header [role="img"][aria-label]')]
              .some(el => el.getAttribute('aria-label').startsWith('Mascota ')
                       && el.getAttribute('aria-label').endsWith(', ' + arguments[0]));
        """, label)

    until("mascota accesible en reposo", lambda: state("en reposo"), child)
    write("#msg", "/espera 90")
    click('button[aria-label="Enviar"]')
    until("mascota accesible trabajando", lambda: state("trabajando"), child)
    write("#msg", "/say Respuesta ficticia en cola")
    until("acción Encolar habilitada", lambda: script("""
        return !!document.querySelector('button[aria-label="Encolar"]:enabled');
    """), child)
    click('button[aria-label="Encolar"]')
    until("segundo mensaje en cola y turno activo trabajando",
          lambda: state("trabajando") and script("""
              const queue = document.querySelector('[aria-label="Mensajes en cola"]');
              return queue?.innerText.includes('Respuesta ficticia en cola');
          """), child)
    write("#msg", "Termina el primer turno ficticio")
    until("orientar el turno activo", lambda: script("""
        const button = [...document.querySelectorAll('button:enabled')]
            .find(button => button.textContent.trim() === 'Orientar');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("respuesta del mensaje encolado, cola vacía y mascota en reposo",
          lambda: state("en reposo") and script("""
              return !document.querySelector('[aria-label="Mensajes en cola"]')
                  && [...document.querySelectorAll('.bubble.bot .md')]
                      .some(el => el.textContent.trim() === 'Respuesta ficticia en cola');
          """), child)
    print("Estados accesibles: reposo, trabajando, mensaje en cola y vuelta a reposo.")


def reply(daemon_socket, reply_type, **request):
    value = daemon_request(daemon_socket, request)
    assert value["type"] == reply_type, (request["type"], value.get("message", value["type"]))
    return value


def routine_schedule(driver, session, child, daemon_socket, cli, env):
    script, _, _ = ui(driver, session)
    name = "Rutina programada ficticia"
    draft = "Borrador sin guardar"
    routine_state = {"mounted": False, "card": False, "buttonEnabled": False}
    bots = reply(daemon_socket, "bots", type="list_bots")["bots"]
    bot = next(bot for bot in bots if bot["is_front"])

    def command(*args):
        subprocess.run([cli, "rutinas", *args], check=True, timeout=15,
                       env=env)

    def click(label):
        if label == f"Editar {name}":
            state = script("""
                const [name, expected] = arguments;
                const mounted = !!document.querySelector('main.routines');
                const card = [...document.querySelectorAll('.routine-list li')]
                    .find(item => item.querySelector('h2')?.textContent.trim() === name);
                const button = [...(card?.querySelectorAll('button') ?? [])].find(item =>
                    item.getAttribute('aria-label') === expected);
                const buttonEnabled = !!button && button.matches(':enabled');
                if (buttonEnabled) button.click();
                return { mounted, card: !!card, buttonEnabled, clicked: buttonEnabled };
            """, name, label)
            routine_state.update(state)
            return state["clicked"]
        return script("""
            const button = [...document.querySelectorAll('button:enabled')].find(
                el => el.getAttribute('aria-label') === arguments[0] || el.textContent.trim() === arguments[0]);
            if (!button) return false;
            button.click();
            return true;
        """, label)

    def row():
        rows = reply(daemon_socket, "routines", type="list_routines")["routines"]
        return next(r for r in rows if r["name"] == name)

    until("abrir Rutinas", lambda: click("Rutinas"), child)
    # Deja entre 30 y 90 segundos para abrir el editor. Repite cada hora para
    # que la primera ejecución no desactive la rutina ni cambie la definición.
    minute = ((int(time.time()) + 30) // 60 + 1) % 60
    command("crear", "--bot", bot["id"], "--nombre", name, "--cron", f"{minute} * * * *",
            "--tz", "UTC", "--", "/say Resultado ficticio")
    before = row()
    assert before["next_run_ms"] and before.get("last_run_ms") is None, before
    until("editar la rutina creada por la CLI", lambda: click(f"Editar {name}"), child,
          diagnostic=lambda: "Rutinas montada: "
          f"{'sí' if routine_state['mounted'] else 'no'}; tarjeta ficticia: "
          f"{'sí' if routine_state['card'] else 'no'}; botón habilitado: "
          f"{'sí' if routine_state['buttonEnabled'] else 'no'}")
    until("escribir en el editor abierto", lambda: script("""
        const field = document.querySelector('form[aria-label="Editar rutina"] textarea');
        if (!field) return false;
        field.value = arguments[0];
        field.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
    """, draft), child)
    script("""
        const [draft, id, initialNext] = arguments;
        const form = document.querySelector('form[aria-label="Editar rutina"]');
        const field = form.querySelector('textarea');
        const save = form.querySelector('button[type="submit"]');
        const ready = () => form.isConnected && field.isConnected && save.isConnected
            && field.value === draft && field.matches(':enabled') && save.matches(':enabled');
        const guard = window.routineEditorGuard = { form, ready, blocked: !ready() };
        // Conserva incluso un bloqueo que se haya revertido antes del siguiente sondeo.
        guard.check = records => {
            guard.blocked ||= !ready() || records.some(record =>
                (record.type === 'attributes' && record.oldValue !== null
                    && (record.target.contains(save) || record.target.contains(field)))
                || [...record.removedNodes].some(node => node.contains(form) || node.contains(field) || node.contains(save)));
        };
        guard.observer = new MutationObserver(guard.check);
        guard.observer.observe(document.body, {
            subtree: true, childList: true, attributes: true,
            attributeFilter: ['disabled'], attributeOldValue: true,
        });

        // Tauri expone el registro que entrega las respuestas al frontend.
        // Conserva la respuesta real y anota cuándo la app consulta la versión
        // de la fila nueva al reconciliar el editor (no solo al recibirla).
        const callbacks = window.__TAURI_INTERNALS__.callbacks;
        const get = callbacks.get;
        callbacks.get = function (key) {
            const callback = get.call(this, key);
            if (!callback) return callback;
            return data => {
                if (data?.type === 'routines') {
                    const index = data.routines.findIndex(row => row.id === id
                        && row.next_run_ms > initialNext && row.last_run_ms != null
                        && row.last_status === 'ok');
                    if (index >= 0) {
                        const row = data.routines[index];
                        const routines = data.routines.slice();
                        routines[index] = new Proxy(row, {
                            get(target, key, receiver) {
                                if (key === 'updated_at_ms' && form.isConnected) {
                                    guard.applied = { next: row.next_run_ms, last: row.last_run_ms };
                                }
                                return Reflect.get(target, key, receiver);
                            },
                        });
                        return callback({ ...data, routines });
                    }
                }
                return callback(data);
            };
        };
        guard.restoreCallbacks = () => { delete callbacks.get; };
    """, draft, before["id"], before["next_run_ms"])
    assert row()["next_run_ms"] == before["next_run_ms"], "El editor se abrió después del aviso"

    def completed():
        current = row()
        assert current["updated_at_ms"] == before["updated_at_ms"], current
        if current.get("last_run_ms") and current.get("last_status") == "ok":
            assert current["next_run_ms"] > before["next_run_ms"], current
            return current

    after = until("ejecución del planificador con la misma versión", completed, child, seconds=110)

    def cancel_after_refresh():
        result = script("""
            const [next, last] = arguments;
            const guard = window.routineEditorGuard;
            guard.check(guard.observer.takeRecords());
            if (guard.blocked) return 'blocked';
            if (guard.applied?.next !== next || guard.applied?.last !== last) return 'waiting';
            const cancel = [...guard.form.querySelectorAll('button:enabled')]
                .find(el => el.textContent.trim() === 'Cancelar');
            if (!cancel) return 'blocked';
            guard.observer.disconnect();
            guard.restoreCallbacks();
            cancel.click();
            return 'closed';
        """, after["next_run_ms"], after["last_run_ms"])
        assert result != "blocked", "El aviso bloqueó el editor o modificó el borrador"
        return result == "closed"

    until("la app aplica el refresco con el editor abierto, antes de cancelar", cancel_after_refresh, child)
    until("lista refrescada con las dos fechas del daemon", lambda: script("""
        const [name, next, last] = arguments;
        const card = [...document.querySelectorAll('.routine-list li')]
            .find(el => el.querySelector('h2')?.textContent === name);
        const date = ms => new Date(ms).toLocaleString('es-ES', { dateStyle: 'medium', timeStyle: 'short' });
        const value = label => [...(card?.querySelectorAll('dt') ?? [])]
            .find(el => el.textContent === label)?.nextElementSibling?.textContent;
        return value('Próxima ejecución') === date(next)
            && value('Último resultado') === `Completada · ${date(last)}`;
    """, name, after["next_run_ms"], after["last_run_ms"]), child)
    command("borrar", before["id"])
    until("la app refleja el borrado desde la CLI", lambda: script("""
        return document.querySelector('main')?.innerText.includes('No hay rutinas para mostrar.');
    """), child)
    print("Rutinas: la app refresca el horario y el resultado sin bloquear el borrador ni perderlo.")


def prepare_tasks(daemon_socket, child, forge):
    plugin = reply(daemon_socket, "plugin", type="save_plugin", kind="gitea",
                   display_name="Forja ficticia de merge", enabled=True,
                   config={"base_url": forge.url, "default_repo": REPO},
                   token="token-solo-fixture-local")["plugin"]
    bots = reply(daemon_socket, "bots", type="list_bots")["bots"]
    bot = next(bot for bot in bots if bot["is_front"])
    reply(daemon_socket, "bot", type="update_bot", id=bot["id"], name=bot["name"],
          template=bot.get("template"), is_front=True, engine="fake", keep_mascot=True,
          capabilities=["coordination", f"plugin:{plugin['id']}"])

    def idle():
        return any(
            item["bot_id"] == bot["id"] and item["state"] == "idle"
            for item in reply(daemon_socket, "bot_states", type="bot_states")["states"]
        )

    def tool(name, args):
        until(f"bot disponible para {name}", idle, child)
        reply(daemon_socket, "message_accepted", type="send_message", channel=bot["channel_id"],
              text=f"/tool {name} {json.dumps(args)}")

    def task_in(title, state):
        tasks = reply(daemon_socket, "tasks", type="list_tasks")["tasks"]
        return next((t for t in tasks if t["title"] == title and t["state"] == state), None)

    for number in (88, 89):
        title = f"Merge ficticio {number}"
        tool("task_create", {"title": title, "repo": REPO})
        task = until(f"tarea ficticia {number} creada", lambda: task_in(title, "pending"), child)
        task_id = task["id"]
        tool("task_update", {"task_id": task_id, "state": "in_progress"})
        until(f"tarea {number} en curso", lambda: task_in(title, "in_progress"), child)
        tool("task_update", {
            "task_id": task_id, "state": "pr_open", "pr_number": number, "head_sha": HEAD,
        })
        until(f"PR ficticio {number} abierto",
              lambda: task_in(title, "pr_open") or task_in(title, "awaiting_merge"), child)
        if not task_in(title, "awaiting_merge"):
            tool("task_update", {"task_id": task_id, "state": "awaiting_merge"})
            until(f"PR ficticio {number} listo para fusionar",
                  lambda: task_in(title, "awaiting_merge"), child)


def merge(driver, session, child, daemon_socket):
    script, _, _ = ui(driver, session)
    with local_forge() as forge:
        prepare_tasks(daemon_socket, child, forge)
        until("abrir Te necesita", lambda: script("""
            const button = document.querySelector('button[aria-label^="Te necesita"]');
            if (!button) return false;
            button.click();
            return true;
        """), child)

        def select_pr(number):
            return script("""
                const number = arguments[0];
                const title = 'Merge ficticio ' + number;
                const list = document.querySelector('[aria-label="Te necesita"] ul[aria-label="Pendientes"]');
                if (!list) return false;
                const selected = list.querySelector('li[aria-current="true"] article');
                if (selected?.querySelector('h3')?.textContent === title &&
                    [...selected.querySelectorAll('header span')].some(el => el.textContent === '#' + number)) {
                    return true;
                }
                const row = [...list.querySelectorAll('button.main.pr')]
                    .find(el => el.querySelector('.title')?.textContent.trim() === '#' + number + ' · ' + title);
                if (row && !row.disabled) row.click();
                return false; // El siguiente sondeo exige que se haya montado la tarjeta.
            """, number)

        def action(number, label):
            return script("""
                const [number, label, sha] = arguments;
                const card = [...document.querySelectorAll('li[aria-current="true"] article[aria-label^="PR listo para fusionar"]')]
                    .find(el => el.querySelector('h3')?.textContent === 'Merge ficticio ' + number);
                if (!card || ![...card.querySelectorAll('header span')].some(el => el.textContent === '#' + number)
                    || !card.innerText.includes(sha)) return false;
                const button = [...card.querySelectorAll('button:enabled:not([aria-disabled="true"])')]
                    .find(el => el.textContent.trim() === label);
                if (!button) return false;
                if (label === 'Sí, fusionar' &&
                    !card.innerText.includes('¿Fusionar el PR #' + number + ' en ' + sha + '?')) return false;
                button.click();
                return true;
            """, number, label, HEAD[:7])

        for number in (89, 88):
            until(f"seleccionar y montar la tarjeta del PR #{number}",
                  lambda: select_pr(number), child)
            until(f"confirmación para PR #{number} y el SHA mostrado",
                  lambda: action(number, f"Fusionar {HEAD[:7]}"), child)
            if number == 89:
                # Sin webhook ni sondeo periódico: cambia tras ver la cabecera y
                # obliga al daemon a releerla al confirmar, no al montar la tarjeta.
                forge.move_head(number)
            until(f"confirmar el PR #{number}", lambda: action(number, "Sí, fusionar"), child)
            if number == 89:
                until("rechazo visible con los dos SHA", lambda: script("""
                    return [...document.querySelectorAll('[role="alert"]')].some(el =>
                        el.innerText.includes('cabecera del PR #89 ha cambiado')
                        && el.innerText.includes(arguments[0]) && el.innerText.includes(arguments[1]));
                """, HEAD[:7], NEW_HEAD[:7]), child)
                assert forge.merges() == []
            else:
                until("la tarea aprobada figura fusionada", lambda: any(
                    t["title"] == "Merge ficticio 88" and t["state"] == "merged"
                    for t in reply(daemon_socket, "tasks", type="list_tasks")["tasks"]
                ), child)
                assert forge.merges() == [(88, HEAD)], forge.merges()
        print("Merge ficticio: una petición con el SHA completo y ninguna con cabecera cambiada.")
