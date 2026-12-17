"""Protege un perfil nuevo o conservado durante la publicación."""

import json
import os
from pathlib import Path
import runpy
import signal
import socket as local_socket
import stat
import struct
import subprocess
import sys
import tempfile
import uuid


class DeadlineExceeded(Exception):
    pass


def deadline(_signum, _frame):
    raise DeadlineExceeded("Se agotó el plazo para comprobar el perfil.")


def count_turns(location, pid):
    with local_socket.socket(local_socket.AF_UNIX) as conn:
        conn.settimeout(3)
        conn.connect(location)
        peer, uid, _ = struct.unpack("3i", conn.getsockopt(
            local_socket.SOL_SOCKET, local_socket.SO_PEERCRED, struct.calcsize("3i")))
        if peer != pid or uid != os.geteuid():
            raise ValueError("respondió otro proceso")
        with conn.makefile("rwb") as stream:
            for ident, request in enumerate((
                {"type": "hello", "client": "omabot-install", "protocol_version": 1},
                {"type": "bot_states"},
            )):
                stream.write(json.dumps({"id": ident, "req": request}).encode() + b"\n")
                stream.flush()
                while True:
                    message = json.loads(stream.readline(1024 * 1024))
                    if message["kind"] == "reply" and message["id"] == ident:
                        reply = message["reply"]
                        if reply["type"] != request["type"]:
                            raise ValueError("respuesta inesperada")
                        break
    print(sum(bot["state"] in {"listening", "thinking", "working", "waiting_approval", "blocked", "patrolling"}
              for bot in reply["states"]))


if sys.argv[1:2] == ["turnos"]:
    try:
        count_turns(sys.argv[2], int(sys.argv[3]))
    except (OSError, ValueError, KeyError, TypeError):
        sys.exit("No se pudo consultar la actividad de los bots.")
    sys.exit(0)

root = Path(__file__).resolve().parents[2]
backup = runpy.run_path(str(root / "scripts/base-datos.py"))
mode, data, socket, daemon, expected_identity, rollback_schema = sys.argv[1:]
if mode != "proteger":
    sys.exit("Operación de instalación no reconocida.")
data = Path(data)
fds = []
ready = False


def profile():
    if not backup["sin_enlaces"](data, debe_existir=False).exists():
        return "nuevo", None, ()
    result = subprocess.run([daemon, "installation-profile", str(data)],
                            stdout=subprocess.PIPE, text=True, timeout=5)
    if result.returncode:
        raise backup["ErrorCopia"](
            "Ya existe un perfil que no se pudo acreditar; comprueba la ruta y conserva los datos."
        )
    identity, latest = result.stdout.split()
    files = []
    if os.path.lexists(data / "omabot.sqlite-journal"):
        raise backup["ErrorCopia"]("Hay un diario SQLite pendiente. Conserva los archivos y revisa la base antes de reinstalar.")
    for name in backup["FILES"]:
        path = data / name
        if backup["regular"](path):
            st = path.lstat()
            if st.st_uid != os.geteuid() or st.st_nlink != 1:
                raise backup["ErrorCopia"](f"No se acredita el fichero {name}; no se abrirá el perfil.")
            mtime, mtime_ns = divmod(st.st_mtime_ns, 10**9)
            ctime, ctime_ns = divmod(st.st_ctime_ns, 10**9)
            files.append((name, st.st_dev, st.st_ino, st.st_size, mtime, mtime_ns, ctime, ctime_ns))
    return identity, int(latest), tuple(files)


def prepare_database(latest, files):
    if not files:
        if rollback_schema:
            raise backup["ErrorCopia"]("No se puede confirmar el esquema anterior de la base.")
        return "", None
    names = [entry[0] for entry in files]
    if backup["FILES"][0] not in names:
        raise backup["ErrorCopia"]("Falta omabot.sqlite. Conserva los archivos y revisa la última copia.")
    sources = [data / name for name in backup["FILES"] if name in names]
    try:
        with tempfile.TemporaryDirectory(prefix="omabot-verificar-") as temp:
            version, _ = backup["crear_snapshot"](sources, Path(temp) / sources[0].name, Path(temp))
        if rollback_schema and version != int(rollback_schema):
            raise backup["ErrorCopia"]("El esquema de la base cambió. No se volverá a la versión anterior.")
        if version < latest and not rollback_schema:
            dest = data.with_name(f"{data.name}.copia-reinstalacion-{uuid.uuid4().hex}")
            backup["guardar"](data, dest)
            print(f"Copia verificada antes de migrar: {dest}", file=sys.stderr)
    except (backup["ErrorCopia"], OSError) as exc:
        raise backup["ErrorCopia"](
            f"No se pudo verificar o guardar la copia previa: {exc} "
            "Libera espacio o corrige el acceso y vuelve a instalar. No se arrancará el servicio."
        ) from exc
    if version > latest:
        raise backup["ErrorCopia"](
            f"La base es más nueva (v{version}) que esta versión de omaBOT (v{latest}). "
            "Instala una versión compatible o posterior."
        )
    return (dest if version < latest and not rollback_schema else "", version)


def verify_sockets():
    if any(os.path.lexists(socket + suffix) for suffix in ("", ".mcp")):
        raise backup["ErrorCopia"]("La ruta de un socket sigue ocupada; no se abrirá el perfil.")
    for suffix, fd in zip((".lock", ".mcp.lock"), fds[:2], strict=True):
        lock = backup["sin_enlaces"](Path(socket + suffix))
        if not os.path.samestat(lock.stat(), os.fstat(fd)):
            raise backup["ErrorCopia"]("El cerrojo del perfil cambió antes del arranque.")
    if len(fds) == 3 and not os.path.samestat(data.stat(), os.fstat(fds[2])):
        raise backup["ErrorCopia"]("La carpeta del perfil cambió durante la comprobación.")


def authorize_start(identity, files):
    # El daemon vuelve a comprobar esta firma con el mismo cerrojo antes de abrir
    # SQLite. Un daemon con otro socket no puede usar el perfil reservado.
    contents = identity + "\n" + "".join(" ".join(map(str, entry)) + "\n" for entry in files)
    name = ".omabot-install-check"
    try:
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     0o600, dir_fd=fds[2])
    except FileExistsError:
        # Si el programa autorizado no llegó a abrir el perfil, su autorización puede
        # seguir intacta: vale al volver al programa anterior y al repetir la instalación.
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fds[2])
        with os.fdopen(fd, "r", encoding="ascii") as receipt:
            meta = os.fstat(receipt.fileno())
            if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid()
                    or meta.st_nlink != 1 or stat.S_IMODE(meta.st_mode) != 0o600
                    or receipt.read(4096) != contents):
                raise backup["ErrorCopia"]("Cambió la autorización de arranque del perfil.")
        return
    with os.fdopen(fd, "w", encoding="ascii") as receipt:
        os.fchmod(receipt.fileno(), 0o600)
        receipt.write(contents)
        receipt.flush()
        os.fsync(receipt.fileno())
    os.fsync(fds[2])


def reserve_new_profile(identity):
    # Sin carpeta no hay inodo que bloquear ni recibo que comprobar: otra instancia
    # podría crear el perfil antes que el servicio. Se publica ya con marca y recibo.
    result = subprocess.run([daemon, "installation-profile", str(data), "--reservar", identity],
                            stdout=subprocess.DEVNULL, timeout=5)
    if result.returncode:
        raise backup["ErrorCopia"]("No se pudo reservar el perfil nuevo. No se arrancará el servicio.")


try:
    signal.signal(signal.SIGALRM, deadline)
    signal.alarm(110)
    fds = backup["bloqueo_y_comprobacion"](data, socket, admitir_ausente=True)
    verify_sockets()
    original = profile()
    if expected_identity and original[0] != expected_identity:
        raise backup["ErrorCopia"]("La carpeta de datos no coincide con la instalación anterior.")
    if original[0] != "nuevo" and len(fds) != 3:
        raise backup["ErrorCopia"]("Apareció un perfil sin cerrojo; no se abrirá.")
    migration_backup, schema = prepare_database(original[1], original[2])
    # El plazo de comprobación no puede soltar los cerrojos en mitad de una
    # publicación o reversión. Desde aquí manda el canal con el instalador.
    signal.alarm(0)
    print(f"listo {original[0]}", flush=True)
    print(f"{migration_backup}\0{schema if schema is not None else ''}\0", end="", flush=True)
    ready = True
    action, _, identity = sys.stdin.readline().removesuffix("\n").partition(" ")
    if action == "arrancar":
        signal.alarm(10)
        if not identity or original[0] not in ("nuevo", identity):
            raise backup["ErrorCopia"]("La identidad del servicio no coincide con la del perfil.")
        backup["comprobar_procesos"](data, admitir_ausente=True)
        verify_sockets()
        if profile() != original:
            raise backup["ErrorCopia"](
                "Ya existe un perfil distinto o ha cambiado la base durante la instalación. "
                "No se arrancará el servicio."
            )
        if original[0] == "nuevo":
            reserve_new_profile(identity)
        else:
            authorize_start(identity, original[2])
    elif action != "fin":
        sys.exit(1)
except (backup["ErrorCopia"], DeadlineExceeded, OSError, ValueError, subprocess.TimeoutExpired) as error:
    print(f"No se pudo proteger el perfil: {error}", file=sys.stderr)
    if not ready and not isinstance(error, DeadlineExceeded):
        print("rechazado", flush=True)
    sys.exit(1)
finally:
    for fd in fds:
        os.close(fd)
