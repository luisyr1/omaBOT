#!/usr/bin/env python3
"""Comprueba los metadatos de un PR sin ejecutar código de su rama."""

import argparse
import base64
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit


# Rama que crea omabotd: bot/<uuid de la tarea>[-<slug del título>].
BRANCH = re.compile(
    r"bot/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?:-[a-z0-9]+(?:-[a-z0-9]+)*)?"
)
ISSUE_REF = re.compile(r"#([1-9][0-9]*)")
REPO = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
SHA = re.compile(r"[a-f0-9]{40}")
MAX_COMMITS = 250
FETCH_DEPTH = MAX_COMMITS + 1
MAX_GRAPH_COMMITS = 10_000
MAX_BYTES = 16 * 1024 * 1024


class InvalidPR(Exception):
    """Metadatos incompletos o convenciones incumplidas."""


def regular_input(path):
    with Path(path).open("rb") as handle:
        return json_bytes(handle.read(MAX_BYTES + 1))


def json_bytes(data):
    if len(data) > MAX_BYTES:
        raise InvalidPR("Los metadatos exceden el límite de tamaño.")
    return json.loads(data)


def is_bot_pr(pr):
    branch = pr["head"]["ref"]
    if not branch.startswith("bot/"):
        return False
    if not BRANCH.fullmatch(branch):
        raise InvalidPR("La rama debe tener el formato bot/<id-de-tarea>-<slug>.")
    if not isinstance(pr["title"], str) or not pr["title"].strip():
        raise InvalidPR("Falta un título no vacío.")
    return True


def verify_issue_links(pr, issues):
    """Cada issue citada en un trailer Refs de los commits aparece en el cuerpo."""
    body = pr.get("body") or ""
    for issue in sorted(issues, key=int):
        if not re.search(rf"(?im)^[ \t]*(?:[-*][ \t]+)?(?:Closes|Refs:?)[ \t]+#{issue}\b", body):
            raise InvalidPR(f"Falta una línea Closes #{issue} o Refs: #{issue} en el cuerpo.")


def run_git(*args, transport=None, data=None):
    # No se heredan trazas, redirecciones de Git ni el token bruto del job.
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.startswith("GIT_") and key not in ("OMABOT_JOB_TOKEN", "OMABOT_GIT_HTTP_HEADER")
    }
    env.update(
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_CONFIG_NOSYSTEM="1",
        GIT_TERMINAL_PROMPT="0",
        GIT_NO_REPLACE_OBJECTS="1",
        GIT_NO_LAZY_FETCH="1",
    )
    command = ["git", "-c", "core.hooksPath=" + os.devnull]
    if transport is not None:
        protocol, token = transport
        command += [
            "-c", f"protocol.{protocol}.allow=always",
            "-c", "protocol.allow=never",
            "-c", "http.followRedirects=false",
            "-c", "http.extraHeader=",
            "-c", "credential.helper=",
        ]
        if token:
            auth = base64.b64encode(f"x-access-token:{token}".encode()).decode("ascii")
            # Configuración efímera por entorno, sin guardar el token ni pasarlo por argv.
            env["OMABOT_GIT_HTTP_HEADER"] = "Authorization: Basic " + auth
            command += ["--config-env=http.extraHeader=OMABOT_GIT_HTTP_HEADER"]
    return subprocess.run(
        command + list(args),
        input=data,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        timeout=120 if transport is not None else 10,
        check=True,
    ).stdout


def remote_transport():
    # El origen lo fija el checkout de confianza. Nunca se usan URLs del PR.
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    server = os.environ.get("GITHUB_SERVER_URL", "").rstrip("/")
    parsed = urlsplit(server)
    origin = run_git("remote", "get-url", "origin").decode().rstrip("\n")
    if (
        not REPO.fullmatch(repo)
        or parsed.scheme != "https"
        or not parsed.hostname
        or parsed.username is not None
        or parsed.password is not None
        or parsed.query
        or parsed.fragment
        or origin not in (f"{server}/{repo}", f"{server}/{repo}.git")
    ):
        raise InvalidPR("El origen Git no coincide con el repositorio HTTPS del runner.")
    return "https", os.environ.get("OMABOT_JOB_TOKEN")


def check_shallow_history(base, head):
    shallow_file = Path(run_git("rev-parse", "--git-path", "shallow").decode().rstrip("\n"))
    if not shallow_file.is_file():
        return
    shallow = set(shallow_file.read_bytes().splitlines())
    # Una frontera compartida solo oculta ancestros comunes. Si es exclusiva
    # de la base o de la cabecera, el rango podría incluir u omitir commits.
    sides = run_git(
        "rev-list", "--left-right", f"--max-count={MAX_GRAPH_COMMITS + 1}", f"{base}...{head}"
    ).splitlines()
    if len(sides) > MAX_GRAPH_COMMITS or any(sha[1:] in shallow for sha in sides):
        raise InvalidPR("El historial descargado no permite comprobar el rango completo del PR.")


def read_git_commits(base, head):
    revision_range = f"{base}..{head}"
    shas = run_git("rev-list", f"--max-count={MAX_COMMITS + 1}", revision_range).splitlines()
    if not 1 <= len(shas) <= MAX_COMMITS:
        raise InvalidPR(f"El PR debe incluir entre 1 y {MAX_COMMITS} commits.")
    check_shallow_history(base, head)
    # Acota el tamaño antes de pedir a Git los mensajes completos.
    sizes = run_git("cat-file", "--batch-check=%(objectsize)", data=b"\n".join(shas) + b"\n")
    if sum(map(int, sizes.splitlines())) > MAX_BYTES:
        raise InvalidPR("Los metadatos exceden el límite de tamaño.")
    raw = run_git("log", "--no-notes", "--no-use-mailmap", "--no-show-signature",
                  "--encoding=UTF-8", "-z", "--format=%H%x00%B", revision_range)
    fields = raw.decode("utf-8").split("\0")
    if len(fields) != 2 * len(shas) + 1 or fields[-1]:
        raise InvalidPR("Git no devolvió una lista válida de commits.")
    return [
        {"sha": sha, "commit": {"message": message}}
        for sha, message in zip(fields[0:-1:2], fields[1:-1:2])
    ]


def read_remote_commits(event, pr):
    number = event.get("number", pr.get("number"))
    base, head = pr["base"]["sha"], pr["head"]["sha"]
    if type(number) is not int or number < 1:
        raise InvalidPR("El evento no identifica un número de PR válido.")
    if not all(isinstance(sha, str) and SHA.fullmatch(sha) for sha in (base, head)):
        raise InvalidPR("El evento no identifica SHA válidos para la base y la cabecera.")
    if run_git("rev-parse", "--verify", "HEAD").strip() != base.encode():
        raise InvalidPR("El checkout no corresponde a la base del evento.")

    transport = remote_transport()
    ref = f"refs/pull/{number}/head"
    fetched = "refs/omabot/check-pr/head"
    changed = "La cabecera del PR cambió. Ejecuta el evento más reciente."
    try:
        # Se profundizan ambos extremos para no confundir historia común
        # con commits del PR si la rama quedó por detrás de la base.
        run_git(
            "fetch", "--no-tags", "--no-recurse-submodules", "--no-auto-maintenance",
            "--no-write-fetch-head", "--refmap=", f"--depth={FETCH_DEPTH}",
            "origin", base, f"+{ref}:{fetched}", transport=transport,
        )
    except subprocess.SubprocessError:
        raise InvalidPR("No se pudieron leer por Git la base y la cabecera del PR.") from None
    if run_git("rev-parse", "--verify", fetched).strip() != head.encode():
        raise InvalidPR(changed)

    commits = read_git_commits(base, head)
    # Una consulta nueva detecta un push durante la lectura de los objetos.
    try:
        current = run_git("ls-remote", "--refs", "origin", ref, transport=transport)
    except subprocess.SubprocessError:
        raise InvalidPR("No se pudo confirmar por Git la cabecera actual del PR.") from None
    if current.strip() != f"{head}\t{ref}".encode():
        raise InvalidPR(changed)
    return commits


def read_trailers(message):
    # --parse solo interpreta los trailers existentes. El texto entra por stdin.
    parsed = run_git("interpret-trailers", "--parse", data=message.encode("utf-8"))
    trailers = {}
    for line in parsed.decode("utf-8").splitlines():
        key, sep, value = line.partition(":")
        if sep:
            trailers.setdefault(key.strip().casefold(), []).append(value.strip())
    return trailers


def verify_commits(commits, head):
    if not isinstance(commits, list) or not 1 <= len(commits) <= MAX_COMMITS:
        raise InvalidPR("Falta una lista válida de commits del PR.")
    if not isinstance(head, str) or not SHA.fullmatch(head):
        raise InvalidPR("El evento no identifica un SHA de cabecera válido.")
    seen = set()
    issues = set()
    for commit in commits:
        sha = commit["sha"]
        if not isinstance(sha, str) or not SHA.fullmatch(sha) or sha in seen:
            raise InvalidPR("La lista contiene un SHA inválido o repetido.")
        seen.add(sha)
        trailers = read_trailers(commit["commit"]["message"])
        missing = [key for key in ("Bot", "Engine") if not any(trailers.get(key.casefold(), []))]
        if missing:
            raise InvalidPR(f"Commit {sha[:12]}: faltan trailers no vacíos: {', '.join(missing)}.")
        for value in trailers.get("refs", []):
            issues.update(ISSUE_REF.findall(value))
    if head not in seen:
        raise InvalidPR("La lista de commits no corresponde a la cabecera del evento.")
    return issues


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--event", default=os.environ.get("GITHUB_EVENT_PATH"))
    parser.add_argument("--commits", help="JSON de commits para pruebas locales, sin red.")
    options = parser.parse_args()
    if not options.event:
        parser.error("indica --event o GITHUB_EVENT_PATH")
    try:
        event = regular_input(options.event)
        pr = event["pull_request"]
        if not is_bot_pr(pr):
            print("Rama humana: no se aplican las convenciones de bots.")
            return 0
        commits = regular_input(options.commits) if options.commits else read_remote_commits(event, pr)
        verify_issue_links(pr, verify_commits(commits, pr["head"]["sha"]))
    except InvalidPR as error:
        print(f"Convenciones de PR: {error}", file=sys.stderr)
        return 1
    except (OSError, KeyError, TypeError, ValueError, AttributeError, subprocess.SubprocessError):
        # No se imprimen valores del PR, rutas privadas, salida de git ni tokens.
        print("Convenciones de PR: no se pudieron interpretar los metadatos.", file=sys.stderr)
        return 1
    print("PR de bot: convenciones verificadas.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
