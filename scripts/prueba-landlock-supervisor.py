"""Supervisa una fase local de la prueba de Landlock (solo Linux)."""

import os
from pathlib import Path
import signal
import sys
import time


def other_members(leader):
    # /proc enumera líderes de proceso. Los hilos comparten su grupo.
    with os.scandir("/proc") as processes:
        for process in processes:
            if not process.name.isdecimal() or int(process.name) == leader:
                continue
            try:
                stat = (Path(process.path) / "stat").read_bytes()
            except (FileNotFoundError, ProcessLookupError):
                continue  # Este proceso ya no puede crear descendientes.
            # comm (entre paréntesis) puede contener espacios y paréntesis.
            _, end, fields = stat.rpartition(b")")
            if not end:
                raise ValueError("stat incompleto")
            if int(fields.split()[2]) == leader:  # estado, PPID, PGID
                return True
    return False


def supervise(command, stop, deadline_seconds, grace_seconds):
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    leader = os.posix_spawnp(
        command[0], command, os.environ, setsid=True,
        setsigdef=(signal.SIGINT, signal.SIGTERM),
    )
    deadline = None if deadline_seconds == 0 else time.monotonic() + deadline_seconds
    requested = 0
    stage = None
    until = None
    empty_samples = 0
    while True:
        try:
            # Nunca se recoge al líder aquí. Aunque salga antes de una señal,
            # su PID sigue reservando el número de la sesión y del grupo.
            exited = os.waitid(os.P_PID, leader, os.WEXITED | os.WNOHANG | os.WNOWAIT)
            now = time.monotonic()
            interrupted = stop.exists()
            if stage in (None, "descendants") and (
                interrupted or deadline is not None and now >= deadline
                or stage == "descendants" and now >= until
            ):
                if interrupted:
                    requested = 130
                elif deadline is not None and now >= deadline:
                    requested = 124
                else:
                    requested = 125
                try:
                    os.killpg(leader, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                stage, until = "term", now + grace_seconds
            if exited is not None:
                empty_samples = 0 if other_members(leader) else empty_samples + 1
                if empty_samples == 2:
                    # La recogida es la última operación que usa este número.
                    _, status = os.waitpid(leader, 0)
                    code = os.waitstatus_to_exitcode(status)
                    return requested or (code if code >= 0 else 128 - code)
                if empty_samples == 0 and stage is None:
                    stage, until = "descendants", now + grace_seconds
            if stage == "term" and now >= until:
                try:
                    os.killpg(leader, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                stage, until = "kill", now + grace_seconds
            elif stage == "kill" and now >= until:
                # Queda algún miembro o no se acreditó su salida. No damos
                # constancia ni recogemos expresamente al líder.
                return None
        except (OSError, ValueError, IndexError):
            return None
        time.sleep(0.05)


def self_test():
    from tempfile import TemporaryDirectory
    from unittest.mock import patch

    with TemporaryDirectory(prefix="omabottest-supervisor-") as directory:
        stop = Path(directory) / "stop"
        assert supervise([sys.executable, "-c", "raise SystemExit(101)"], stop, 0, 1) == 101

        # El líder ya salió, pero un descendiente sigue en el grupo e ignora TERM.
        # Verifica el orden completo sin depender de quién recoge al nieto.
        events = []
        scans = iter([True, True, True, False, False])

        def members(_):
            events.append("consulta")
            return next(scans)

        def send(_, sig):
            events.append(sig)

        def reap(pid, _):
            events.append("recoge")
            return pid, 0

        with (
            patch.object(os, "posix_spawnp", return_value=42),
            patch.object(os, "waitid", return_value=object()),
            patch.object(os, "waitpid", side_effect=reap),
            patch.object(os, "killpg", side_effect=send),
            patch.object(sys.modules[__name__], "other_members", side_effect=members),
            patch.object(time, "monotonic", side_effect=[0, 1, 2, 2.1, 2.2]),
            patch.object(time, "sleep"),
        ):
            assert supervise(["simulado"], stop, 0, 1) == 125
        assert events == [
            "consulta", signal.SIGTERM, "consulta", "consulta", signal.SIGKILL,
            "consulta", "consulta", "recoge",
        ], events

        child = [sys.executable, "-c", "import time; time.sleep(10)"]
        for deadline, expected in [(0.15, 124), (0, 130)]:
            if expected == 130:
                stop.touch()
            assert supervise(child, stop, deadline, 1) == expected
        with (
            patch.object(os, "posix_spawnp", return_value=42),
            patch.object(os, "waitid", side_effect=ChildProcessError),
            patch.object(os, "killpg") as signal_group,
        ):
            assert supervise(["simulado"], stop, 0, 1) is None
            signal_group.assert_not_called()
        if os.getuid() != 0 and hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"):
            self_test_signals(Path(directory))


def self_test_signals(root):
    """Interrumpe el guion real con un Cargo y un ejecutor sin trabajo real."""
    import subprocess

    bin_dir = root / "bin"
    bin_dir.mkdir()
    fake_cargo = bin_dir / "cargo"
    fake_cargo.write_text(
        f"#!{sys.executable}\n" + r"""import json, os, sys, time
from pathlib import Path
verb = sys.argv[1]
target = Path(sys.argv[sys.argv.index("--target-dir") + 1])
if os.environ["SIMULA_FASE"] == verb:
    Path(os.environ["SIMULA_LISTO"]).write_text(str(target.parent))
    time.sleep(8)
target.mkdir(exist_ok=True)
binary = target / verb
binary.write_text("#!/bin/sh\n"
    'printf "%s" "${PRUEBA_LANDLOCK_LANZADOR%/target/*}" >"$SIMULA_LISTO"\n'
    "exec sleep 8\n")
binary.chmod(0o700)
print(json.dumps({"reason": "compiler-artifact", "executable": str(binary),
                  "target": {"name": "omabotd" if verb == "build" else "omabot_engines"},
                  "profile": {"test": verb != "build"}}))
""",
        encoding="utf-8",
    )
    fake_cargo.chmod(0o700)
    rustup = bin_dir / "rustup"
    rustup.write_text(
        '#!/bin/sh\nif [ "$1" = toolchain ]; then\n'
        r"""    sed -n 's/^channel = "\([^"]*\)"$/\1/p' rust-toolchain.toml
else
    shift 2
    exec "$@"
fi
""",
        encoding="utf-8",
    )
    rustup.chmod(0o700)
    for phase in ("build", "runner"):
        for sig in (signal.SIGINT, signal.SIGTERM):
            ready = root / f"{phase}-{sig}"
            env = dict(os.environ, PATH=f"{bin_dir}:{os.environ['PATH']}",
                       SIMULA_FASE=phase, SIMULA_LISTO=str(ready))
            with subprocess.Popen(
                ["bash", "scripts/prueba-landlock.sh"], env=env,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                start_new_session=True,
            ) as script:
                # El descriptor acredita el proceso aunque salga entre el
                # aviso de listo y la señal. El ensayo no usa PID numéricos.
                with os.fdopen(os.pidfd_open(script.pid), "rb") as pidfd:
                    until = time.monotonic() + 5
                    while (not ready.exists() or not ready.stat().st_size) and time.monotonic() < until:
                        time.sleep(0.02)
                    assert ready.exists() and ready.stat().st_size, (phase, sig)
                    signal.pidfd_send_signal(pidfd.fileno(), sig)
                    try:
                        stdout, stderr = script.communicate(timeout=12)
                    except subprocess.TimeoutExpired as error:
                        raise AssertionError((phase, sig, error.stdout, error.stderr)) from error
                assert script.returncode == 2, (phase, sig, stdout, stderr)
                assert "prueba interrumpida" in stdout, (phase, sig, stdout)
                assert not Path(ready.read_text()).exists(), (phase, sig, stdout)

    # Los plazos abreviados solo existen en esta copia del self-test.
    fixture = root / "plazos"
    scripts = fixture / "scripts"
    scripts.mkdir(parents=True)
    script = Path("scripts/prueba-landlock.sh").read_text(encoding="utf-8")
    (scripts / "prueba-landlock.sh").write_text(
        script.replace("cargo_deadline=1800", "cargo_deadline=1")
        .replace("wait_margin=10", "wait_margin=1")
        .replace("/tmp/omabottest-cargo.", f"{fixture}/omabottest-cargo."),
        encoding="utf-8",
    )
    (fixture / "rust-toolchain.toml").write_bytes(Path("rust-toolchain.toml").read_bytes())
    supervisor = scripts / "prueba-landlock-supervisor.py"
    supervisor.write_bytes(Path(__file__).read_bytes())

    for phase in ("build", "test"):
        ready = root / f"plazo-{phase}"
        env = dict(os.environ, PATH=f"{bin_dir}:{os.environ['PATH']}",
                   SIMULA_FASE=phase, SIMULA_LISTO=str(ready))
        result = subprocess.run(
            ["bash", "scripts/prueba-landlock.sh"], cwd=fixture, env=env,
            capture_output=True, text=True, timeout=6,
        )
        assert result.returncode == 2, (phase, result)
        assert "se agotó el plazo de compilación de Cargo" in result.stdout, (phase, result)
        assert ready.is_file() and not Path(ready.read_text()).exists(), (phase, result)

    ready = root / "supervisor-sin-respuesta"
    done = root / "supervisor-fin"
    supervisor.write_text(
        "import os, sys, time\n"
        "from pathlib import Path\n"
        'Path(os.environ["SIMULA_LISTO"]).write_text(str(Path(sys.argv[1]).parent))\n'
        "time.sleep(8)\n"
        'Path(os.environ["SIMULA_FIN"]).touch()\n',
        encoding="utf-8",
    )
    env = dict(os.environ, PATH=f"{bin_dir}:{os.environ['PATH']}",
               SIMULA_LISTO=str(ready), SIMULA_FIN=str(done))
    result = subprocess.run(
        ["bash", "scripts/prueba-landlock.sh"], cwd=fixture, env=env,
        capture_output=True, text=True, timeout=8,
    )
    assert result.returncode == 1, result
    assert "se deja de esperar al supervisor" in result.stdout, result
    assert ready.is_file() and Path(ready.read_text()).is_dir(), result
    assert not done.exists(), result  # Bash salió antes que el supervisor.
    until = time.monotonic() + 5
    while not done.exists() and time.monotonic() < until:
        time.sleep(0.05)
    assert done.exists()  # No se envió ninguna señal al supervisor ficticio.


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
    else:
        stop_path, result_path, deadline, grace, *args = sys.argv[1:]
        status = supervise(args, Path(stop_path), float(deadline), float(grace))
        if status is None:
            sys.exit(1)
        # Bash exige tanto este registro como una salida normal del supervisor.
        with Path(result_path).open("x", encoding="ascii") as result:
            print(status, file=result)
