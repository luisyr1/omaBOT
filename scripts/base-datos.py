#!/usr/bin/env python3
"""Guarda y recupera una base SQLite de omaBOT con el daemon detenido."""

from __future__ import annotations

import argparse
import ctypes
import datetime as dt
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sqlite3
import sys
import tempfile
import uuid
import warnings


FILES = ("omabot.sqlite", "omabot.sqlite-wal", "omabot.sqlite-shm")
SQLITE_SIDECARS = ("wal", "shm", "journal")
MANIFEST = "manifiesto.json"
PROC_ROOT = Path("/proc")


class ErrorCopia(Exception):
    def __init__(self, mensaje: str, *, sqlite_errorname: str | None = None):
        super().__init__(mensaje)
        self.sqlite_errorname = sqlite_errorname


def renombrar_nuevo(origen: Path, destino: Path):
    funcion = ctypes.CDLL(None, use_errno=True).renameat2
    funcion.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    funcion.restype = ctypes.c_int
    if funcion(-100, os.fsencode(origen), -100, os.fsencode(destino), 1) != 0:
        error = ctypes.get_errno()
        if error == 17:
            raise ErrorCopia("El destino ya existe; no se ha sobrescrito.")
        raise OSError(error, os.strerror(error), str(destino))


def punto_fallo(hook, paso):
    if hook:
        hook(paso)


def sin_enlaces(path: Path, *, debe_existir: bool = True) -> Path:
    path = Path(os.path.abspath(path))
    actual = Path(path.anchor)
    for parte in path.parts[1:]:
        actual /= parte
        try:
            info = actual.lstat()
        except FileNotFoundError:
            if debe_existir:
                raise ErrorCopia(f"No existe la ruta: {path}")
            continue
        if stat.S_ISLNK(info.st_mode):
            raise ErrorCopia(f"La ruta contiene un enlace simbólico: {actual}")
    return path


def socket_daemon(socket_override: str | None = None) -> Path:
    if socket_override:
        return Path(socket_override)
    forced = os.environ.get("OMABOT_SOCKET")
    if forced:
        return Path(forced)
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if runtime:
        return Path(runtime) / "omabot" / "omabotd.sock"
    user = os.environ.get("USER") or os.environ.get("USERNAME") or "user"
    return Path(tempfile.gettempdir()) / f"omabot-{user}" / "omabotd.sock"


def proceso_vivo(proc: Path) -> bool:
    try:
        info = proc.stat()
    except FileNotFoundError:
        return False
    except OSError as exc:
        raise ErrorCopia("No se pudo comprobar un proceso; no se ha hecho nada.") from exc
    if info.st_uid != os.geteuid():
        return False
    try:
        estado = (proc / "stat").read_text(encoding="ascii").split(") ", 1)[1][0]
        return estado != "Z"
    except FileNotFoundError:
        return proc.exists()
    except OSError:
        return True


def inodos_datos(datos: Path) -> set[tuple[int, int]]:
    resultado = set()

    def fallo(error):
        raise ErrorCopia("No se pudo revisar la carpeta de datos; no se ha hecho nada.") from error

    for raiz, dirs, files in os.walk(datos, followlinks=False, onerror=fallo):
        dirs[:] = [nombre for nombre in dirs if not (Path(raiz) / nombre).is_symlink()]
        for nombre in [".", *dirs, *files]:
            path = Path(raiz) if nombre == "." else Path(raiz) / nombre
            try:
                info = path.stat(follow_symlinks=False)
            except OSError as exc:
                raise ErrorCopia("No se pudo revisar la carpeta de datos; no se ha hecho nada.") from exc
            if not stat.S_ISLNK(info.st_mode):
                resultado.add((info.st_dev, info.st_ino))
    return resultado


def identificar_proceso(proc: Path) -> str:
    nombres = []
    for nombre in ("comm", "cmdline", "exe"):
        try:
            if nombre == "comm":
                valor = (proc / nombre).read_bytes().decode("utf-8", "replace").strip()
                if valor:
                    nombres.append(Path(valor).name)
            elif nombre == "cmdline":
                argumentos = (proc / nombre).read_bytes().split(b"\0")
                if argumentos and argumentos[0]:
                    nombres.append(Path(os.fsdecode(argumentos[0])).name)
            else:
                ejecutable = os.readlink(proc / nombre).removesuffix(" (deleted)")
                if ejecutable:
                    nombres.append(Path(ejecutable).name)
        except FileNotFoundError:
            if not proceso_vivo(proc):
                return "desaparecido"
        except OSError:
            continue
    if "omabotd" in nombres:
        return "omabotd"
    if nombres:
        return "ajeno"
    if not proceso_vivo(proc):
        return "desaparecido"
    return "ilegible"


def comprobar_descriptores(proc: Path, raiz_datos: str, inodos: set[tuple[int, int]]):
    try:
        descriptores = os.scandir(proc / "fd")
    except FileNotFoundError:
        if not proceso_vivo(proc):
            return False
        return True
    except PermissionError:
        if not proceso_vivo(proc):
            return False
        return True
    except OSError as exc:
        if not proceso_vivo(proc):
            return False
        raise ErrorCopia("No se pudieron comprobar los ficheros abiertos de un proceso; no se ha hecho nada.") from exc
    inaccesible = False
    with descriptores:
        for descriptor in descriptores:
            try:
                objetivo = os.readlink(descriptor.path).removesuffix(" (deleted)")
                info = os.stat(descriptor.path)
            except FileNotFoundError:
                # El descriptor puede cerrarse mientras se recorre /proc.
                continue
            except PermissionError:
                if not proceso_vivo(proc):
                    return inaccesible
                inaccesible = True
                continue
            except OSError as exc:
                if not proceso_vivo(proc):
                    return inaccesible
                raise ErrorCopia("No se pudo comprobar un descriptor de un proceso vivo; no se ha hecho nada.") from exc
            dentro = objetivo == raiz_datos or objetivo.startswith(raiz_datos + os.sep)
            if dentro or (info.st_dev, info.st_ino) in inodos:
                raise ErrorCopia("Hay un proceso de tu usuario con ficheros de la carpeta de datos abiertos; deténlo y vuelve a intentarlo.")
    return inaccesible


def es_de_otra_cuenta(proc: Path) -> bool:
    """El proceso es de otra persona del equipo, ni de esta cuenta ni de root.

    Se mira `Uid:` y no el dueño de /proc/PID, que es root en los procesos protegidos. El
    nombre lo elige el proceso: solo vale una fila `Uid:` única, separada por saltos de línea
    del núcleo y con sus cuatro números. Ante cualquier duda, que no.
    """
    try:
        filas = [f for f in (proc / "status").read_bytes().split(b"\n") if f.startswith(b"Uid:")]
    except OSError:
        return False
    if len(filas) != 1:
        return False
    fila = re.fullmatch(rb"Uid:\t(\d{1,10})\t(\d{1,10})\t(\d{1,10})\t(\d{1,10})", filas[0])
    return fila is not None and not {int(uid) for uid in fila.groups()} & {0, os.geteuid()}


def datos_aislados(datos: Path) -> bool:
    """Ninguna otra cuenta, salvo root, puede tener abierto lo que hay en `datos`.

    La carpeta es privada (con ACL, la máscara también es la del grupo) y todo lo que contiene
    es de esta cuenta y no tiene otro nombre fuera de ella. Sin carpeta no hay nada que abrir.
    """
    try:
        info = datos.lstat()
    except FileNotFoundError:
        return True
    except OSError:
        return False
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        return False
    def fallo(error):
        raise error

    vistos: dict[tuple[int, int], list[int]] = {}
    directorios: set[tuple[int, int]] = set()
    try:
        # Un montaje puede exponer ficheros o carpetas por otra ruta sin añadir
        # enlaces físicos. No se puede acreditar el aislamiento de su origen.
        raiz_datos = os.path.realpath(datos)
        for linea in Path("/proc/self/mountinfo").read_bytes().splitlines():
            campos = linea.split()
            if len(campos) < 10 or b"-" not in campos:
                return False
            punto = os.fsdecode(re.sub(rb"\\([0-7]{3})", lambda m: bytes([int(m[1], 8)]), campos[4]))
            if punto == raiz_datos or punto.startswith(raiz_datos + os.sep):
                return False
        for raiz, carpetas, ficheros in os.walk(datos, followlinks=False, onerror=fallo):
            directorio = os.stat(raiz, follow_symlinks=False)
            identidad = (directorio.st_dev, directorio.st_ino)
            if identidad in directorios:
                carpetas[:] = []
                continue
            directorios.add(identidad)
            for nombre in (*carpetas, *ficheros):
                info = os.lstat(os.path.join(raiz, nombre))
                if info.st_uid != os.geteuid():
                    return False
                if stat.S_ISREG(info.st_mode) and info.st_nlink > 1:
                    vistos.setdefault((info.st_dev, info.st_ino), [info.st_nlink, 0])[1] += 1
    except (OSError, ValueError):
        return False
    # Los enlaces entre ficheros de aquí dentro (los hace git) no sacan nada fuera.
    return all(nombres == dentro for nombres, dentro in vistos.values())


def usa_otros_datos(proc: Path, raiz_datos: str) -> bool:
    """El entorno del daemon lleva a otra carpeta de datos, ni dentro ni alrededor de esta.

    Con argumentos podría elegir un perfil, y sin entorno no se sabe cuál usa: ante cualquier
    duda se responde que no. El puente de herramientas de un bot (`omabotd mcp`) y el
    ayudante que identifica clientes (`omabotd peer-image`) no abren los datos: hablan con
    su daemon.
    """
    try:
        argumentos = [a for a in (proc / "cmdline").read_bytes().split(b"\0") if a]
        if argumentos[1:2] in ([b"mcp"], [b"peer-image"]):
            return True
        entorno = {}
        for par in (proc / "environ").read_bytes().split(b"\0"):
            nombre, igual, valor = par.partition(b"=")
            if igual:
                # Si una variable se repite, vale la primera, como para el daemon.
                entorno.setdefault(nombre, valor)
        declarada = os.fsdecode(entorno.get(b"OMABOT_DATA_DIR", b""))
        if not declarada:
            # La predeterminada, con las mismas reglas que el daemon.
            base = os.fsdecode(entorno.get(b"XDG_DATA_HOME", b""))
            casa = os.fsdecode(entorno.get(b"HOME", b""))
            if not os.path.isabs(base) and os.path.isabs(casa):
                base = os.path.join(casa, ".local", "share")
            declarada = os.path.join(base, "omabot") if base else ""
        if len(argumentos) != 1 or entorno.get(b"OMABOT_PROFILE") or not os.path.isabs(declarada):
            return False
        otra = Path(declarada).resolve(strict=True)
    except (OSError, ValueError, RuntimeError):
        return False
    propia = Path(raiz_datos)
    return otra.is_dir() and otra != propia and otra not in propia.parents and propia not in otra.parents


def comprobar_procesos(datos: Path, *, admitir_ausente=False):
    datos = sin_enlaces(datos, debe_existir=not admitir_ausente)
    if datos.exists() and datos.stat().st_uid != os.geteuid():
        raise ErrorCopia("La carpeta de datos debe pertenecer a tu usuario.")
    inodos = inodos_datos(datos) if datos.exists() else set()
    raiz_datos = str(datos.resolve())
    try:
        procesos = [p for p in os.scandir(PROC_ROOT) if p.name.isdigit()]
        for proceso in procesos:
            if proceso.name == str(os.getpid()):
                continue
            proc = Path(proceso.path)
            estado = identificar_proceso(proc)
            if estado == "desaparecido":
                continue
            if estado == "omabotd":
                # Otra instancia con sus propios datos no estorba, pero tiene que quedar probado.
                if es_de_otra_cuenta(proc) and datos_aislados(datos):
                    # Sus descriptores no suelen poder leerse; si se puede, se miran igual.
                    comprobar_descriptores(proc, raiz_datos, inodos)
                    continue
                if usa_otros_datos(proc, raiz_datos) and not comprobar_descriptores(proc, raiz_datos, inodos):
                    continue
                raise ErrorCopia("Hay un omabotd de tu usuario en marcha; deténlo y vuelve a intentarlo.")
            if estado == "ilegible":
                raise ErrorCopia("No se pudo identificar un proceso de tu usuario en /proc; no se ha hecho nada.")
            # Un proceso ajeno identificado puede tener descriptores no legibles por /proc;
            # sus descriptores legibles se contrastan por identidad y SQLite comprueba bloqueos al consolidar.
            comprobar_descriptores(proc, raiz_datos, inodos)
    except OSError as exc:
        raise ErrorCopia("No se pudo revisar /proc; no se ha hecho nada.") from exc


def bloqueo_y_comprobacion(datos: Path, socket_override: str | None = None, *, admitir_ausente=False):
    if not sys.platform.startswith("linux") or not (PROC_ROOT / "self/fd").is_dir():
        raise ErrorCopia("No se puede comprobar en /proc si omaBOT está parado; no se ha hecho nada.")
    datos = sin_enlaces(datos, debe_existir=not admitir_ausente)
    socket = socket_daemon(socket_override)
    rutas = (Path(f"{socket}.lock"), Path(f"{socket}.mcp.lock"))
    descriptores = []
    try:
        for ruta in rutas:
            sin_enlaces(ruta.parent)
            ruta = sin_enlaces(ruta, debe_existir=False)
            fd = os.open(ruta, os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0), 0o600)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as exc:
                os.close(fd)
                raise ErrorCopia("omaBOT parece estar en marcha (cerrojo ocupado); deténlo y vuelve a intentarlo.") from exc
            descriptores.append(fd)
        if datos.exists():
            fd = os.open(datos, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            descriptores.append(fd)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as exc:
                raise ErrorCopia("Hay otro proceso usando el perfil; detén omaBOT y vuelve a intentarlo.") from exc
        comprobar_procesos(datos, admitir_ausente=admitir_ausente)
        return descriptores
    except BaseException:
        for fd in descriptores:
            os.close(fd)
        raise


def regular(path: Path) -> bool:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    if not stat.S_ISREG(info.st_mode):
        raise ErrorCopia(f"No es un fichero normal: {path.name}")
    return True


def digest(path: Path) -> tuple[int, str]:
    h = hashlib.sha256()
    size = 0
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags)
    with os.fdopen(fd, "rb") as stream:
        for bloque in iter(lambda: stream.read(1024 * 1024), b""):
            size += len(bloque)
            h.update(bloque)
    return size, h.hexdigest()


def firma_fichero(path: Path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode):
        raise ErrorCopia(f"La ruta cambió o no es un fichero normal: {path.name}")
    huella = digest(path)
    despues = path.lstat()
    identidad = (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns, info.st_ctime_ns)
    identidad_despues = (despues.st_dev, despues.st_ino, despues.st_mode, despues.st_size, despues.st_mtime_ns, despues.st_ctime_ns)
    if identidad != identidad_despues or huella[0] != info.st_size:
        raise ErrorCopia("Un fichero cambió mientras se comprobaba; no se ha hecho nada.")
    return (*identidad, huella[1])


def check_rollback_journal(datos: Path):
    if os.path.lexists(datos / "omabot.sqlite-journal"):
        raise ErrorCopia("Hay un diario SQLite pendiente. Conserva los archivos y revisa la base antes de continuar.")


def firma_conjunto_actual(datos: Path):
    check_rollback_journal(datos)
    info = datos.stat()
    return ((info.st_dev, info.st_ino), tuple(
        (name, firma_fichero(datos / name) if regular(datos / name) else None)
        for name in FILES
    ))


def firma_base_consolidada(db: Path):
    auxiliares = [Path(f"{db}-{suffix}") for suffix in SQLITE_SIDECARS]
    if any(os.path.lexists(path) for path in auxiliares):
        raise ErrorCopia("Apareció un auxiliar SQLite tras consolidar; no se ha reemplazado la base.")
    return firma_fichero(db)


def firma_copia(copia: Path):
    info = copia.lstat()
    identidad = (info.st_dev, info.st_ino, info.st_mode)
    if stat.S_ISDIR(info.st_mode):
        nombres = tuple(sorted(p.name for p in copia.iterdir()))
        contenido = tuple((name, firma_fichero(copia / name)) for name in nombres)
        return ("directorio", identidad, nombres, contenido)
    if stat.S_ISREG(info.st_mode):
        principal = firma_fichero(copia)
        auxiliares = tuple((f"{copia.name}-{suffix}",
                            firma_fichero(Path(f"{copia}-{suffix}")) if os.path.lexists(Path(f"{copia}-{suffix}")) else None)
                           for suffix in SQLITE_SIDECARS)
        return ("fichero", identidad, principal, auxiliares)
    raise ErrorCopia("La copia cambió o no es una ruta normal.")


def sqlite_info(db: Path) -> tuple[int, str]:
    uri = db.resolve().as_uri() + "?mode=ro"
    conn = None
    try:
        conn = sqlite3.connect(uri, uri=True, timeout=1)
        version = int(conn.execute("PRAGMA user_version").fetchone()[0])
        result = conn.execute("PRAGMA integrity_check").fetchone()[0]
    except sqlite3.Error as exc:
        raise ErrorCopia("La base no se puede verificar como SQLite.",
                         sqlite_errorname=getattr(exc, "sqlite_errorname", None)) from exc
    finally:
        if conn is not None:
            conn.close()
    return version, result


def version_esquema(migrations_dir: Path | None = None) -> int | None:
    migrations_dir = migrations_dir or Path(__file__).resolve().parent.parent / "crates/omabot-store/migrations"
    if not migrations_dir.is_dir():
        warnings.warn(
            f"No se encuentra {migrations_dir}; no se comprobará la versión máxima del esquema.",
            RuntimeWarning,
            stacklevel=2,
        )
        return None
    versiones = (
        int(match.group(1))
        for path in migrations_dir.iterdir()
        if (match := re.fullmatch(r"([0-9]{4})_.+\.sql", path.name)) and path.is_file()
    )
    return max(versiones, default=0)


def validar_esquema(db: Path, version: int, *, esperada: int | None = None,
                    migrations_dir: Path | None = None):
    maximo = version_esquema(migrations_dir)
    if maximo is not None and version > maximo:
        raise ErrorCopia(f"La copia usa el esquema {version}, más nuevo que el soportado ({maximo}).")
    if esperada is not None and version != esperada:
        raise ErrorCopia(f"La copia automática indica versión {esperada}, pero su user_version es {version}.")
    try:
        with sqlite3.connect(db.resolve().as_uri() + "?mode=ro", uri=True, timeout=1) as conn:
            existe = conn.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='messages'").fetchone()
    except sqlite3.Error as exc:
        raise ErrorCopia("La copia no se puede leer como SQLite.") from exc
    if not existe:
        raise ErrorCopia("La copia no contiene la tabla messages; no es una base de omaBOT válida.")


def validar_directorio_privado(path: Path):
    info = path.lstat()
    if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid()
            or stat.S_IMODE(info.st_mode) != 0o700):
        raise ErrorCopia(f"La carpeta {path.name} de la copia automática debe pertenecer a tu usuario y tener permisos 0700.")


def validar_integridad(db: Path, sidecars: list[Path], parent: Path) -> int:
    with tempfile.TemporaryDirectory(prefix=".verificar-", dir=parent) as temp:
        copia = Path(temp)
        for source in [db, *sidecars]:
            copiar_fichero(source, copia / source.name, None, "verificar")
        version, resultado = sqlite_info(copia / db.name)
        if resultado != "ok":
            raise ErrorCopia("La copia está dañada: falló la comprobación de integridad.")
    return version


def crear_snapshot(sources: list[Path], destino: Path, parent: Path, hook=None, prefijo="snapshot", expected=None) -> tuple[int, str]:
    with tempfile.TemporaryDirectory(prefix=".fuente-privada-", dir=parent) as temp:
        fuente = Path(temp)
        for source in sources:
            copiar_fichero(source, fuente / source.name, hook, f"{prefijo}:copiar:{source.name}")
        if expected is not None:
            for name, fingerprint in expected.items():
                if digest(fuente / name) != fingerprint:
                    raise ErrorCopia("La copia cambió mientras se preparaba; no se ha cambiado la base.")
        src = dst = None
        try:
            # La copia automática se llama pre-migracion-N.db. Abre el fichero
            # principal que se copió, sin crear una base vacía si falta (#742).
            source_db = fuente / sources[0].name
            src = sqlite3.connect(source_db.absolute().as_uri() + "?mode=ro", uri=True, timeout=1)
            dst = sqlite3.connect(destino, timeout=1)
            src.backup(dst)
            cursor = dst.execute("PRAGMA journal_mode=DELETE")
            cursor.fetchone()
            cursor.close()
        except sqlite3.Error as exc:
            raise ErrorCopia("No se pudo consolidar la copia SQLite.",
                             sqlite_errorname=getattr(exc, "sqlite_errorname", None)) from exc
        finally:
            if dst is not None:
                dst.close()
            if src is not None:
                src.close()
    os.chmod(destino, 0o600)
    fd = os.open(destino, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    version, integrity = sqlite_info(destino)
    if integrity != "ok":
        raise ErrorCopia("La comprobación de integridad de la base ha fallado.")
    return version, digest(destino)[1]


def sincronizar_directorio(path: Path):
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def espacio(path: Path, requerido: int):
    try:
        libre = shutil.disk_usage(path).free
    except OSError as exc:
        raise ErrorCopia("No se pudo comprobar el espacio libre.") from exc
    if libre < requerido:
        raise ErrorCopia("No hay espacio libre suficiente para completar la operación.")


def copiar_fichero(origen: Path, destino: Path, hook, paso: str):
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(origen, flags)
    out_flags = os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0)
    out_fd = os.open(destino, out_flags, 0o600)
    with os.fdopen(fd, "rb") as entrada, os.fdopen(out_fd, "wb") as salida:
        while bloque := entrada.read(1024 * 1024):
            salida.write(bloque)
        salida.flush()
        os.fsync(salida.fileno())
    punto_fallo(hook, paso)


def guardar(datos: Path, destino: Path, hook=None, before_publish=None) -> Path:
    datos = sin_enlaces(datos)
    destino = sin_enlaces(destino, debe_existir=False)
    if not datos.is_dir():
        raise ErrorCopia("La ruta de datos no es una carpeta.")
    if os.path.lexists(destino):
        raise ErrorCopia("El destino ya existe; no se ha sobrescrito.")
    if destino.resolve().is_relative_to(datos.resolve()):
        raise ErrorCopia("El destino debe quedar fuera de la carpeta de datos; usa una carpeta externa que no borres al limpiar data/.")
    padre = destino.parent
    if not padre.is_dir():
        raise ErrorCopia("La carpeta del destino debe existir.")
    origenes = fuentes_actuales(datos)
    if not origenes:
        raise ErrorCopia("No se encontró omabot.sqlite en la ruta de datos.")
    total = sum(p.stat().st_size for p in origenes)
    espacio(padre, total * 2)
    nombre_tmp = padre / f".{destino.name}.provisional-{uuid.uuid4().hex}"
    nombre_tmp.mkdir(mode=0o700)
    try:
        os.chmod(nombre_tmp, 0o700)
        punto_fallo(hook, "guardar:provisional")
        version, sha = crear_snapshot(origenes, nombre_tmp / FILES[0], padre, hook, "guardar")
        size = (nombre_tmp / FILES[0]).stat().st_size
        punto_fallo(hook, "guardar:verificado")
        manifiesto = {
            "formato": 1,
            "fecha_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
            "version_base": version,
            "ficheros": {FILES[0]: {"bytes": size, "sha256": sha}},
        }
        ruta_manifest = nombre_tmp / MANIFEST
        fd = os.open(ruta_manifest, os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(manifiesto, f, ensure_ascii=False, sort_keys=True, indent=2)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        os.chmod(ruta_manifest, 0o600)
        punto_fallo(hook, "guardar:manifiesto")
        sincronizar_directorio(nombre_tmp)
        punto_fallo(hook, "guardar:publicar")
        if before_publish:
            before_publish()
        check_rollback_journal(datos)
        renombrar_nuevo(nombre_tmp, destino)
        sincronizar_directorio(padre)
        return destino
    except BaseException:
        if nombre_tmp.exists():
            shutil.rmtree(nombre_tmp)
        raise


def validar_copia(copia: Path, datos: Path, automatica: bool, temp_parent: Path | None = None):
    temp_parent = temp_parent or Path(tempfile.gettempdir())
    copia = sin_enlaces(copia)
    if copia.is_file():
        backup_root = (datos / "backups").resolve()
        parent = copia.parent.resolve()
        en_reintento = parent.parent == backup_root and re.fullmatch(r"reintento-[1-3]", parent.name)
        diaria = parent.parent == backup_root and parent.name == "diarias"
        # El número final de ambos nombres es la versión del esquema.
        patron = r"diaria-[0-9]{6,}-[0-9]{4}-[0-9]{2}-[0-9]{2}-v([0-9]+)\.db" if diaria else r"pre-migracion-([0-9]+)\.db"
        nombre = re.fullmatch(patron, copia.name)
        if not automatica or (parent != backup_root and not en_reintento and not diaria) or not nombre:
            raise ErrorCopia("La copia automática requiere --automatica y un pre-migracion-N.db de backups o reintento-N, o una diaria-*.db de backups/diarias.")
        validar_directorio_privado(backup_root)
        if en_reintento or diaria:
            validar_directorio_privado(parent)
        if not regular(copia):
            raise ErrorCopia("La copia no está completa.")
        if any(os.path.lexists(Path(f"{copia}-{suffix}")) for suffix in SQLITE_SIDECARS):
            raise ErrorCopia("La copia automática tiene auxiliares; no se ha recuperado.")
        if not copia.stat().st_size:
            raise ErrorCopia("La copia automática está vacía. Elige otra copia antes de continuar.")
        version = validar_integridad(copia, [], temp_parent)
        validar_esquema(copia, version, esperada=int(nombre.group(1)))
        return [copia], version, dt.datetime.fromtimestamp(copia.stat().st_mtime, dt.timezone.utc).isoformat()
    if automatica:
        raise ErrorCopia("--automatica solo sirve para un fichero pre-migracion-*.db o diaria-*.db.")
    if not copia.is_dir() or stat.S_IMODE(copia.stat().st_mode) != 0o700:
        raise ErrorCopia("La copia debe ser una carpeta privada (permisos 0700).")
    manifest_path = copia / MANIFEST
    if not regular(manifest_path):
        raise ErrorCopia("La copia no tiene un manifiesto válido.")
    try:
        fd = os.open(manifest_path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
        with os.fdopen(fd, "r", encoding="utf-8") as f:
            manifiesto = json.load(f)
        files = manifiesto["ficheros"]
        if (manifiesto["formato"] != 1 or not isinstance(files, dict)
                or set(files) - set(FILES) or FILES[0] not in files
                or any(not isinstance(files[name], dict)
                       or not isinstance(files[name].get("bytes"), int)
                       or not isinstance(files[name].get("sha256"), str)
                       or len(files[name]["sha256"]) != 64 for name in files)):
            raise ValueError
    except (ValueError, KeyError, TypeError, json.JSONDecodeError) as exc:
        raise ErrorCopia("El manifiesto de la copia está alterado o incompleto.") from exc
    expected_names = set(files) | {MANIFEST}
    if {p.name for p in copia.iterdir()} != expected_names:
        raise ErrorCopia("La copia está incompleta o contiene ficheros auxiliares inesperados.")
    paths = [copia / name for name in FILES if name in files]
    for path in paths:
        name = path.name
        if (not regular(path) or stat.S_IMODE(path.stat().st_mode) != 0o600
                or digest(path) != (files[name].get("bytes"), files[name].get("sha256"))):
            raise ErrorCopia("La copia no coincide con su manifiesto.")
    if stat.S_IMODE(manifest_path.stat().st_mode) != 0o600:
        raise ErrorCopia("El manifiesto de la copia no tiene permisos 0600.")
    version = validar_integridad(paths[0], paths[1:], temp_parent)
    if version != manifiesto.get("version_base"):
        raise ErrorCopia("La versión de la base no coincide con el manifiesto.")
    return paths, version, manifiesto.get("fecha_utc", "fecha desconocida")


def fuentes_actuales(datos: Path) -> list[Path]:
    check_rollback_journal(datos)
    sources = [datos / n for n in FILES if regular(datos / n)]
    if sources and sources[0].name != FILES[0]:
        raise ErrorCopia("Falta omabot.sqlite. Conserva los auxiliares y revisa la carpeta de datos.")
    return sources


def restos_recuperacion(datos: Path) -> list[Path]:
    restos = list(datos.glob(".recuperacion-*"))
    backups = datos / "backups"
    if backups.is_dir():
        restos.extend(backups.glob(".pre-recuperacion-*.provisional"))
    return sorted(restos)


def publicar_respaldo_actual(datos: Path, sources: list[Path], hook=None) -> Path:
    backups = datos / "backups"
    if os.path.lexists(backups) and (backups.is_symlink() or not backups.is_dir()):
        raise ErrorCopia("La carpeta backups no es segura.")
    backups.mkdir(mode=0o700, exist_ok=True)
    sincronizar_directorio(datos)
    destino = backups / f"pre-recuperacion-{dt.datetime.now().strftime('%Y%m%d-%H%M%S')}-{uuid.uuid4().hex[:8]}"
    provisional = backups / f".{destino.name}.provisional"
    provisional.mkdir(mode=0o700)
    publicado = False
    try:
        for source in sources:
            copiar_fichero(source, provisional / source.name, hook, f"respaldo-actual:{source.name}")
        version, _ = crear_snapshot([provisional / p.name for p in sources], provisional / ".verificacion.sqlite", provisional, hook, "respaldo-actual")
        (provisional / ".verificacion.sqlite").unlink()
        files = {}
        for source in sources:
            size, sha = digest(provisional / source.name)
            files[source.name] = {"bytes": size, "sha256": sha}
        manifest = {
            "formato": 1,
            "fecha_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
            "version_base": version,
            "ficheros": files,
        }
        fd = os.open(provisional / MANIFEST, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(manifest, f, ensure_ascii=False, sort_keys=True, indent=2)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        sincronizar_directorio(provisional)
        punto_fallo(hook, "recuperar:respaldo-preparado")
        renombrar_nuevo(provisional, destino)
        publicado = True
        sincronizar_directorio(backups)
        return destino
    except BaseException as exc:
        if provisional.exists():
            shutil.rmtree(provisional)
        if publicado:
            raise ErrorCopia(f"El respaldo de la base actual está publicado en {destino}, pero no se pudo completar su sincronización.") from exc
        raise


def consolidar_actual(db: Path, hook=None):
    conn = None
    try:
        conn = sqlite3.connect(db.as_uri() + "?mode=rw", uri=True, timeout=1)
        conn.execute("PRAGMA busy_timeout=0")
        conn.execute("BEGIN EXCLUSIVE")
        conn.execute("SELECT 1 FROM sqlite_master LIMIT 1").fetchone()
        conn.commit()
        resultado = conn.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
        if resultado and resultado[0] != 0:
            raise ErrorCopia("SQLite no pudo vaciar el WAL; la base anterior se conserva y ya está apartada.")
        if resultado and resultado[1] >= 0 and resultado[2] != resultado[1]:
            raise ErrorCopia("Quedaron escrituras sin consolidar en el WAL; la base anterior se conserva y ya está apartada.")
        punto_fallo(hook, "recuperar:wal-consolidado")
    except sqlite3.Error as exc:
        raise ErrorCopia("No se pudo consolidar la base actual; su copia está en el respaldo indicado.") from exc
    finally:
        if conn is not None:
            conn.close()
    wal = Path(f"{db}-wal")
    if wal.exists() and wal.stat().st_size > 32:
        raise ErrorCopia("Quedó contenido en el WAL; la base anterior se conserva y ya está apartada.")
    if wal.exists():
        wal.unlink()
    punto_fallo(hook, "recuperar:wal-retirado")
    shm = Path(f"{db}-shm")
    if shm.exists():
        shm.unlink()
    punto_fallo(hook, "recuperar:shm-retirado")
    fd = os.open(db, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    sincronizar_directorio(db.parent)
    punto_fallo(hook, "recuperar:actual-consolidada")


def recuperar(datos: Path, copia: Path, automatica=False, hook=None, confirmacion=None,
              process_check=comprobar_procesos):
    datos = sin_enlaces(datos)
    if not datos.is_dir():
        raise ErrorCopia("La ruta de datos no es una carpeta.")
    if datos.stat().st_uid != os.geteuid():
        raise ErrorCopia("La carpeta de datos debe pertenecer a tu usuario.")
    copia = sin_enlaces(copia)
    current = fuentes_actuales(datos)
    firma_actual_plan = firma_conjunto_actual(datos)
    firma_copia_plan = firma_copia(copia)
    if copia.is_file():
        candidatos = [copia]
    elif copia.is_dir():
        candidatos = [copia / name for name in FILES if regular(copia / name)]
    else:
        raise ErrorCopia("No existe la copia indicada.")
    total_copia = sum(path.stat().st_size for path in candidatos)
    total_actual = sum(path.stat().st_size for path in current)
    espacio(datos, 2 * total_copia + 3 * total_actual + 4096)
    temporal_sistema = sin_enlaces(Path(tempfile.gettempdir()))
    espacio(temporal_sistema, total_copia * 2 + 4096)
    sources, version_in, fecha_in = validar_copia(copia, datos, automatica, temporal_sistema)
    db = datos / FILES[0]
    version_actual = "no existe"
    fecha_actual = "no existe"
    if current:
        try:
            with tempfile.TemporaryDirectory(prefix=".previsualizar-") as temp:
                version_actual, _ = crear_snapshot(current, Path(temp) / FILES[0], Path(temp), prefijo="previsualizar-actual")
        except ErrorCopia as exc:
            detalle = str(exc)
            sqlite_danada = exc.sqlite_errorname in {"SQLITE_CORRUPT", "SQLITE_NOTADB", "SQLITE_FORMAT"}
            lectura_ilegible = detalle == "La base no se puede verificar como SQLite." and exc.sqlite_errorname is None
            if (sqlite_danada or lectura_ilegible
                    or "comprobación de integridad" in detalle):
                raise ErrorCopia(
                    f"La base activa está dañada o no se puede leer: {detalle} "
                    "Detén omaBOT y, antes de recuperar, mueve juntos omabot.sqlite y sus auxiliares "
                    "omabot.sqlite-wal, omabot.sqlite-shm y omabot.sqlite-journal a otra carpeta de respaldo; "
                    "no los borres."
                ) from exc
            codigo = f" (SQLite: {exc.sqlite_errorname})" if exc.sqlite_errorname else ""
            raise ErrorCopia(f"No se pudo crear o verificar el snapshot de la base activa: {detalle}{codigo}") from exc
        except OSError as exc:
            causa = exc.strerror or str(exc)
            raise ErrorCopia(f"No se pudo crear el snapshot de la base activa: {causa}") from exc
        fecha_actual = dt.datetime.fromtimestamp(max(p.stat().st_mtime for p in current), dt.timezone.utc).isoformat()
    if firma_actual_plan != firma_conjunto_actual(datos) or firma_copia_plan != firma_copia(copia):
        raise ErrorCopia("La base o la copia cambió mientras se preparaba el plan; no se ha cambiado nada.")
    print(f"Se apartará: versión {version_actual}, fecha {fecha_actual}.")
    print(f"Se pondrá: versión {version_in}, fecha {fecha_in}.")
    if confirmacion is None:
        if not sys.stdin.isatty() or not sys.stdout.isatty():
            raise ErrorCopia("Hace falta una terminal para confirmar; no se ha cambiado nada.")
        confirmacion = input("Escribe sí para continuar: ")
    if confirmacion != "sí":
        raise ErrorCopia("Sin confirmación, no se ha cambiado nada.")
    punto_fallo(hook, "recuperar:confirmada")

    # Se fijan ambos conjuntos antes del sí y se aborta si cambia cualquier fichero o auxiliar.
    if firma_actual_plan != firma_conjunto_actual(datos) or firma_copia_plan != firma_copia(copia):
        raise ErrorCopia("La base o la copia cambió después de mostrar el plan; no se ha cambiado nada.")
    sources, version_recheck, _ = validar_copia(copia, datos, automatica, temporal_sistema)
    if version_recheck != version_in or firma_copia_plan != firma_copia(copia):
        raise ErrorCopia("La copia cambió después de mostrar el plan; no se ha cambiado la base.")
    expected = {p.name: digest(p) for p in sources}
    stage_dir = Path(tempfile.mkdtemp(prefix=".recuperacion-", dir=datos))
    os.chmod(stage_dir, 0o700)
    staged_db = stage_dir / FILES[0]
    try:
        version_stage, _ = crear_snapshot(sources, staged_db, stage_dir, hook, "recuperar:preparar", expected)
        if version_stage != version_in:
            raise ErrorCopia("La versión preparada no coincide con la copia validada.")
        sincronizar_directorio(stage_dir)
        punto_fallo(hook, "recuperar:nueva-verificada")
    except BaseException:
        if stage_dir.exists():
            shutil.rmtree(stage_dir)
        raise

    respaldo = None
    firma_consolidada = None
    try:
        if firma_actual_plan != firma_conjunto_actual(datos):
            raise ErrorCopia("La base actual cambió durante la preparación; no se ha reemplazado.")
        if current:
            process_check(datos)
            if firma_actual_plan != firma_conjunto_actual(datos):
                raise ErrorCopia("La base actual cambió antes de respaldarla; no se ha reemplazado.")
            respaldo = publicar_respaldo_actual(datos, current, hook)
            punto_fallo(hook, "recuperar:respaldo-publicado")
            if firma_actual_plan != firma_conjunto_actual(datos):
                raise ErrorCopia("La base actual cambió durante el respaldo; no se ha consolidado ni reemplazado.")
            process_check(datos)
            if firma_actual_plan != firma_conjunto_actual(datos):
                raise ErrorCopia("La base actual cambió antes de consolidarla; no se ha reemplazado.")
            consolidar_actual(db, hook)
            firma_consolidada = firma_base_consolidada(db)
        punto_fallo(hook, "recuperar:antes-reemplazo")
        process_check(datos)
        if firma_consolidada is None:
            if firma_actual_plan != firma_conjunto_actual(datos):
                raise ErrorCopia("Apareció o cambió una base actual durante la preparación; no se ha reemplazado.")
        elif firma_consolidada != firma_base_consolidada(db):
            raise ErrorCopia("La base consolidada cambió antes del reemplazo; no se ha reemplazado.")
        # La sustitución de un solo fichero es el único punto de commit; ambas bases son autónomas.
        os.replace(staged_db, db)
        sincronizar_directorio(datos)
        punto_fallo(hook, "recuperar:reemplazo-hecho")
        return respaldo
    except BaseException as exc:
        where = f" La copia de la base anterior está en {respaldo}." if respaldo else " La base anterior permanece en su sitio."
        raise ErrorCopia(f"Falló la recuperación ({exc}); la base activa puede ser la anterior o la nueva, ambas completas.{where}") from exc
    finally:
        if stage_dir.exists():
            shutil.rmtree(stage_dir)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Guarda o recupera la base de omaBOT con el daemon parado.")
    sub = parser.add_subparsers(dest="orden", required=True)
    ayuda_datos = "carpeta de datos; mira la línea «base de datos lista» del registro (en desarrollo: <repo>/data/dev/state)"
    p_save = sub.add_parser("guardar")
    p_save.add_argument("--datos", help=ayuda_datos)
    p_save.add_argument("--destino", required=True, help="ruta nueva para la copia")
    p_save.add_argument("--socket", help="socket de esta instancia si no es el predeterminado")
    p_restore = sub.add_parser("recuperar")
    p_restore.add_argument("--datos", help=ayuda_datos)
    p_restore.add_argument("--copia", required=True, help="carpeta guardada con manifiesto o fichero automático")
    p_restore.add_argument("--automatica", action="store_true", help="acepta backups/pre-migracion-*.db y backups/diarias/diaria-*.db sin auxiliares")
    p_restore.add_argument("--socket", help="socket de esta instancia si no es el predeterminado")
    args = parser.parse_args(argv)
    if not args.datos:
        parser.error("--datos es obligatorio. Averigua la ruta en la línea «base de datos lista» del registro; en desarrollo es <repo>/data/dev/state.")
    fds = []
    try:
        datos = Path(args.datos)
        fds = bloqueo_y_comprobacion(datos, args.socket)
        restos = restos_recuperacion(datos)
        if restos:
            print("Aviso: quedan restos de una recuperación interrumpida: " + ", ".join(p.name for p in restos), file=sys.stderr)
        if args.orden == "guardar":
            resultado = guardar(datos, Path(args.destino), before_publish=lambda: comprobar_procesos(datos))
            print(f"Copia verificada: {resultado}")
        else:
            resultado = recuperar(datos, Path(args.copia), args.automatica)
            if resultado:
                print(f"Base anterior apartada en: {resultado}")
            print("Base recuperada correctamente.")
        return 0
    except (ErrorCopia, OSError) as exc:
        print(f"No se pudo completar: {exc}", file=sys.stderr)
        return 1
    finally:
        for fd in fds:
            os.close(fd)


if __name__ == "__main__":
    raise SystemExit(main())
