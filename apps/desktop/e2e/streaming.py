"""Prueba de escritorio contra WebKitGTK, el puente Tauri y omabotd real."""

import argparse
import base64
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import shutil
import socket
import subprocess
from tempfile import gettempdir, mkdtemp
import time
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener


class GroupStillRunning(RuntimeError):
    pass


def live_members(group):
    for entry in Path("/proc").iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            stat = (entry / "stat").read_bytes()
        except (FileNotFoundError, ProcessLookupError):
            continue
        # El nombre entre paréntesis puede contener espacios y paréntesis.
        state, _, pgid, *_ = stat.rsplit(b")", 1)[1].split()
        if int(pgid) == group and state not in (b"Z", b"X"):
            yield int(entry.name)


def stop_group(child, grace=5):
    # No recolectes el líder antes de comprobar el grupo. Un zombi ya no
    # puede tocar el temporal, pero mantiene reservado su identificador.
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(child.pid, sig)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + grace
        while True:
            if not any(live_members(child.pid)):
                child.wait()
                return
            if time.monotonic() >= deadline:
                break
            time.sleep(0.05)
    raise GroupStillRunning(f"El grupo {child.pid} sigue activo tras SIGKILL")


@contextmanager
def process(command, env, grace=5):
    child = subprocess.Popen(command, env=env, start_new_session=True)
    try:
        yield child
    finally:
        try:
            stop_group(child, grace)
        except OSError as error:
            raise GroupStillRunning(f"No se pudo confirmar el cierre: {error}") from error


@contextmanager
def fixture_dir():
    # sun_path tiene 108 bytes incluido el terminador en Linux.
    prefix = "omabot-e2e-"
    parent = Path(gettempdir()).resolve()
    if len(os.fsencode(parent / (prefix + "xxxxxxxx") / "app.sock")) >= 108:
        parent = Path("/tmp")
    root = Path(mkdtemp(prefix=prefix, dir=parent))
    stopped = True
    try:
        yield root
    except GroupStillRunning:
        stopped = False
        print(f"Se conserva {root} porque no se confirmó el cierre del grupo.")
        raise
    finally:
        if stopped:
            shutil.rmtree(root)
            if root.exists():
                raise RuntimeError(f"No se eliminó el temporal {root}")


def until(description, probe, child, seconds=30, diagnostic=None):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if status := os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
            raise RuntimeError(f"{child.args[0]} terminó (estado {status.si_status})")
        result = probe()
        if result:
            return result
        time.sleep(0.1)
    detail = ""
    if diagnostic:
        try:
            detail = f"; {diagnostic()}"
        except Exception:
            detail = "; diagnóstico adicional no disponible"
    raise TimeoutError(f"No se alcanzó la condición: {description}{detail}")


def axe_scan(driver, session, child, screen):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    axe_file = Path(__file__).parents[1] / "node_modules" / "axe-core" / "axe.min.js"
    axe_source = axe_file.read_text(encoding="utf-8")
    script(axe_source)
    try:
        probe = script("""
        const exposed = element => {
            if (!element.getClientRects().length) return false;
            for (let current = element; current; current = current.parentElement) {
                const style = getComputedStyle(current);
                if (current.inert || current.getAttribute('aria-hidden') === 'true'
                    || style.display === 'none' || style.visibility === 'hidden'
                    || style.opacity === '0') return false;
            }
            return true;
        };
        const zone = [...document.querySelectorAll(
            '[role="dialog"][aria-modal="true"], dialog[open]'
        )].find(exposed)
            ?? [...document.querySelectorAll('.welcome')].find(exposed)
            ?? [...document.querySelectorAll('main')].find(exposed)
            // La guía del primer arranque, entre otras, no tiene ninguna de esas zonas.
            ?? [document.body].find(exposed);
        if (!zone) return { found: false };
        const control = document.createElement('button');
        control.id = '__axe-negative-control';
        control.type = 'button';
        control.style.cssText = 'position:fixed;left:1px;top:1px;width:2px;height:2px;padding:0;border:0';
        zone.append(control);
        window.__axeProbe = control;
        window.__axeProbeDone = false;
        window.__axeProbeDetected = false;
        window.__axeProbeError = null;
        window.axe.run(document).then(result => {
            const matchesControl = node => node.target.some(selector => {
                try { return document.querySelector(selector) === control; }
                catch { return false; }
            });
            window.__axeProbeDetected = result.violations.some(violation =>
                violation.id === 'button-name' && violation.nodes.some(matchesControl));
            window.__axeProbeDone = true;
        }, error => {
            window.__axeProbeError = String(error);
            window.__axeProbeDone = true;
        });
        return { found: true };
        """)
        if not probe["found"]:
            raise AssertionError(
                f"No se pudo montar el botón de control de axe en la zona activa de {screen}"
            )
        until("control negativo de axe", lambda: script(
            "return window.__axeProbeDone || window.__axeProbeError;"), child)
        error = script("return window.__axeProbeError;")
        if error:
            raise RuntimeError(f"axe.run rechazó el control negativo: {error}")
        detected = script("return window.__axeProbeDetected;")
    finally:
        script("""
            window.__axeProbe?.remove();
            window.__axeProbe = null;
            return true;
        """)
    if not detected:
        raise AssertionError(
            f"axe no detectó el botón de control sin nombre accesible en {screen}"
        )
    print("axe: detecta button-name en el control negativo; botón temporal retirado.")
    script("""
        window.__axeDone = false;
        window.__axeViolations = null;
        window.__axeError = null;
        window.axe.run(document).then(result => {
            // #128 v1 limita el control a problemas graves/críticos para evitar
            // fallos por avisos de menor impacto fuera de este corte.
            window.__axeViolations = result.violations
                .filter(item => item.impact === 'serious' || item.impact === 'critical')
                .map(item => ({
                    id: item.id,
                    impact: item.impact,
                    help: item.help,
                    targets: item.nodes.map(node => node.target),
                }));
            window.__axeDone = true;
        }, error => {
            window.__axeError = String(error);
            window.__axeDone = true;
        });
        return true;
    """)
    until(f"análisis axe de {screen}", lambda: script("return window.__axeDone;"), child)
    error = script("return window.__axeError;")
    if error:
        raise RuntimeError(f"axe.run rechazó el análisis de {screen}: {error}")
    violations = script("return window.__axeViolations;")
    if violations:
        raise AssertionError(f"Violaciones axe graves o críticas en {screen}: {violations}")
    print(f"axe: {screen}, sin violaciones graves o críticas.")


class Driver:
    def __init__(self, port):
        self.url = f"http://127.0.0.1:{port}"
        self.http = build_opener(ProxyHandler({}))

    def request(self, method, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        request = Request(self.url + path, data=data, method=method,
                          headers={"Content-Type": "application/json"})
        try:
            with self.http.open(request, timeout=30) as response:
                return json.load(response)["value"]
        except HTTPError as error:
            raise RuntimeError(f"WebDriver {method} {path}: {error.read().decode()}") from error

    def ready(self):
        try:
            return self.request("GET", "/status")["ready"]
        except (URLError, ConnectionError):
            return False


def routine_editor(driver, session, child):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    def click(label):
        return script("""
            const button = [...document.querySelectorAll('button')].find(
                b => !b.disabled && (b.getAttribute('aria-label') === arguments[0]
                    || b.textContent.trim() === arguments[0])
            );
            if (!button) return false;
            button.click();
            return true;
        """, label)

    until("abrir Rutinas", lambda: click("Rutinas"), child)
    until("abrir editor de rutina", lambda: click("Nueva rutina"), child)
    until("rellenar editor y ver próxima ejecución", lambda: script("""
        const form = document.querySelector('form[aria-label="Nueva rutina"]');
        if (!form) return false;
        const input = form.querySelector('input[maxlength="80"]');
        const textarea = form.querySelector('textarea');
        const schedule = [...form.querySelectorAll('select')].find(
            select => [...select.options].some(option => option.value === 'workdays')
        );
        if (!input || !textarea || !schedule || !form.textContent.includes('Próxima ejecución estimada')) return false;
        input.value = 'Informe ficticio';
        textarea.value = 'Resume las novedades.';
        for (const field of [input, textarea]) field.dispatchEvent(new Event('input', { bubbles: true }));
        schedule.value = 'workdays';
        schedule.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
    """), child)
    until("guardar rutina", lambda: click("Guardar rutina"), child)
    until("rutina guardada con horario y fecha del daemon", lambda: script("""
        return [...document.querySelectorAll('main li')].some(card =>
            card.textContent.includes('Informe ficticio') &&
            card.textContent.includes('De lunes a viernes a las 09:00') &&
            card.textContent.includes('Próxima ejecución') &&
            !card.textContent.includes('Sin fecha programada'));
    """), child)


def fake_tool(driver, session, child, command, expected):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    until(f"enviar dato ficticio {expected}", lambda: script("""
        const input = document.querySelector('#msg');
        const send = document.querySelector('button[aria-label="Enviar"]');
        if (!input || !send) return false;
        // «Enviar» está desactivado mientras no hay texto: primero se escribe.
        if (input.value !== arguments[0]) {
            input.value = arguments[0];
            input.dispatchEvent(new Event('input', { bubbles: true }));
        }
        if (send.disabled) return false;
        send.click();
        return true;
    """, command), child)
    until(f"recibir dato ficticio {expected}", lambda: script("""
        return [...document.querySelectorAll('.bubble.bot .md')]
            .some(message => message.textContent.includes(arguments[0]));
    """, expected), child)


def scan_main_screens(driver, session, child):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    fake_tool(driver, session, child,
              '/tool ask_human {"question":"¿Confirmas la revisión ficticia?",'
              '"options":["Sí","No"],"timeout_s":0,"expires_in_s":3600}',
              "sigue pendiente")
    fake_tool(driver, session, child,
              '/tool task_create {"title":"Revisar tarjeta ficticia",'
              '"description":"Datos de prueba para accesibilidad."}',
              "Revisar tarjeta ficticia")
    routine_editor(driver, session, child)

    until("Te necesita con la pregunta ficticia cargada", lambda: script("""
        const button = document.querySelector('.rail button[aria-label^="Te necesita"]');
        if (!button) return false;
        if (!document.querySelector('.inbox')) button.click();
        return [...document.querySelectorAll('.inbox *')]
            .some(item => item.children.length === 0
                && item.textContent.includes('¿Confirmas la revisión ficticia?'));
    """), child)
    axe_scan(driver, session, child, "Te necesita")

    until("Tareas con la tarjeta ficticia cargada", lambda: script("""
        const button = document.querySelector('.rail button[aria-label^="Tareas"]');
        if (!button) return false;
        if (document.querySelector('main h1')?.textContent.trim() !== 'Tareas') button.click();
        const main = document.querySelector('main');
        return main?.querySelector('h1')?.textContent.trim() === 'Tareas'
            && main.textContent.includes('Revisar tarjeta ficticia')
            && !main.textContent.includes('Cargando tareas');
    """), child)
    axe_scan(driver, session, child, "Tareas")

    until("Rutinas con la rutina ficticia cargada", lambda: script("""
        const button = document.querySelector('.rail button[aria-label^="Rutinas"]');
        if (!button) return false;
        if (document.querySelector('main h1')?.textContent.trim() !== 'Rutinas') button.click();
        const main = document.querySelector('main');
        return main?.querySelector('h1')?.textContent.trim() === 'Rutinas'
            && main.textContent.includes('Informe ficticio')
            && !main.textContent.includes('Cargando rutinas');
    """), child)
    axe_scan(driver, session, child, "Rutinas")

    until("Ajustes en Bots y permisos con Coordi cargado", lambda: script("""
        const button = document.querySelector('.rail button[aria-label^="Ajustes"]');
        if (!button) return false;
        if (!document.querySelector('section.settings')) button.click();
        const settings = document.querySelector('section.settings');
        const sectionButton = [...(settings?.querySelectorAll('nav[aria-label="Secciones de Ajustes"] button') ?? [])]
            .find(item => item.textContent.trim() === 'Bots y permisos');
        if (!sectionButton) return false;
        if (sectionButton.getAttribute('aria-current') !== 'true') sectionButton.click();
        const content = settings?.querySelector('.content');
        const section = content?.querySelector('section[aria-label="Bots y permisos"]');
        return settings?.querySelector('#settings-title')?.textContent.trim() === 'Ajustes'
            && sectionButton.getAttribute('aria-current') === 'true'
            && content?.getAttribute('aria-label') === 'Bots y permisos'
            && section?.querySelector('h2')?.textContent.trim() === 'Bots y permisos'
            && [...(section?.querySelectorAll('li button') ?? [])]
                .some(row => row.textContent.includes('Coordi'));
    """), child)
    axe_scan(driver, session, child, "Ajustes")


def screenshot(driver, session, directory, scenario):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{scenario}.png"
    png = base64.b64decode(driver.request("GET", session + "/screenshot"), validate=True)
    if not png.startswith(b"\x89PNG\r\n\x1a\n"):
        raise ValueError("WebDriver no devolvió una captura PNG")
    path.write_bytes(png)
    print(f"Captura del escenario ficticio: {path}")


def compact_navigation(driver, session, child):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    def set_viewport_width(target):
        for _ in range(8):
            actual = script("return window.innerWidth;")
            if actual == target:
                return
            rect = driver.request("GET", session + "/window/rect")
            rect["width"] += target - actual
            driver.request("POST", session + "/window/rect", rect)
            deadline = time.monotonic() + 1
            while time.monotonic() < deadline:
                if script("return window.innerWidth;") != actual:
                    break
                time.sleep(0.05)
        if script("return window.innerWidth;") != target:
            raise AssertionError(f"No se pudo ajustar el área visible a {target}px")

    def click_visible(selector):
        element_key = "element-6066-11e4-a52e-4f735466cecf"
        element = driver.request("POST", session + "/element", {
            "using": "css selector", "value": selector,
        })[element_key]
        driver.request("POST", f"{session}/element/{element}/click", {})

    initial_rect = driver.request("GET", session + "/window/rect")
    initial_width = script("return window.innerWidth;")
    try:
        set_viewport_width(720)
        until("Menú compacto visible y utilizable a 720px", lambda: script("""
            const button = document.querySelector('.nav-toggle');
            return button?.textContent.trim() === 'Menú'
                && button.getClientRects().length > 0
                && !button.closest('[inert]')
                && document.documentElement.scrollWidth <= window.innerWidth;
        """), child)
        click_visible(".nav-toggle")
        until("menú abierto y destino de Tareas accesible", lambda: script("""
            const menu = document.querySelector('.nav-toggle');
            const target = document.querySelector('.rail-item[aria-label^="Tareas"]');
            return menu?.getAttribute('aria-expanded') === 'true'
                && target?.getClientRects().length > 0
                && !target.disabled
                && !target.closest('[inert]');
        """), child)
        click_visible('.find')
        until("abrir la paleta cierra el menú y conserva el foco de búsqueda", lambda: script("""
            const menu = document.querySelector('.nav-toggle');
            const search = document.querySelector('[role="dialog"] input[aria-label="Buscar"]');
            return menu?.getAttribute('aria-expanded') === 'false'
                && search && document.activeElement === search;
        """), child)
        search = driver.request("POST", session + "/element", {
            "using": "css selector", "value": '[role="dialog"] input[aria-label="Buscar"]',
        })["element-6066-11e4-a52e-4f735466cecf"]
        driver.request("POST", f"{session}/element/{search}/value", {"text": "\ue00c"})
        until("cerrar la paleta para seguir usando la navegación", lambda: script(
            "return !document.querySelector('[role=dialog]');"), child)
        click_visible('.nav-toggle')
        until("menú reabierto para elegir Tareas", lambda: script("""
            const menu = document.querySelector('.nav-toggle');
            const target = document.querySelector('.rail-item[aria-label^="Tareas"]');
            return menu?.getAttribute('aria-expanded') === 'true' && target && !target.closest('[inert]');
        """), child)
        click_visible('.rail-item[aria-label^="Tareas"]')
        until("navegación a Tareas cierra el menú y devuelve el foco", lambda: script("""
            const menu = document.querySelector('.nav-toggle');
            const destination = document.querySelector('.rail-item[aria-label^="Tareas"]');
            return destination?.getAttribute('aria-current') === 'page'
                && menu?.getAttribute('aria-expanded') === 'false'
                && document.activeElement === menu;
        """), child)

        click_visible('.nav-toggle')
        until("menú abierto antes de cruzar el umbral", lambda: script("""
            return document.querySelector('.nav-toggle')?.getAttribute('aria-expanded') === 'true';
        """), child)
        set_viewport_width(721)
        until("al cruzar a 721px, el menú se cierra y la navegación vuelve al flujo", lambda: script("""
            const nav = document.querySelector('.grid-content');
            const rail = document.querySelector('.rail');
            return window.innerWidth === 721
                && !window.matchMedia('(max-width: 720px)').matches
                && !document.querySelector('.nav-toggle')
                && !nav?.classList.contains('compact-navigation')
                && !nav?.inert
                && rail?.getClientRects().length > 0
                && document.documentElement.scrollWidth <= window.innerWidth;
        """), child)
        print("Navegación compacta: destino real a 720px, foco restaurado y transición a 721px.")
    finally:
        driver.request("POST", session + "/window/rect", initial_rect)
        until("restaurar el tamaño original de la ventana", lambda: script(
            "return window.innerWidth === arguments[0];", initial_width), child)


def onboarding(driver, session, child, daemon_socket, scan_a11y=False, capture=None):
    """Primer arranque desde un perfil limpio hasta el chat de Coordi y el equipo opcional.

    `capture(nombre)`, si se pasa, guarda una captura de la ventana en cada paso.
    """
    capture = capture or (lambda _name: None)

    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    def click(label):
        return script("""
            const button = [...document.querySelectorAll('button')].find(
                b => !b.disabled && b.textContent.trim().startsWith(arguments[0])
            );
            if (!button) return false;
            button.click();
            return true;
        """, label)

    def guide_title(title):
        return lambda: script("""
            return document.querySelector('#guide-title')?.textContent.trim() === arguments[0];
        """, title)

    until("guía automática pendiente con el motor falso en el catálogo", lambda: script("""
        return document.querySelector('#guide-title')?.textContent.trim() === '¿Con qué IA quieres trabajar?'
            && [...document.querySelectorAll('.engine-card h3')]
                .some(h3 => h3.textContent.trim() === 'Motor de pruebas');
    """), child)
    capture("paso-1-elige-ia")
    if scan_a11y:
        until("título de la guía dentro de un único main visible", lambda: script("""
            const main = document.querySelector('#guide-title')?.closest('main');
            return document.querySelectorAll('main').length === 1
                && !!main?.getClientRects().length && getComputedStyle(main).visibility === 'visible';
        """), child)
        axe_scan(driver, session, child, "preparación inicial")
    # Antes de elegir motor: se sale a Ajustes, se retoma y se vuelve a la guía pendiente.
    resume_guide(driver, session, child, capture=capture)
    until("motor falso disponible otra vez en la guía pendiente", lambda: script("""
        if (document.querySelector('#guide-title')?.textContent.trim() !== '¿Con qué IA quieres trabajar?') return false;
        const card = [...document.querySelectorAll('.engine-card')]
            .find(card => card.querySelector('h3')?.textContent.trim() === 'Motor de pruebas');
        const button = [...(card?.querySelectorAll('button') ?? [])]
            .find(b => !b.disabled && b.textContent.trim() === 'Usar esta IA');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    # El motor falso no pide clave: el paso 2 confirma el acceso y espera «Siguiente».
    until("paso 2 sin clave con el acceso confirmado", lambda: script("""
        const guide = document.querySelector('main[aria-labelledby="guide-title"]');
        return guide?.querySelector('#guide-title')?.textContent.trim() === 'Prepara el acceso'
            && guide.textContent.includes('Motor de pruebas ya tiene acceso.')
            && !guide.querySelector('#guide-key, input[type=password]');
    """), child)
    capture("paso-2-prepara-acceso")
    until("pasar a Coordi con Siguiente", lambda: click("Siguiente"), child)
    until("paso de Coordi sin clave", lambda: script("""
        return document.querySelector('#guide-title')?.textContent.trim() === 'Ponle nombre a tu asistente'
            && !document.querySelector('#guide-key') && !!document.querySelector('#guide-mascot');
    """), child)
    until("elegir una forma distinta", lambda: script("""
        const select = document.querySelector('#guide-mascot');
        if (!select || select.options.length < 2) return false;
        select.selectedIndex = 1;
        select.dispatchEvent(new Event('change', { bubbles: true }));
        return Boolean(select.value);
    """), child)
    until("ponerle nombre", lambda: script("""
        const field = document.querySelector('#guide-name');
        if (!field) return false;
        field.value = 'Coordi';
        field.dispatchEvent(new Event('input', { bubbles: true }));
        return true;
    """), child)
    capture("paso-3-prepara-coordi")
    def open_chat_below_mascot():
        # Exactamente un «Abrir el chat» en la guía y justo debajo del desplegable.
        state = script("""
            const guide = document.querySelector('main[aria-labelledby="guide-title"]');
            const buttons = [...(guide?.querySelectorAll('button') ?? [])]
                .filter(b => b.textContent.trim() === 'Abrir el chat');
            const select = guide?.querySelector('#guide-mascot');
            if (buttons.length !== 1 || !select) return { count: buttons.length };
            const [button] = buttons;
            const below = select.nextElementSibling === button;
            if (below && !button.disabled) button.click();
            return { count: 1, below, clicked: below && !button.disabled };
        """)
        assert state["count"] == 1 and state.get("below", True), \
            f"«Abrir el chat» debe ser único y seguir a #guide-mascot: {state}"
        return state.get("clicked")

    until("abrir el chat desde la mascota", open_chat_below_mascot, child)
    until("chat de Coordi sin guía pendiente", lambda: script("""
        return document.querySelector('#msg')?.placeholder.includes('Coordi')
            && !document.querySelector('#guide-title');
    """), child)
    bots = daemon_request(daemon_socket, {"type": "list_bots"})["bots"]
    assert [(bot["name"], bot["engine"]) for bot in bots] == [("Coordi", "fake")], bots
    capture("chat-coordi")

    # Equipo y forja opcionales: se retoman desde Ajustes una vez abierto el chat.
    open_resume_guide(driver, session, child)
    until("abrir el equipo desde la configuración actual", lambda: script("""
        const guide = document.querySelector('main[aria-labelledby="guide-title"]');
        const button = [...(guide?.querySelectorAll('button') ?? [])]
            .find(b => b.textContent.trim() === 'Configurar equipo');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("abrir la conexión de forja desde el equipo", lambda: click("Conectar un servicio de proyectos"), child)
    until("paso opcional de forja", guide_title("Conecta GitHub, Gitea o Forgejo"), child)
    capture("forja-opcional")
    until("saltar la conexión y pasar al equipo", lambda: click("Configurar equipo"), child)
    until("volver a la forja desde el equipo", lambda: click("Atrás"), child)
    until("forja conservada al volver", guide_title("Conecta GitHub, Gitea o Forgejo"), child)
    until("retomar la preparación del equipo", lambda: click("Configurar equipo"), child)
    until("vista de equipo con un único main", lambda: script("""
        return document.querySelectorAll('main').length === 1
            && !!document.querySelector('main #team-guide-title')?.getClientRects().length;
    """), child)
    capture("equipo-opcional")
    added = daemon_request(daemon_socket, {"type": "create_bot", "name": "Programador"})["bot"]
    until("reflejar el homónimo sin refrescar", lambda: script("""
        const row = [...document.querySelectorAll('fieldset .card')]
            .find(card => card.querySelector('h3')?.textContent === 'Programador');
        return row?.textContent.includes('mismo nombre, otra plantilla') && !row.querySelector('button');
    """), child)
    daemon_request(daemon_socket, {"type": "delete_bot", "id": added["id"]})
    before = daemon_request(daemon_socket, {"type": "list_bots"})["bots"]
    until("abrir el editor desde la vista previa", lambda: script("""
        const row = [...document.querySelectorAll('fieldset .card')]
            .find(card => card.textContent.includes('Programador'));
        const button = row?.querySelector('button[aria-label="Cambiar la propuesta de Programador"]');
        if (!button || button.matches(':disabled') || !row.textContent.includes('IA sugerida: Motor de pruebas')
            || !row.textContent.includes('Puede trabajar en el código')
            || !row.textContent.includes('Usa los permisos del equipo: hace solo lo que se puede comprobar')) return false;
        button.click();
        return true;
    """), child)
    until("abrir el alta sin guardar nada", lambda: script("""
        const dev = [...document.querySelectorAll('label.toggle')]
            .find(label => label.textContent.includes('Programar tareas'));
        const motor = [...document.querySelectorAll('label.field')]
            .find(label => label.querySelector('span')?.textContent === 'Motor')?.querySelector('select');
        return [...document.querySelectorAll('input')].some(input => input.value === 'Programador')
            && document.body.textContent.includes('Plantilla «Programador»')
            && dev?.querySelector('input')?.checked && motor?.value === 'default';
    """), child)
    until("volver al equipo sin guardar", lambda: click("Volver al equipo"), child)
    until("el programador sigue disponible sin guardarlo", lambda: script("""
        return [...document.querySelectorAll('button')]
            .some(button => button.textContent.trim() === 'Añadir Programador al equipo');
    """), child)
    assert daemon_request(daemon_socket, {"type": "list_bots"})["bots"] == before
    until("saltar el equipo al chat", lambda: click("Continuar al chat"), child)
    until("chat de Coordi sin guía pendiente", lambda: script("""
        return document.querySelector('#msg')?.placeholder.includes('Coordi')
            && !document.querySelector('#guide-title');
    """), child)
    print("Primer arranque: motor falso y mascota elegidos, chat de Coordi abierto.")


def streaming(driver, session, child, capture=None):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    until("chat conectado", lambda: script(
        "return document.querySelector('#msg')?.placeholder.startsWith('Escribe a ');"
    ), child)
    expected = "Alfa bravo charlie delta eco foxtrot golf hotel"
    script("""
        window.__streamE2e = [];
        const observer = new MutationObserver(() => {
            for (const bubble of document.querySelectorAll('.bubble.bot .md')) {
                const text = bubble.textContent.trim();
                if (!text.startsWith('Alfa')) continue;
                const stream = bubble.closest('.bubble').classList.contains('streaming');
                const last = window.__streamE2e.at(-1);
                if (last?.text !== text || last?.stream !== stream) {
                    window.__streamE2e.push({ text, stream });
                }
            }
        });
        observer.observe(document.body, {
            subtree: true, childList: true, characterData: true, attributes: true,
        });
    """)
    element = "element-6066-11e4-a52e-4f735466cecf"

    def find(selector):
        return driver.request("POST", session + "/element",
                              {"using": "css selector", "value": selector})[element]

    composer = find("#msg")
    driver.request("POST", f"{session}/element/{composer}/value", {"text": f"/say {expected}"})
    send = find('button[aria-label="Enviar"]')
    driver.request("POST", f"{session}/element/{send}/click", {})
    samples = until("respuesta completa", lambda: script("""
        const last = window.__streamE2e.at(-1);
        return last && !last.stream ? window.__streamE2e : null;
    """), child)
    assert samples[-1] == {"text": expected, "stream": False}, samples
    partials = [sample["text"] for sample in samples if sample["stream"] and sample["text"] != expected]
    assert len(partials) >= 2, samples
    assert all(longer.startswith(shorter) and len(longer) > len(shorter)
               for shorter, longer in zip(partials, [*partials[1:], expected])), samples
    print("Streaming: al menos dos prefijos crecientes y respuesta final completa.")
    if capture:
        capture("primera-respuesta-coordi")

    resume_guide(driver, session, child)
    until("recuperar la conversación anterior", lambda: script("""
        return [...document.querySelectorAll('.bubble.bot .md')]
            .some(b => b.textContent.trim() === arguments[0]) && !document.querySelector('#guide-title');
    """, expected), child)


def open_resume_guide(driver, session, child):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    until("abrir Ajustes", lambda: script("""
        const button = document.querySelector('.rail button[aria-label^="Ajustes"]');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("retomar la guía", lambda: script("""
        const button = [...document.querySelectorAll('button')]
            .find(b => b.querySelector('strong')?.textContent.trim() === 'Retomar la guía');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("configuración actual sin pedir clave", lambda: script("""
        const guide = document.querySelector('main[aria-labelledby="guide-title"]');
        return document.querySelectorAll('main').length === 1 && !!guide?.getClientRects().length
            && guide.textContent.includes('Configuración actual') && !guide.querySelector('input[type=password]');
    """), child)


def resume_guide(driver, session, child, existing_forge=False, capture=None):
    def script(source, *args):
        return driver.request("POST", session + "/execute/sync",
                              {"script": source, "args": args})

    open_resume_guide(driver, session, child)
    if capture:
        capture("ajustes-retomar-guia")
    until("revisar la configuración sin pedir clave", lambda: script("""
        const guide = document.querySelector('main[aria-labelledby="guide-title"]');
        if (document.querySelectorAll('main').length !== 1 || !guide?.getClientRects().length
            || !guide.textContent.includes('Configuración actual') || guide.querySelector('input[type=password]')) return false;
        const button = [...guide.querySelectorAll('button')].find(b => b.textContent.trim() === 'Configurar equipo');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("equipo retomado desde Ajustes dentro de un único main", lambda: script("""
        const main = document.querySelector('main[aria-labelledby="team-guide-title"]');
        if (document.querySelectorAll('main').length !== 1 || !main?.getClientRects().length) return false;
        const back = [...main.querySelectorAll('button')].find(b => b.textContent.trim() === 'Atrás');
        if (!main.querySelector('.card') || !back || back.disabled) return false;
        back.click();
        return true;
    """), child)
    until("abrir la conexión desde la configuración actual", lambda: script("""
        const guide = document.querySelector('main[aria-labelledby="guide-title"]');
        const button = [...(guide?.querySelectorAll('button') ?? [])]
            .find(b => b.textContent.trim() === 'Conectar un servicio de proyectos');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    if existing_forge:
        until("mostrar la forja guardada sin edición ni prueba", lambda: script("""
            const guide = document.querySelector('main[aria-labelledby="guide-title"]');
            return guide?.textContent.includes('Forja ficticia guardada')
                && guide.textContent.includes('Edita esta conexión desde Ajustes')
                && !guide.querySelector('form, input[name="forge-token"]');
        """), child)
        return
    until("enviar un repositorio inválido sin contactar ninguna forja", lambda: script("""
        const token = document.querySelector('input[name="forge-token"]');
        if (!token) return false;
        const repo = token.form.querySelector('input[placeholder="propietario/nombre"]');
        if (!repo) return false;
        repo.value = 'repositorio-sin-propietario';
        repo.dispatchEvent(new Event('input', { bubbles: true }));
        token.value = 'ficticio-no-guardar';
        token.form.requestSubmit();
        return token.value === '';
    """), child)
    until("no mostrar la clave ni retenerla al fallar", lambda: script("""
        const token = document.querySelector('input[name="forge-token"]');
        const error = token?.form.querySelector('[role="alert"]');
        const exit = [...document.querySelectorAll('button')]
            .find(b => b.textContent.trim() === 'Continuar al chat');
        return error?.textContent.includes('No se pudo guardar la conexión')
            && !error.textContent.includes('ficticio-no-guardar') && token.value === ''
            && !token.form.querySelector('button[type="submit"]').disabled && exit && !exit.disabled;
    """), child)
    until("salir sin guardar otro token", lambda: script("""
        const token = document.querySelector('input[name="forge-token"]');
        const button = [...document.querySelectorAll('button')]
            .find(b => b.textContent.trim() === 'Atrás');
        if (!token || !button || button.disabled) return false;
        token.value = 'ficticio-sin-enviar';
        button.click();
        return true;
    """), child)
    until("reabrir la conexión", lambda: script("""
        const button = [...document.querySelectorAll('button')]
            .find(b => b.textContent.trim() === 'Conectar un servicio de proyectos');
        if (!button) return false;
        button.click();
        return true;
    """), child)
    until("saltar con el campo vacío", lambda: script("""
        const token = document.querySelector('input[name="forge-token"]');
        const button = [...document.querySelectorAll('button')]
            .find(b => b.textContent.trim() === 'Continuar al chat');
        if (!token || !button || token.value !== '') return false;
        button.click();
        return true;
    """), child)


def daemon_request(daemon_socket, req):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(4)
        client.connect(str(daemon_socket))
        with client.makefile("rwb") as stream:
            request = {"id": 1, "req": req}
            stream.write((json.dumps(request) + "\n").encode())
            stream.flush()
            reply = json.loads(stream.readline())
            return reply["reply"]


def seed_existing_forge(daemon_socket):
    reply = daemon_request(daemon_socket, {
        "type": "save_plugin", "kind": "github",
        "display_name": "Forja ficticia guardada", "enabled": True,
        "config": {"base_url": "https://forge.example.invalid"},
        "token": "ficticio-nunca-enviar-a-la-red",
    })
    assert reply.get("type") == "plugin", "No se pudo guardar la forja del fixture"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=Path("target/debug"))
    parser.add_argument("--port", type=int, default=4444)
    parser.add_argument("--scenario", choices=("onboarding", "streaming", "states", "merge", "a11y", "routine-schedule"),
                        default="streaming")
    parser.add_argument("--artifacts", type=Path, default=Path("target/desktop-e2e-artifacts"))
    args = parser.parse_args()
    if not 1024 <= args.port < 65535:
        parser.error("--port debe estar entre 1024 y 65534")
    binaries = args.bin_dir.resolve()
    missing = [tool for tool in ("tauri-driver", "WebKitWebDriver") if not shutil.which(tool)]
    missing.extend(name for name in ("omabotd", "omabot-desktop")
                   if not os.access(binaries / name, os.X_OK))
    if args.scenario == "routine-schedule" and not os.access(binaries / "omabot", os.X_OK):
        missing.append("omabot")
    if not os.environ.get("DISPLAY"):
        missing.append("DISPLAY (ejecutar con xvfb-run)")
    if missing:
        print(f"E2E {args.scenario} omitido: falta {', '.join(missing)}.")
        return 77
    for port in (args.port, args.port + 1):
        with socket.socket() as probe:
            # El escenario anterior deja conexiones en TIME_WAIT: no impiden escuchar, y sin
            # esta opción el segundo escenario seguido fallaría. Un proceso a la escucha sí choca.
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                probe.bind(("127.0.0.1", port))
            except OSError as error:
                parser.error(f"No se puede usar el puerto {port}: {error}")
    artifact_dir = args.artifacts.resolve()
    with fixture_dir() as root:
        runtime = root / "run"
        runtime.mkdir(mode=0o700)
        daemon_socket = root / "d.sock"
        env = {key: value for key, value in os.environ.items() if not key.startswith("OMABOT_")}
        env.update(
            HOME=str(root), XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"), XDG_CACHE_HOME=str(root / "cache"),
            XDG_STATE_HOME=str(root / "state"), XDG_RUNTIME_DIR=str(runtime),
            TMPDIR=str(root),
            OMABOT_ENGINE="fake", OMABOT_DATA_DIR=str(root / "daemon"),
            OMABOT_SOCKET=str(daemon_socket), OMABOT_APP_SOCKET=str(root / "app.sock"),
            # La pausa deja ver el streaming. El aviso de una rutina es largo: con pausa, el
            # motor falso tardaría medio minuto en repetirlo y el escenario agotaría su plazo.
            OMABOT_SECRETS="memory",
            OMABOT_FAKE_DELAY_MS="0" if args.scenario == "routine-schedule" else "300",
            OMABOT_PR_SYNC_SECS="0", OMABOT_WELCOME="off",
            GDK_BACKEND="x11",
        )
        # Ninguna petición a la forja ficticia debe atravesar un proxy heredado.
        for key in list(env):
            if key.lower().endswith("_proxy"):
                env.pop(key)
        with process([binaries / "omabotd"], env) as daemon:
            until("socket del daemon", daemon_socket.is_socket, daemon)
            with process(["tauri-driver", "--port", str(args.port),
                          "--native-port", str(args.port + 1)], env) as child:
                driver = Driver(args.port)
                until("WebDriver listo", driver.ready, child)
                capabilities = {
                    "tauri:options": {"application": str(binaries / "omabot-desktop")},
                }
                result = driver.request("POST", "/session", {"capabilities": {"alwaysMatch": capabilities}})
                session = "/session/" + result["sessionId"]
                failed = False
                # El recorrido aislado y el escenario completo guardan una captura por paso.
                capture = None
                if args.scenario in ("onboarding", "streaming"):
                    capture_prefix = args.scenario
                    def capture(step):
                        screenshot(driver, session, artifact_dir, f"{capture_prefix}-{step}")
                try:
                    onboarding(driver, session, child, daemon_socket,
                               scan_a11y=args.scenario == "a11y", capture=capture)
                    if args.scenario == "onboarding":
                        print("Primer arranque: recorrido aislado con motor falso y capturas por pantalla.")
                    elif args.scenario == "streaming":
                        streaming(driver, session, child, capture=capture)
                        routine_editor(driver, session, child)
                        seed_existing_forge(daemon_socket)
                        resume_guide(driver, session, child, existing_forge=True)
                    elif args.scenario == "a11y":
                        axe_scan(driver, session, child, "chat principal")
                        scan_main_screens(driver, session, child)
                        compact_navigation(driver, session, child)
                        print("a11y: analizadas preparación inicial, chat principal, Te necesita, "
                              "Tareas, Rutinas y Ajustes.")
                    elif args.scenario == "routine-schedule":
                        from scenarios import routine_schedule
                        routine_schedule(driver, session, child, daemon_socket, binaries / "omabot", env)
                    else:
                        from scenarios import states, merge
                        scenario = {"states": states, "merge": merge}[args.scenario]
                        scenario(driver, session, child, daemon_socket)
                    screenshot(driver, session, artifact_dir, args.scenario)
                except Exception:
                    failed = True
                    try:
                        screenshot(driver, session, artifact_dir, args.scenario)
                    except Exception as error:
                        print(f"No se pudo recoger la captura: {error}")
                    raise
                finally:
                    try:
                        driver.request("DELETE", session)
                    except Exception:
                        if not failed:
                            raise


if __name__ == "__main__":
    raise SystemExit(main())
