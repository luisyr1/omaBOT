#!/usr/bin/env python3
"""Instalación local sin seguir enlaces en los directorios XDG."""

import argparse
from contextlib import contextmanager, ExitStack
import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import stat
import sys
import uuid


@contextmanager
def directory(parent, name, create=False, mode=0o755):
    if create:
        try:
            os.mkdir(name, mode, dir_fd=parent)
        except FileExistsError:
            pass
    fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    try:
        yield fd
    finally:
        os.close(fd)


def descend(stack, root, parts, create=False):
    for part in parts:
        root = stack.enter_context(directory(root, part, create))
    return root


def entry(fd, name):
    try:
        return os.stat(name, dir_fd=fd, follow_symlinks=False)
    except FileNotFoundError:
        return None


def inspect_asset(parent, name, slot):
    current = entry(parent, name)
    if current is None:
        return "ausente:missing"
    disposition = "retirar" if slot is not None and owned(parent, name, slot) else "conservar"
    if stat.S_ISLNK(current.st_mode):
        target = os.readlink(name, dir_fd=parent)
        identity = f"{current.st_dev}:{current.st_ino}:symlink:{target}"
    elif stat.S_ISREG(current.st_mode):
        with os.fdopen(os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent), "rb") as stream:
            info = os.fstat(stream.fileno())
            content_hash = hashlib.file_digest(stream, "sha256").hexdigest()
        identity = f"{info.st_dev}:{info.st_ino}:file:{content_hash}"
    else:
        identity = f"{current.st_dev}:{current.st_ino}:mode:{current.st_mode}"
    return f"{disposition}:{identity}"


def entries(fd):
    # `listdir(fd)` comparte el cursor del descriptor y puede dejar vacío el
    # inventario de la siguiente comprobación sobre el mismo directorio.
    os.lseek(fd, 0, os.SEEK_SET)
    return os.listdir(fd)


def digest(content):
    return hashlib.sha256(content).hexdigest()


def owned(fd, name, registry):
    try:
        handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    except OSError:
        return False
    with os.fdopen(handle, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode):
            return False
        for key in entries(registry):
            if not key.startswith("version-"):
                continue
            recorded = entry(registry, key)
            if recorded and os.path.samestat(info, recorded):
                return key == "version-" + hashlib.file_digest(stream, "sha256").hexdigest()
    return False


def link(src, name, dst, target):
    os.link(name, target, src_dir_fd=src, dst_dir_fd=dst, follow_symlinks=False)


def prepare(registry, content):
    key = "version-" + digest(content)
    if entry(registry, key) is None:
        temp = "pending-" + uuid.uuid4().hex
        fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644, dir_fd=registry)
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(content)
                stream.flush()
                os.fsync(stream.fileno())
            link(registry, temp, registry, key)
        finally:
            os.unlink(temp, dir_fd=registry)
    if not owned(registry, key, registry):
        raise ValueError("el contenido del registro ya no coincide")
    os.fsync(registry)
    return key


def recover(parent, name, registry):
    """Decide sobre la entrada capturada, no sobre una ruta comprobada antes."""
    if entry(registry, "capturado") is None:
        return
    if not owned(registry, "capturado", registry):
        current = entry(parent, name)
        if current is None or not os.path.samestat(current, entry(registry, "capturado")):
            try:
                link(registry, "capturado", parent, name)
            except OSError as error:
                raise ValueError(
                    "no se pudo devolver el archivo ajeno; se conserva como capturado en el registro"
                ) from error
        os.unlink("capturado", dir_fd=registry)
        raise ValueError("se conservó el archivo ajeno o modificado")
    os.unlink("capturado", dir_fd=registry)


def identity_at(parent, name):
    info = entry(parent, name)
    if info is None:
        return None
    if stat.S_ISLNK(info.st_mode):
        return (info.st_dev, info.st_ino, "symlink", os.readlink(name, dir_fd=parent))
    if stat.S_ISREG(info.st_mode):
        handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(handle, "rb") as stream:
            opened = os.fstat(stream.fileno())
            if not os.path.samestat(info, opened):
                raise ValueError("un archivo cambió durante la recuperación")
            return (opened.st_dev, opened.st_ino, "file", hashlib.file_digest(stream, "sha256").hexdigest())
    return (info.st_dev, info.st_ino, "other", info.st_mode)


def directory_identity(fd):
    info = os.fstat(fd)
    return (info.st_dev, info.st_ino, info.st_mode)


def open_recovery_directories(stack, requested_root, root, expected_root=None, expected_registry=None):
    if requested_root.resolve() != root:
        raise ValueError("la raíz XDG cambió tras la confirmación")
    filesystem = stack.enter_context(directory(None, root.anchor))
    data = descend(stack, filesystem, root.parts[1:])
    if expected_root is not None and directory_identity(data) != expected_root:
        raise ValueError("la raíz XDG cambió tras la confirmación")
    registry = descend(stack, data, ("omabot", "desktop-install-v2"))
    if expected_registry is not None and directory_identity(registry) != expected_registry:
        raise ValueError("el registro del lanzador cambió tras la confirmación")
    return data, registry


def scan_pending_recovery(stack, data, registry, root):
    pending = []
    for index, (relative, _) in enumerate(assets()):
        try:
            slot = stack.enter_context(directory(registry, str(index)))
        except FileNotFoundError:
            continue
        captured_info = entry(slot, "capturado")
        if captured_info is None:
            continue
        name = relative.split("/")[-1]
        captured_identity = identity_at(slot, "capturado")
        try:
            parent = descend(stack, data, relative.split("/")[:-1])
        except FileNotFoundError:
            parent = None
        target_identity = identity_at(parent, name) if parent is not None else None
        target_info = entry(parent, name) if parent is not None else None
        capture_path = root / "omabot/desktop-install-v2" / str(index) / "capturado"
        target_path = root / relative
        restorable_type = stat.S_ISREG(captured_info.st_mode) or stat.S_ISLNK(captured_info.st_mode)
        if target_info is None and parent is not None and restorable_type:
            action = "restore"
        elif target_info is not None and os.path.samestat(captured_info, target_info):
            action = "same"
        else:
            action = "manual"
        pending.append({
            "index": index,
            "relative": relative,
            "parent": parent,
            "parent_identity": directory_identity(parent) if parent is not None else None,
            "name": name,
            "slot": slot,
            "slot_identity": directory_identity(slot),
            "capture_identity": captured_identity,
            "target_identity": target_identity,
            "action": action,
            "capture_path": capture_path,
            "target_path": target_path,
        })
    return pending


def recovery_plan_identity(pending):
    return tuple(
        (
            item["index"], item["relative"], item["parent_identity"], item["slot_identity"],
            item["capture_identity"], item["target_identity"], item["action"],
        )
        for item in pending
    )


def show_recovery_plan(pending):
    for item in pending:
        if item["action"] == "restore":
            print(f"Se restaurará {item['capture_path']} en {item['target_path']}.")
        elif item["action"] == "same":
            print(f"El archivo ya está en {item['target_path']}; se retirará solo la referencia capturada duplicada.")
        else:
            print(f"No se puede restaurar sin sobrescribir; revisa a mano {item['capture_path']} y {item['target_path']}.")


def recover_pending():
    requested_root = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not requested_root.is_absolute() or ".." in requested_root.parts:
        raise ValueError("XDG_DATA_HOME debe ser una ruta absoluta sin '..'")
    root = requested_root.resolve()
    with ExitStack() as stack:
        try:
            data, registry = open_recovery_directories(stack, requested_root, root)
        except FileNotFoundError:
            print("No hay operaciones interrumpidas que recuperar.")
            return 0
        root_identity = directory_identity(data)
        registry_identity = directory_identity(registry)
        fcntl.flock(registry, fcntl.LOCK_EX)
        pending = scan_pending_recovery(stack, data, registry, root)
        show_recovery_plan(pending)
        if not pending:
            print("No hay operaciones interrumpidas que recuperar.")
            return 0
        actionable = [item for item in pending if item["action"] in {"restore", "same"}]
        if not actionable:
            print("No se ha cambiado nada; revisa a mano las rutas indicadas.")
            return 1
        if not sys.stdin.isatty():
            raise ValueError("se necesita una terminal para confirmar la recuperación; no se ha cambiado nada")
        try:
            answer = input(f"¿Recuperar estas {len(actionable)} entradas? [s/N] ").strip().lower()
        except EOFError:
            print("Recuperación cancelada por fin de entrada; no se ha cambiado nada.")
            return 2
        if answer not in {"s", "si", "sí"}:
            print("Recuperación cancelada; no se ha cambiado nada.")
            return 2
        visible_stack = stack.enter_context(ExitStack())
        try:
            visible_data, visible_registry = open_recovery_directories(
                visible_stack, requested_root, root, root_identity, registry_identity
            )
            current_pending = scan_pending_recovery(visible_stack, visible_data, visible_registry, root)
        except (OSError, ValueError) as error:
            raise ValueError(
                "las rutas cambiaron tras la confirmación; no se ha cambiado nada. Repite --recover y confirma de nuevo"
            ) from error
        if recovery_plan_identity(current_pending) != recovery_plan_identity(pending):
            raise ValueError(
                "el plan de recuperación cambió mientras se esperaba la respuesta; no se ha cambiado nada. "
                "Repite --recover y confirma de nuevo"
            )
        pending = current_pending

        restored = []
        retained = []
        for item in pending:
            parent = item["parent"]
            slot = item["slot"]
            name = item["name"]
            action = item["action"]
            capture_path = item["capture_path"]
            target_path = item["target_path"]
            if action == "manual" or parent is None:
                retained.append((capture_path, target_path))
                continue
            if action == "restore":
                try:
                    link(slot, "capturado", parent, name)
                except FileExistsError:
                    retained.append((capture_path, target_path))
                    continue
                expected_target_identity = item["capture_identity"]
            else:
                expected_target_identity = item["target_identity"]
            try:
                with ExitStack() as verify_stack:
                    visible_data, visible_registry = open_recovery_directories(
                        verify_stack, requested_root, root, root_identity, registry_identity
                    )
                    visible_slot = verify_stack.enter_context(directory(visible_registry, str(item["index"])))
                    visible_parent = descend(verify_stack, visible_data, item["relative"].split("/")[:-1])
                    visible_ok = (
                        directory_identity(visible_slot) == item["slot_identity"]
                        and directory_identity(visible_parent) == item["parent_identity"]
                        and identity_at(visible_slot, "capturado") == item["capture_identity"]
                        and identity_at(visible_parent, name) == expected_target_identity
                    )
                    if not visible_ok:
                        raise ValueError("la ruta visible ya no coincide")
                    os.unlink("capturado", dir_fd=visible_slot)
            except (OSError, ValueError):
                retained.append((capture_path, target_path))
                continue
            restored.append((capture_path, target_path))
        for capture_path, target_path in restored:
            print(f"Restaurado en {target_path}; se retiró el resto guardado {capture_path}.")
        for capture_path, target_path in retained:
            print(f"Resto conservado en {capture_path}; revisa el destino {target_path}.")
        if retained:
            print("Recuperación parcial; resuelve las rutas indicadas y vuelve a generar el plan.")
            return 1
        print("Recuperación completada. Vuelve a iniciar la retirada para generar un plan nuevo.")
        return 0


def replace(parent, name, registry, key):
    if entry(parent, name) is not None:
        if not owned(parent, name, registry):
            raise ValueError(f"{name} ya existe y no pertenece a esta instalación")
        # Si alguien sustituye el destino después de la comprobación, solo
        # se evalúa el inodo que se movió, y se devuelve si es ajeno.
        os.rename(name, "capturado", src_dir_fd=parent, dst_dir_fd=registry)
        recover(parent, name, registry)
    if key is not None:
        link(registry, key, parent, name)  # EEXIST nunca reemplaza al ganador.


def assets():
    here = Path(__file__).resolve().parent
    icons = here.parents[1] / "apps/desktop/src-tauri/icons"
    yield "applications/omabot.desktop", here / "omabot.desktop"
    yield "icons/hicolor/scalable/apps/omabot.svg", icons / "icon.svg"
    for size, source in [(32, "32x32"), (64, "64x64"), (128, "128x128"),
                         (256, "128x128@2x"), (512, "icon")]:
        yield f"icons/hicolor/{size}x{size}/apps/omabot.png", icons / f"{source}.png"


def can_adopt(parent, name, slot, content):
    # Solo se puede adoptar antes de registrar la primera versión, aunque
    # cambie la ruta del ejecutable entre una interrupción y el reintento.
    if slot is not None and any(key.startswith("version-") for key in entries(slot)):
        return False
    identity = identity_at(parent, name)
    return identity is not None and identity[2:] == ("file", digest(content))


def adopt(parent, name, slot, content):
    # Comprueba el inodo enlazado, sin mover ni sobrescribir el destino.
    temp = "pending-" + uuid.uuid4().hex
    link(parent, name, slot, temp)
    try:
        if not can_adopt(slot, temp, slot, content):
            raise ValueError(f"{name} cambió antes de registrar el archivo")
        os.replace(temp, "version-" + digest(content), src_dir_fd=slot, dst_dir_fd=slot)
        os.fsync(slot)
    finally:
        if entry(slot, temp) is not None:
            os.unlink(temp, dir_fd=slot)


def exec_argument(value):
    # Escapa el argumento y después las barras que interpreta el formato .desktop.
    value = value.replace("%", "%%")
    for char in ('\\', '"', '`', '$'):
        value = value.replace(char, '\\' + char)
    return '"' + value.replace('\\', '\\\\') + '"'


def run(uninstall, expected_root=None, expected_items=None, verify_only=False, desktop_bin=None,
        check_install=False):
    create = not uninstall and not check_install
    if create:
        executable = shutil.which(str(desktop_bin or "omabot-desktop"))
        if not executable or not Path(executable).is_file():
            if desktop_bin is not None:
                raise ValueError(f"no se puede ejecutar {desktop_bin}")
            raise ValueError("no se encuentra omabot-desktop en el PATH")
    root = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not root.is_absolute() or ".." in root.parts:
        raise ValueError("XDG_DATA_HOME debe ser una ruta absoluta sin '..'")
    # La ruta elegida puede apuntar a un árbol de dotfiles. Canonicalízala
    # una vez y luego abre cada componente sin seguir nuevos enlaces.
    root = root.resolve()
    root_identity = "missing"
    if root.exists():
        root_info = root.stat()
        root_identity = f"{root_info.st_dev}:{root_info.st_ino}"
    if expected_root is not None and (str(root) != expected_root[0] or root_identity != expected_root[1]):
        raise ValueError("la raíz XDG del lanzador cambió desde la confirmación")
    with ExitStack() as stack:
        try:
            filesystem = stack.enter_context(directory(None, root.anchor))
            data = descend(stack, filesystem, root.parts[1:], create)
        except FileNotFoundError:
            if not create:
                data = None
            else:
                raise
        if data is not None:
            try:
                registry = descend(stack, data, ("omabot", "desktop-install-v2"), create)
            except FileNotFoundError:
                if create:
                    raise
                registry = None
        else:
            registry = None
        if registry is not None:
            fcntl.flock(registry, fcntl.LOCK_SH if verify_only or check_install else fcntl.LOCK_EX)
        plan = []
        observed = {}
        failed = False
        pending_recovery = []
        for index, (relative, source) in enumerate(assets()):
            *parts, name = relative.split("/")
            if data is None:
                observed[relative] = "ausente:missing"
                plan.append((relative, None, name, None, None))
                continue
            try:
                parent = descend(stack, data, parts, create)
                try:
                    slot = (
                        stack.enter_context(directory(registry, str(index), create, 0o700))
                        if registry is not None
                        else None
                    )
                except FileNotFoundError:
                    if create:
                        raise
                    slot = None
                if slot is not None:
                    if (check_install or verify_only or (uninstall and expected_items is not None)) and entry(
                        slot, "capturado"
                    ) is not None:
                        pending_recovery.append(relative)
                    elif not (check_install or verify_only or (uninstall and expected_items is not None)):
                        recover(parent, name, slot)
                current = entry(parent, name)
                if uninstall and current is not None and slot is not None and not owned(parent, name, slot) and expected_items is None:
                    raise ValueError(f"{relative} ya existe y no pertenece a esta instalación o ha cambiado")
                observed[relative] = inspect_asset(parent, name, slot)
                content = None if uninstall else source.read_bytes()
                if desktop_bin is not None and relative == "applications/omabot.desktop":
                    command = exec_argument(str(desktop_bin))
                    if "%" in command:
                        # GIO comprueba el ejecutable antes de convertir %% en %.
                        # La orden es fija. Ruta y URI solo viajan como argumentos.
                        script = exec_argument('exec "$@"')
                        command = f"/bin/sh -c {script} omabot {command}"
                    content = content.replace(b"Exec=omabot-desktop ", f"Exec={command} ".encode(), 1)
                if (not uninstall and current is not None
                        and not (slot is not None and owned(parent, name, slot))
                        and not can_adopt(parent, name, slot, content)):
                    raise ValueError(f"{root / relative} ya existe y no pertenece a esta instalación; "
                                     "quita ese archivo y vuelve a instalar")
                plan.append((relative, parent, name, slot, content))
            except FileNotFoundError:
                if create:
                    raise
                observed[relative] = "ausente:missing"
                plan.append((relative, None, name, None, None))
            except ValueError as error:
                if not uninstall:
                    raise
                print(error, file=sys.stderr)
                failed = True
        inventory_changed = uninstall and expected_items is not None and observed != expected_items
        recovery_help = (
            "No se ha borrado nada. Para recuperar explícitamente, desde la raíz del repositorio "
            "ejecuta bash packaging/desktop/install-links.sh --recover y confirma; revisa cualquier "
            "ruta que el ayudante indique y vuelve a iniciar scripts/install.sh --uninstall para "
            "generar un plan nuevo."
        )
        if inventory_changed and pending_recovery:
            raise ValueError(
                "un destino mostrado del lanzador cambió y hay una operación interrumpida; "
                + recovery_help
            )
        if inventory_changed:
            raise ValueError("un destino mostrado del lanzador cambió desde la confirmación")
        if verify_only or check_install:
            if pending_recovery:
                raise ValueError("el registro del lanzador tiene una recuperación pendiente. " + recovery_help)
            if failed:
                raise ValueError("no se pudo verificar todo el plan del lanzador")
            return 0
        if uninstall and pending_recovery:
            raise ValueError("el registro del lanzador tiene una recuperación pendiente. " + recovery_help)
        completed = []
        for relative, parent, name, slot, content in plan:
            if parent is None:
                continue
            if uninstall:
                state = inspect_asset(parent, name, slot)
                if expected_items is not None and state != expected_items[relative]:
                    raise ValueError("un destino mostrado del lanzador cambió justo antes de retirarlo")
                if not state.startswith("retirar:"):
                    continue
            if slot is None:
                continue
            if uninstall:
                replace(parent, name, slot, None)
            else:
                current = entry(parent, name)
                if current is not None and not owned(parent, name, slot):
                    if not can_adopt(parent, name, slot, content):
                        raise ValueError(f"{root / relative} ya existe y no pertenece a esta instalación; "
                                         "quita ese archivo y vuelve a instalar")
                    adopt(parent, name, slot, content)
                    continue
                previous = next(
                    (old for old in entries(slot) if current and old.startswith("version-")
                     and (record := entry(slot, old)) and os.path.samestat(current, record)),
                    None,
                )
                try:
                    key = prepare(slot, content)
                    if key != previous:
                        completed.append((parent, name, slot, previous))
                        replace(parent, name, slot, key)
                except (OSError, ValueError):
                    if desktop_bin is not None:
                        for old_parent, old_name, old_slot, old_key in reversed(completed):
                            try:
                                replace(old_parent, old_name, old_slot, old_key)
                            except (OSError, ValueError) as error:
                                print(f"No se pudo restaurar {old_name}: {error}", file=sys.stderr)
                    raise
        for _, parent, name, slot, _ in plan:
            if slot is None:
                continue
            current = entry(parent, name)
            # Si la retirada conservó el destino, conserva también el registro
            # que impide adoptar una copia ajena en la siguiente instalación.
            if uninstall and current is not None:
                continue
            for old in entries(slot):
                if (old.startswith(("version-", "pending-"))
                        and not (current and (record := entry(slot, old)) and os.path.samestat(current, record))):
                    os.unlink(old, dir_fd=slot)
        return int(failed)


def list_installation():
    """Lista los enlaces propios y los ajenos sin cambiar nada."""
    root = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not root.is_absolute() or ".." in root.parts:
        raise ValueError("XDG_DATA_HOME debe ser una ruta absoluta sin '..'")
    root = root.resolve()
    if "\t" in str(root) or "\n" in str(root):
        raise ValueError("XDG_DATA_HOME contiene separadores no admitidos por el plan")
    root_identity = "missing"
    if root.exists():
        root_info = root.stat()
        root_identity = f"{root_info.st_dev}:{root_info.st_ino}"
    print(f"raiz\t{root}\t{root_identity}")
    if not root.exists():
        for relative, _ in assets():
            print(f"ausente\t{relative}\tausente:missing")
        return 0
    with ExitStack() as stack:
        filesystem = stack.enter_context(directory(None, root.anchor))
        try:
            data = descend(stack, filesystem, root.parts[1:])
        except FileNotFoundError:
            for relative, _ in assets():
                print(f"ausente\t{relative}\tausente:missing")
            return 0
        try:
            registry = descend(stack, data, ("omabot", "desktop-install-v2"))
        except FileNotFoundError:
            registry = None
        if registry is not None:
            fcntl.flock(registry, fcntl.LOCK_SH)
        for index, (relative, _) in enumerate(assets()):
            *parts, name = relative.split("/")
            try:
                parent = descend(stack, data, parts)
            except FileNotFoundError:
                print(f"ausente\t{relative}\tausente:missing")
                continue
            current = entry(parent, name)
            if current is None:
                print(f"ausente\t{relative}\tausente:missing")
                continue
            try:
                slot = (
                    stack.enter_context(directory(registry, str(index)))
                    if registry is not None
                    else None
                )
            except FileNotFoundError:
                slot = None
            state = inspect_asset(parent, name, slot)
            disposition, identity = state.split(":", 1)
            print(f"{disposition}\t{relative}\t{state}")
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument("--uninstall", action="store_true")
    actions.add_argument("--list-owned", action="store_true")
    actions.add_argument("--verify-plan", action="store_true")
    actions.add_argument("--check-install", action="store_true")
    actions.add_argument("--recover", action="store_true")
    parser.add_argument("--expect-root-path")
    parser.add_argument("--expect-root-id")
    parser.add_argument("--expect-item", action="append", default=[])
    parser.add_argument("--desktop-bin", type=Path)
    try:
        args = parser.parse_args()
        if args.recover:
            if args.expect_root_path is not None or args.expect_root_id is not None or args.expect_item:
                raise ValueError("--recover no acepta un plan de retirada")
            sys.exit(recover_pending())
        expected_root = None
        expected_items = None
        if (args.uninstall or args.verify_plan) and args.expect_root_path is not None:
            if args.expect_root_id is None:
                raise ValueError("falta la identidad de la raíz XDG confirmada")
            expected_root = (args.expect_root_path, args.expect_root_id)
            expected_items = {}
            for item in args.expect_item:
                relative, identity = item.split("=", 1)
                if relative in expected_items:
                    raise ValueError("destino repetido en el plan confirmado")
                expected_items[relative] = identity
        if args.verify_plan and expected_root is None:
            raise ValueError("falta la raíz XDG del plan confirmado")
        if args.list_owned:
            sys.exit(list_installation())
        if args.desktop_bin is not None and (
            args.uninstall or args.verify_plan or not args.desktop_bin.is_absolute()
            or any(ord(char) < 32 for char in str(args.desktop_bin))
        ):
            raise ValueError("--desktop-bin necesita una ruta absoluta válida al instalar")
        sys.exit(run(args.uninstall or args.verify_plan, expected_root, expected_items,
                     args.verify_plan, args.desktop_bin, args.check_install))
    except (OSError, ValueError) as error:
        sys.exit(f"No se completó el cambio del lanzador: {error}")
