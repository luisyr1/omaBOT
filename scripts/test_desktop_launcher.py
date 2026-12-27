#!/usr/bin/env python3
"""Apertura desde el menú de Omarchy con un perfil XDG de prueba, sin sesión gráfica."""

import configparser
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from xml.etree import ElementTree


INSTALLER = Path(__file__).resolve().parents[1] / "packaging/desktop/install-links.sh"


class DesktopLauncher(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        home = root / "Casa de pruebas"
        self.data = root / "Datos XDG"
        self.cwd = root / "Otra carpeta"
        self.cwd.mkdir()
        self.binary = home / ".local/bin/omabot-desktop"
        self.binary.parent.mkdir(parents=True)
        self.binary.write_text(
            '#!/bin/sh\nprintf "%s\\0" "$0" "$#" "$PWD" >> "$HOME/invocaciones"\n',
            encoding="utf-8",
        )
        self.binary.chmod(0o700)
        self.calls = home / "invocaciones"
        self.env = {
            "HOME": str(home),
            "XDG_DATA_HOME": str(self.data),
            "XDG_DATA_DIRS": str(root / "share"),
            "XDG_CONFIG_HOME": str(root / "config"),
            "XDG_CACHE_HOME": str(root / "cache"),
            "XDG_RUNTIME_DIR": str(root),
            "XDG_CURRENT_DESKTOP": "Hyprland",
            "PATH": str(root / "sin-binarios"),
        }
        # El instalador comprueba el PATH. El menú no hereda el de la terminal.
        tools = root / "herramientas"
        tools.mkdir()
        (tools / "python3").symlink_to(sys.executable)
        (tools / "dirname").symlink_to(shutil.which("dirname"))
        subprocess.run(
            [shutil.which("bash"), INSTALLER, "--desktop-bin", self.binary],
            env={**self.env, "PATH": os.pathsep.join(map(str, (tools, self.binary.parent)))},
            cwd=root, check=True, timeout=10,
        )
        self.desktop = self.data / "applications/omabot.desktop"
        self.validate_installed_entry()

    def validate_installed_entry(self):
        validator = shutil.which("desktop-file-validate")
        if validator is None:
            print("desktop-file-validate omitido: no está instalado; entrada instalada sin validar formalmente.")
            return
        result = subprocess.run(
            [validator, self.desktop], capture_output=True, text=True, timeout=5,
        )
        if result.returncode:
            print(f"desktop-file-validate error: {self.desktop}", file=sys.stderr)
            if result.stdout:
                print(result.stdout, end="", file=sys.stderr)
            if result.stderr:
                print(result.stderr, end="", file=sys.stderr)
            self.fail("desktop-file-validate rechazó la entrada instalada")
        print("desktop-file-validate éxito: entrada instalada OK")

    def open_from_menu(self):
        # La prueba de GIO en packaging/desktop ya cubre escapes y enlaces URI.
        # Aquí solo simulamos la selección de la entrada sin proporcionar URI.
        parser = configparser.ConfigParser(interpolation=None)
        parser.optionxform = str
        parser.read(self.desktop, encoding="utf-8")
        entry = parser["Desktop Entry"]
        self.assertEqual(entry["Type"], "Application")
        self.assertEqual(entry["Name"], "omaBOT")
        for key in ("Terminal", "Hidden", "NoDisplay", "DBusActivatable"):
            self.assertFalse(entry.getboolean(key, fallback=False), key)
        desktop = self.env["XDG_CURRENT_DESKTOP"]
        if "OnlyShowIn" in entry:
            self.assertIn(desktop, entry["OnlyShowIn"].split(";"))
        self.assertNotIn(desktop, entry.get("NotShowIn", "").split(";"))
        self.assertNotIn("Path", entry)
        if "TryExec" in entry:
            self.assertEqual(shutil.which(entry["TryExec"], path=self.env["PATH"]), str(self.binary))

        # El identificador de Icon debe resolver a un icono de este perfil.
        name = entry["Icon"]
        self.assertEqual(name, "omabot")
        icon = self.data / "icons/hicolor/scalable/apps" / f"{name}.svg"
        self.assertTrue(icon.is_file(), f"Icon sin fichero en hicolor: {icon}")
        self.assertEqual(ElementTree.parse(icon).getroot().tag, "{http://www.w3.org/2000/svg}svg")

        # No ejecutar nada de la entrada hasta comprobar que apunta solo al doble.
        argv = shlex.split(entry["Exec"])
        self.assertEqual(argv, [str(self.binary), "%u"], "Exec del lanzador")
        self.assertEqual(entry["Exec"], f'"{self.binary}" %u')
        subprocess.run(argv[:-1], env=self.env, cwd=self.cwd, check=True, timeout=5)

    def test_menu_launches_exactly_once_without_a_terminal(self):
        self.open_from_menu()
        self.assertEqual(
            self.calls.read_bytes(),
            b"".join(os.fsencode(value) + b"\0" for value in (self.binary, "0", self.cwd)),
        )

    def test_relative_exec_is_rejected_before_launch(self):
        entry = self.desktop.read_text(encoding="utf-8")
        self.desktop.unlink()
        self.desktop.write_text(entry.replace(str(self.binary), self.binary.name), encoding="utf-8")
        with self.assertRaisesRegex(AssertionError, "Exec del lanzador"):
            self.open_from_menu()
        self.assertFalse(self.calls.exists())

    def test_missing_menu_icon_is_detected_before_launch(self):
        (self.data / "icons/hicolor/scalable/apps/omabot.svg").unlink()
        with self.assertRaisesRegex(AssertionError, "Icon sin fichero"):
            self.open_from_menu()
        self.assertFalse(self.calls.exists())


if __name__ == "__main__":
    unittest.main()
