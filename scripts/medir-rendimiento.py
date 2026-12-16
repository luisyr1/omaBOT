"""Mide los presupuestos en Linux con un daemon fake aislado."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import shlex
import signal
import socket
import statistics
import subprocess
import tempfile
import time


class GroupStillRunning(RuntimeError):
    pass


def members(group):
    for path in Path("/proc").glob("[0-9]*/stat"):
        try:
            fields = path.read_bytes().rsplit(b")", 1)[1].split()
        except (FileNotFoundError, ProcessLookupError):
            continue
        if int(fields[2]) == group and fields[0] not in (b"Z", b"X"):
            yield path.parent.name


@contextmanager
def process(binary, env):
    child = subprocess.Popen([binary], env=env, start_new_session=True,
                             stdout=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
    try:
        yield child
    finally:
        try:
            stop_group(child)
        except (OSError, subprocess.TimeoutExpired) as error:
            raise GroupStillRunning("No se pudo confirmar el cierre") from error


def stop_group(child):
    # El líder no se recolecta antes de confirmar el cierre del grupo.
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(child.pid, sig)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if not any(members(child.pid)):
                child.wait(timeout=1)
                return
            time.sleep(0.05)
    raise GroupStillRunning(f"El grupo {child.pid} sigue activo")


def ready(child, path, start):
    while time.perf_counter_ns() - start < 10_000_000_000:
        if os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
            break
        with socket.socket(socket.AF_UNIX) as sock:
            try:
                sock.connect(path)
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(0.001)
            else:
                return (time.perf_counter_ns() - start) / 1e6
    raise RuntimeError("El daemon no llegó a aceptar conexiones")


def summary(label, samples):
    print(f"{label} · mediana {statistics.median(samples):.2f} · "
          f"rango {min(samples):.2f}–{max(samples):.2f} · n={len(samples)}", flush=True)


def idle(label, pids, env):
    samples = []
    for _ in range(10):
        output = subprocess.check_output(["ps", "-o", "rss=", "-p", pids()], env=env)
        samples.append(sum(map(int, output.split())) * 1024 / 1_000_000)
        time.sleep(1)
    summary(f"RSS de {label} (MB)", samples)
    print(f"CPU de {label} (% de un núcleo)", flush=True)
    subprocess.run(["pidstat", "-u", "-p", pids(), "1", "30"], check=True, env=env)


def wakeups(child, env, seconds=60):
    # sched_wakeup se emite desde el hilo que despierta a otro. Filtrar por el
    # TID de destino incluye a todos los hilos del daemon, no solo al principal.
    def threads():
        return sorted(int(path.name) for path in Path(f"/proc/{child.pid}/task").iterdir())

    tids = threads()
    condition = " || ".join(f"pid == {tid}" for tid in tids)
    result = subprocess.run(
        ["perf", "stat", "-a", "-x", ";", "--no-big-num", "-e", "sched:sched_wakeup",
         "--filter", condition, "--", "sleep", str(seconds)],
        env={**env, "LC_ALL": "C"}, stderr=subprocess.PIPE, text=True, check=True,
    )
    if threads() != tids:
        raise RuntimeError("Cambiaron los hilos del daemon durante la medida. Repite la muestra.")
    counts = [line.split(";")[0] for line in result.stderr.splitlines() if ";sched:sched_wakeup;" in line]
    if len(counts) != 1 or not counts[0].isdigit():
        raise RuntimeError("perf no devolvió un contador de despertares válido.")
    count = int(counts[0])
    print(f"Daemon · {count} despertares en {seconds} s · {count / seconds:.3f}/s", flush=True)


def measure(root, bin_dir, app, rest=False):
    env = {key: value for key, value in os.environ.items() if not key.startswith("OMABOT_")}
    env.update(
        OMABOT_ENGINE="fake", OMABOT_SECRETS="memory", OMABOT_WELCOME="off",
        OMABOT_PR_SYNC_SECS="0", OMABOT_DATA_DIR=str(root / "data"),
        OMABOT_SOCKET=str(root / "d.sock"), OMABOT_APP_SOCKET=str(root / "a.sock"),
        TMPDIR=str(root),
    )
    for kind in ("CONFIG", "DATA", "CACHE", "STATE"):
        env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
    daemon = bin_dir / "omabotd"
    cli = bin_dir / "omabot"
    print(f"Tamaño del daemon (bytes) · {daemon.stat().st_size} · n=1", flush=True)
    if rest:
        # Conservar el intervalo normal de la forja. El perfil vacío no tiene PR ni rutinas.
        del env["OMABOT_PR_SYNC_SECS"]
        with process(daemon, env) as child:
            ready(child, env["OMABOT_SOCKET"], time.perf_counter_ns())
            time.sleep(10)
            wakeups(child, env)
            if app:
                with process(bin_dir / "omabot-desktop", env) as desktop:
                    input("Oculta la ventana en otro escritorio. Tras 10 s sin actividad, pulsa Intro: ")
                    idle("app oculta y descendientes", lambda: ",".join(members(desktop.pid)), env)
        return
    samples = []
    for _ in range(21):
        start = time.perf_counter_ns()
        with process(daemon, env) as child:
            samples.append(ready(child, env["OMABOT_SOCKET"], start))
    summary("Arranque del daemon (ms)", samples[1:])
    start = time.perf_counter_ns()
    with process(daemon, env) as child:
        ready(child, env["OMABOT_SOCKET"], start)
        report = root / "status.json"
        subprocess.run(["hyperfine", "--shell=none", "--warmup", "5", "--runs", "30",
                        "--export-json", report, f"{shlex.quote(str(cli))} status"],
                       check=True, env=env)
        seconds = json.loads(report.read_text())["results"][0]["times"]
        summary("omabot status (ms)", [sample * 1000 for sample in seconds])
        time.sleep(10)
        idle("daemon", lambda: str(child.pid), env)
        if app:
            with process(bin_dir / "omabot-desktop", env) as desktop:
                input("Pulsa Intro cuando el chat lleve 10 s quieto: ")
                idle("app y descendientes", lambda: ",".join(members(desktop.pid)), env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=Path("target/release"))
    parser.add_argument("--app", action="store_true", help="Mide también RSS y CPU de escritorio")
    parser.add_argument("--reposo", action="store_true", help="Mide despertares con perf y, con --app, la ventana oculta")
    args = parser.parse_args()
    root = Path(tempfile.mkdtemp(prefix="omabot-bench-", dir="/tmp"))
    stopped = True
    try:
        measure(root, args.bin_dir.resolve(), args.app, args.reposo)
    except GroupStillRunning:
        stopped = False
        print(f"Se conserva el temporal {root}: no se confirmó el cierre.", flush=True)
        raise
    finally:
        if stopped:
            shutil.rmtree(root)


if __name__ == "__main__":
    main()
