"""Errores accionables del instalador en un primer uso aislado."""

from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class FirstUseInstall(unittest.TestCase):
    def crear_paquete(self, path, contenido="#!/bin/sh\nexit 0\n"):
        path.mkdir()
        for name in ("omabot", "omabotd"):
            binary = path / name
            binary.write_text(contenido, encoding="utf-8")
            binary.chmod(0o755)

    def ejecutar_instalador(self, home, source):
        env = {
            "HOME": str(home),
            "PATH": "/usr/bin:/bin",
            "TMPDIR": str(home.parent),
            "XDG_CONFIG_HOME": str(home.parent / "config"),
            "XDG_DATA_HOME": str(home.parent / "datos"),
            "XDG_STATE_HOME": str(home.parent / "estado"),
        }
        return subprocess.run(
            ["/bin/bash", str(ROOT / "scripts/install.sh"), str(source)],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )

    def test_reinstalacion_conserva_binarios_y_datos_existentes(self):
        with tempfile.TemporaryDirectory(prefix="omabot reinstalación ") as tmp:
            base = Path(tmp)
            home = base / "casa"
            home.mkdir()
            source = base / "paquete"
            self.crear_paquete(source)
            data = base / "datos" / "omabot"
            data.mkdir(parents=True)
            profile = data / "perfil.db"
            profile.write_bytes(b"datos de la persona")

            first = self.ejecutar_instalador(home, source)
            self.assertEqual(first.returncode, 0, first.stderr)
            installed = home / ".local/bin/omabot"
            original = installed.read_bytes()
            second = self.ejecutar_instalador(home, source)

            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertEqual(installed.read_bytes(), original)
            self.assertEqual(profile.read_bytes(), b"datos de la persona")

    def test_actualizacion_parcial_rechazada_conserva_instalacion_y_datos(self):
        with tempfile.TemporaryDirectory(prefix="omabot actualización ") as tmp:
            base = Path(tmp)
            home = base / "casa"
            home.mkdir()
            initial = base / "paquete anterior"
            self.crear_paquete(initial)
            updated = base / "paquete nuevo"
            self.crear_paquete(updated, "#!/bin/sh\necho nueva versión\n")
            data = base / "datos" / "omabot"
            data.mkdir(parents=True)
            profile = data / "perfil.db"
            profile.write_bytes(b"conversaciones existentes")
            config = base / "config"
            config.mkdir()
            settings = config / "preferencias.toml"
            settings.write_bytes(b"preferencias de la persona")

            first = self.ejecutar_instalador(home, initial)
            self.assertEqual(first.returncode, 0, first.stderr)
            installed = home / ".local/bin"
            originals = {name: (installed / name).read_bytes() for name in ("omabot", "omabotd")}
            result = self.ejecutar_instalador(home, updated)

            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("su contenido cambiaría", result.stderr)
            self.assertIn("destino separado", result.stderr)
            for name, original in originals.items():
                self.assertEqual((installed / name).read_bytes(), original)
            self.assertEqual(profile.read_bytes(), b"conversaciones existentes")
            self.assertEqual(settings.read_bytes(), b"preferencias de la persona")

    def test_instalacion_interrumpida_indica_como_recuperar_sin_tocar_datos(self):
        with tempfile.TemporaryDirectory(prefix="omabot recuperación ") as tmp:
            base = Path(tmp)
            home = base / "casa"
            bin_dir = home / ".local/bin"
            bin_dir.mkdir(parents=True)
            source = base / "paquete"
            self.crear_paquete(source)
            interrupted = bin_dir / ".omabot-install.prueba"
            interrupted.mkdir()
            recovery = interrupted / "recovery"
            recovery.write_text("estado previo\n", encoding="utf-8")
            data = base / "datos" / "omabot"
            data.mkdir(parents=True)
            profile = data / "perfil.db"
            profile.write_bytes(b"datos que deben conservarse")

            result = self.ejecutar_instalador(home, source)

            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("Hay una instalación interrumpida", result.stderr)
            self.assertIn(str(recovery), result.stderr)
            self.assertTrue(recovery.exists())
            self.assertFalse((bin_dir / "omabot").exists())
            self.assertEqual(profile.read_bytes(), b"datos que deben conservarse")

    def test_sin_servicio_explica_el_bloqueo_de_local(self):
        with tempfile.TemporaryDirectory(prefix="omabot primer uso ") as tmp:
            base = Path(tmp)
            home = base / "casa con espacios"
            home.mkdir()
            (home / ".local").write_text("archivo que bloquea la instalación", encoding="utf-8")
            source = base / "paquete con espacios"
            source.mkdir()
            for name in ("omabot", "omabotd"):
                binary = source / name
                binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
                binary.chmod(0o755)

            env = {
                "HOME": str(home),
                "PATH": "/usr/bin:/bin",
                "TMPDIR": str(base),
                "XDG_CONFIG_HOME": str(base / "config"),
                "XDG_DATA_HOME": str(base / "datos"),
                "XDG_STATE_HOME": str(base / "estado"),
            }
            result = subprocess.run(
                ["/bin/bash", str(ROOT / "scripts/install.sh"), "--sin-servicio", str(source)],
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            message = result.stderr
            self.assertNotEqual(result.returncode, 0, message)
            self.assertIn('Comprueba el tipo y los permisos con: ls -ld "$HOME/.local"', message)
            self.assertIn("repite la orden de instalación", message)
            self.assertNotIn("mkdir:", message)
            self.assertEqual((home / ".local").read_text(encoding="utf-8"), "archivo que bloquea la instalación")


if __name__ == "__main__":
    unittest.main()
