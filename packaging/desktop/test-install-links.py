#!/usr/bin/env python3
"""Prueba la publicación y apertura del lanzador sin tocar la sesión."""

import importlib.util
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "installer", Path(__file__).with_name("install-links.py")
)
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


class LauncherTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("gio"), "se necesita gio para abrir el lanzador")
    def test_launch_with_spaces_and_minimal_path(self):
        gio = shutil.which("gio")
        for folder in ("bin", "Aplicación local", 'ruta "citada"', "Aplicación 100% lista %u", "versión=90%"):
            with self.subTest(folder=folder), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                home = root / "home con espacios"
                data = root / "datos XDG con espacios"
                home.mkdir()
                binary = root / folder / "omabot-desktop"
                binary.parent.mkdir()
                binary.write_text('#!/bin/sh\nprintf "%s\\0" "$0" "$@"\n')
                binary.chmod(0o700)
                menu = {
                    "HOME": str(home), "XDG_DATA_HOME": str(data), "XDG_RUNTIME_DIR": str(home),
                    "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8",
                }
                subprocess.run(
                    [sys.executable, "-B", installer.__file__, "--desktop-bin", binary],
                    env=menu, check=True,
                )
                desktop = data / "applications/omabot.desktop"
                if validator := shutil.which("desktop-file-validate"):
                    subprocess.run([validator, desktop], env=menu, check=True)
                lines = desktop.read_text().splitlines()
                self.assertIn("Name=omaBOT", lines)
                self.assertIn("Icon=omabot", lines)
                self.assertIn("Terminal=false", lines)
                icon = "icons/hicolor/scalable/apps/omabot.svg"
                self.assertEqual((data / icon).read_bytes(), dict(installer.assets())[icon].read_bytes())
                for args in ([], ["omabot://prueba/uno%20dos?x=1&y=2"]):
                    with self.subTest(args=args):
                        result = subprocess.run(
                            [gio, "launch", desktop, *args], env=menu,
                            capture_output=True, timeout=5,
                        )
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(result.stdout, b"".join(
                            os.fsencode(arg) + b"\0" for arg in [binary, *args]
                        ))


class PublicationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.launcher_dir = tempfile.TemporaryDirectory()
        launcher = Path(cls.launcher_dir.name) / "omabot-desktop"
        launcher.symlink_to(shutil.which("true") or "/usr/bin/true")
        cls.path_patch = patch.dict(os.environ, PATH=f"{cls.launcher_dir.name}:/usr/bin:/bin")
        cls.path_patch.start()

    @classmethod
    def tearDownClass(cls):
        cls.path_patch.stop()
        cls.launcher_dir.cleanup()

    def test_list_owned_reports_only_what_uninstall_can_remove(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            desktop = root / "applications/omabot.desktop"
            foreign = root / "applications/foreign.desktop"
            foreign.write_bytes(b"archivo ajeno")
            output = io.StringIO()
            inode = desktop.stat().st_ino
            with redirect_stdout(output):
                self.assertEqual(installer.list_installation(), 0)
            self.assertIn("retirar\tapplications/omabot.desktop", output.getvalue())
            self.assertNotIn("foreign.desktop", output.getvalue())
            self.assertTrue(desktop.exists())
            self.assertEqual(desktop.stat().st_ino, inode)
            self.assertEqual(foreign.read_bytes(), b"archivo ajeno")

    def test_list_owned_reports_foreign_file_without_registry(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            desktop = root / "applications/omabot.desktop"
            desktop.parent.mkdir(parents=True)
            desktop.write_bytes(b"lanzador ajeno")
            output = io.StringIO()
            with redirect_stdout(output):
                self.assertEqual(installer.list_installation(), 0)
            self.assertIn("conservar\tapplications/omabot.desktop", output.getvalue())
            self.assertEqual(desktop.read_bytes(), b"lanzador ajeno")

    def test_symlink_above_data_home_installs_and_removes_only_owned_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            real = root / "real"
            real.mkdir()
            alias = root / "alias"
            alias.symlink_to(real, target_is_directory=True)
            data = real / "datos con espacios"
            applications = data / "applications"
            applications.mkdir(parents=True)
            foreign = applications / "ajeno.desktop"
            foreign.write_bytes(b"lanzador ajeno")
            desktop = applications / "omabot.desktop"
            with patch.dict(os.environ, XDG_DATA_HOME=str(alias / data.name)):
                self.assertEqual(installer.run(False), 0)
                inode = desktop.stat().st_ino
                self.assertEqual(installer.run(False), 0)
                self.assertEqual(desktop.stat().st_ino, inode)
                self.assertEqual(installer.run(True), 0)
            self.assertFalse(desktop.exists())
            self.assertEqual(foreign.read_bytes(), b"lanzador ajeno")

    def test_interruption_after_publication_keeps_ownership(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            sources = list(installer.assets())
            changed = root / "changed"
            changed.write_bytes(b"nueva version")
            sources[0] = (sources[0][0], changed)
            original = installer.link

            def interrupt(src, name, dst, target):
                original(src, name, dst, target)
                if target == "omabot.desktop":
                    raise InterruptedError("publicación interrumpida")

            with patch.object(installer, "assets", return_value=sources):
                with patch.object(installer, "link", side_effect=interrupt):
                    with self.assertRaises(InterruptedError):
                        installer.run(False)
                desktop = root / sources[0][0]
                self.assertEqual(desktop.read_bytes(), changed.read_bytes())
                identity = desktop.stat().st_ino
                self.assertEqual(installer.run(False), 0)
                self.assertEqual(desktop.stat().st_ino, identity)
                self.assertEqual(installer.run(True), 0)
                self.assertFalse(desktop.exists())

    def test_interruption_after_preparation_is_recoverable(self):
        for update in (False, True):
            with self.subTest(update=update), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with patch.dict(os.environ, XDG_DATA_HOME=tmp):
                    if update:
                        installer.run(False)
                    sources = list(installer.assets())
                    changed = root / "changed"
                    changed.write_bytes(b"nueva version")
                    sources[0] = (sources[0][0], changed)
                    original = installer.link

                    def interrupt(src, name, dst, target):
                        if target == "omabot.desktop":
                            raise InterruptedError("publicación interrumpida")
                        return original(src, name, dst, target)

                    with patch.object(installer, "assets", return_value=sources):
                        with patch.object(installer, "link", side_effect=interrupt):
                            with self.assertRaises(InterruptedError):
                                installer.run(False)
                        desktop = root / sources[0][0]
                        self.assertFalse(desktop.exists())
                        desktop.write_bytes(changed.read_bytes())
                        with self.assertRaises(ValueError):
                            installer.run(False)
                        desktop.unlink()
                        self.assertEqual(installer.run(False), 0)
                        self.assertEqual(desktop.read_bytes(), changed.read_bytes())
                        self.assertEqual(installer.run(True), 0)
                        self.assertFalse(desktop.exists())

    def uninstall_with_plan(self):
        output = io.StringIO()
        with redirect_stdout(output):
            self.assertEqual(installer.list_installation(), 0)
        root, *rows = [line.split("\t") for line in output.getvalue().splitlines()]
        items = {relative: state for _, relative, state in rows}
        self.assertTrue(items["applications/omabot.desktop"].startswith("conservar:"))
        self.assertEqual(installer.run(True, tuple(root[1:]), items), 0)

    def test_interrupted_install_never_adopts_foreign_launcher(self):
        for update in (False, True):
            for change_path in (False, True):
                with self.subTest(update=update, change_path=change_path), tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    data = root / "datos"
                    first = root / "A/omabot-desktop"
                    retry = root / "B/omabot-desktop" if change_path else first
                    for binary in {first, retry}:
                        binary.parent.mkdir()
                        binary.write_text("#!/bin/sh\nexit 0\n")
                        binary.chmod(0o700)
                    relative = "applications/omabot.desktop"
                    desktop = data / relative
                    original = installer.link

                    def interrupt(src, name, dst, target):
                        if target == desktop.name:
                            # Simula el cierre del proceso antes de que pueda revertir.
                            raise SystemExit
                        return original(src, name, dst, target)

                    with patch.dict(os.environ, HOME=tmp, XDG_DATA_HOME=str(root / "otra")):
                        installer.run(False, desktop_bin=retry)
                        foreign = (root / "otra" / relative).read_bytes()
                    with patch.dict(os.environ, HOME=tmp, XDG_DATA_HOME=str(data)):
                        if update:
                            installer.run(False)
                        with patch.object(installer, "link", side_effect=interrupt):
                            with self.assertRaises(SystemExit):
                                installer.run(False, desktop_bin=first)
                        self.assertFalse(desktop.exists())
                        desktop.write_bytes(foreign)
                        inode = desktop.stat().st_ino
                        if not change_path:
                            with self.assertRaises(ValueError):
                                installer.run(False, desktop_bin=retry, check_install=True)
                            self.uninstall_with_plan()
                        for check in (True, False):
                            with self.assertRaisesRegex(ValueError, "no pertenece"):
                                installer.run(False, desktop_bin=retry, check_install=check)
                        self.uninstall_with_plan()
                        self.assertEqual(desktop.stat().st_ino, inode)
                        self.assertEqual(desktop.read_bytes(), foreign)

    def test_verify_plan_keeps_pending_capture_when_inventory_changed(self):
        for verify_only in (True, False):
            with self.subTest(verify_only=verify_only), tempfile.TemporaryDirectory() as tmp:
                with patch.dict(os.environ, XDG_DATA_HOME=tmp):
                    root = Path(tmp)
                    installer.run(False)
                    output = io.StringIO()
                    with redirect_stdout(output):
                        installer.list_installation()
                    rows = [line.split("\t") for line in output.getvalue().splitlines()]
                    root_row = next(row for row in rows if row[0] == "raiz")
                    expected_items = {row[1]: row[2] for row in rows if row[0] != "raiz"}
                    desktop = root / "applications/omabot.desktop"
                    captured = root / "omabot/desktop-install-v2/0/capturado"
                    os.rename(desktop, captured)

                    def snapshot():
                        result = []
                        for path in sorted(root.rglob("*")):
                            info = path.lstat()
                            if path.is_symlink():
                                content = os.readlink(path)
                            elif path.is_file():
                                content = path.read_bytes()
                            else:
                                content = None
                            result.append((path.relative_to(root).as_posix(), info.st_mode,
                                           info.st_dev, info.st_ino, info.st_nlink, content))
                        return result

                    before = snapshot()
                    with self.assertRaisesRegex(ValueError, "cambió y hay una operación interrumpida") as error:
                        installer.run(
                            True,
                            expected_root=(root_row[1], root_row[2]),
                            expected_items=expected_items,
                            verify_only=verify_only,
                        )
                    self.assertIn("No se ha borrado nada", str(error.exception))
                    self.assertIn("bash packaging/desktop/install-links.sh --recover", str(error.exception))
                    self.assertIn("scripts/install.sh --uninstall", str(error.exception))
                    self.assertEqual(snapshot(), before)
                    self.assertTrue(captured.exists())
                    self.assertFalse(desktop.exists())

    def test_explicit_recovery_reports_manual_destination_without_changes(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            desktop = root / "applications/omabot.desktop"
            captured = root / "omabot/desktop-install-v2/0/capturado"
            os.rename(desktop, captured)
            desktop.write_bytes(b"foreign file for manual recovery")
            captured_state = (captured.stat().st_ino, captured.read_bytes())
            desktop_state = (desktop.stat().st_ino, desktop.read_bytes())
            output = io.StringIO()
            with redirect_stdout(output):
                self.assertEqual(installer.recover_pending(), 1)
            self.assertIn(str(captured), output.getvalue())
            self.assertIn(str(desktop), output.getvalue())
            self.assertIn("revisa a mano", output.getvalue())
            self.assertEqual((captured.stat().st_ino, captured.read_bytes()), captured_state)
            self.assertEqual((desktop.stat().st_ino, desktop.read_bytes()), desktop_state)

    def test_explicit_recovery_mixed_plan_matches_outcome_table(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            desktop = root / "applications/omabot.desktop"
            icon = root / "icons/hicolor/scalable/apps/omabot.svg"
            same_capture = root / "omabot/desktop-install-v2/1/capturado"
            manual_target = root / "icons/hicolor/32x32/apps/omabot.png"
            manual_capture = root / "omabot/desktop-install-v2/2/capturado"
            absent_parent = root / "icons/hicolor/64x64/apps"
            absent_target = absent_parent / "omabot.png"
            absent_capture = root / "omabot/desktop-install-v2/3/capturado"
            same_content = icon.read_bytes()

            os.rename(desktop, root / "omabot/desktop-install-v2/0/capturado")
            os.link(icon, same_capture)
            os.rename(manual_target, manual_capture)
            manual_target.write_bytes(b"foreign file for mixed recovery")
            manual_capture_state = (manual_capture.stat().st_ino, manual_capture.read_bytes())
            manual_target_state = (manual_target.stat().st_ino, manual_target.read_bytes())
            os.rename(absent_target, absent_capture)
            absent_capture_state = (absent_capture.stat().st_ino, absent_capture.read_bytes())
            absent_parent.rmdir()
            desktop_content = (root / "omabot/desktop-install-v2/0/capturado").read_bytes()
            same_identity = same_capture.stat().st_ino
            output = io.StringIO()
            with patch.object(installer.sys.stdin, "isatty", return_value=True):
                with patch("builtins.input", return_value="s"):
                    with redirect_stdout(output):
                        self.assertEqual(installer.recover_pending(), 1)

            cases = [
                ("restore", desktop.read_bytes(), desktop_content, not (root / "omabot/desktop-install-v2/0/capturado").exists()),
                ("same", (icon.stat().st_ino, icon.read_bytes()), (same_identity, same_content), not same_capture.exists()),
                ("manual-parent", (manual_target.stat().st_ino, manual_target.read_bytes()), manual_target_state,
                 (manual_capture.stat().st_ino, manual_capture.read_bytes()) == manual_capture_state),
                ("manual-absent-parent", absent_target.exists(), False,
                 (absent_capture.stat().st_ino, absent_capture.read_bytes()) == absent_capture_state),
            ]
            for name, actual, expected, capture_state_ok in cases:
                with self.subTest(name=name):
                    self.assertEqual(actual, expected)
                    self.assertTrue(capture_state_ok)
            self.assertFalse(absent_parent.exists())
            self.assertIn(f"Restaurado en {desktop}", output.getvalue())
            self.assertIn(f"Restaurado en {icon}", output.getvalue())
            self.assertIn(f"Resto conservado en {manual_capture}", output.getvalue())
            self.assertIn(f"Resto conservado en {absent_capture}", output.getvalue())
            self.assertIn(str(manual_target), output.getvalue())
            self.assertIn(str(absent_target), output.getvalue())

    def test_explicit_recovery_rejects_replaced_parent_after_confirmation(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            parent = root / "applications"
            moved_parent = root / "applications-before-race"
            desktop = parent / "omabot.desktop"
            captured = root / "omabot/desktop-install-v2/0/capturado"
            os.rename(desktop, captured)
            captured_state = (captured.stat().st_ino, captured.read_bytes())
            tree_after_move = []

            def replace_parent(_prompt):
                os.rename(parent, moved_parent)
                parent.mkdir()
                tree_after_move.append(snapshot())
                return "s"

            def snapshot():
                result = []
                for path in sorted(root.rglob("*")):
                    info = path.lstat()
                    if path.is_symlink():
                        content = os.readlink(path)
                    elif path.is_file():
                        content = path.read_bytes()
                    else:
                        content = None
                    result.append((path.relative_to(root).as_posix(), info.st_mode,
                                   info.st_dev, info.st_ino, info.st_nlink, content))
                return result

            with patch.object(installer.sys.stdin, "isatty", return_value=True):
                with patch("builtins.input", side_effect=replace_parent):
                    with redirect_stdout(io.StringIO()), self.assertRaisesRegex(
                        ValueError, "plan de recuperación cambió"
                    ):
                        installer.recover_pending()

            self.assertEqual(snapshot(), tree_after_move[0])
            self.assertEqual((captured.stat().st_ino, captured.read_bytes()), captured_state)
            self.assertFalse(desktop.exists())
            self.assertTrue(moved_parent.is_dir())

    def test_explicit_recovery_eof_is_a_normal_cancellation(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_DATA_HOME=tmp):
            root = Path(tmp)
            installer.run(False)
            desktop = root / "applications/omabot.desktop"
            captured = root / "omabot/desktop-install-v2/0/capturado"
            os.rename(desktop, captured)
            before = (captured.stat().st_ino, captured.read_bytes())
            output = io.StringIO()
            with patch.object(installer.sys.stdin, "isatty", return_value=True):
                with patch("builtins.input", side_effect=EOFError):
                    with redirect_stdout(output):
                        self.assertEqual(installer.recover_pending(), 2)
            self.assertIn("fin de entrada", output.getvalue())
            self.assertNotIn("Traceback", output.getvalue())
            self.assertEqual((captured.stat().st_ino, captured.read_bytes()), before)
            self.assertFalse(desktop.exists())

    def test_replacement_at_last_moment_stays_foreign(self):
        for uninstall in (False, True):
            with self.subTest(uninstall=uninstall), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with patch.dict(os.environ, XDG_DATA_HOME=tmp):
                    installer.run(False)
                    sources = list(installer.assets())
                    changed = root / "changed"
                    changed.write_bytes(b"nueva version")
                    sources[0] = (sources[0][0], changed)
                    desktop = root / sources[0][0]
                    foreign = root / "foreign"
                    foreign.write_bytes(desktop.read_bytes())
                    identity = foreign.stat().st_ino
                    original = os.rename

                    def race(src, dst, **kwargs):
                        if src == "omabot.desktop":
                            os.replace(foreign, desktop)
                        return original(src, dst, **kwargs)

                    with patch.object(installer, "assets", return_value=sources):
                        with patch.object(installer.os, "rename", side_effect=race):
                            with self.assertRaisesRegex(ValueError, "se conservó"):
                                installer.run(uninstall)
                    self.assertEqual(desktop.stat().st_ino, identity)


if __name__ == "__main__":
    unittest.main()
