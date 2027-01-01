"""Pruebas con dobles; no construyen ni validan un paquete Arch real."""

import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


spec = importlib.util.spec_from_file_location("verify_namcap", Path(__file__).with_name("verify-namcap.py"))
validator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(validator)

NAMES = [".BUILDINFO", ".MTREE", ".PKGINFO", "usr/bin/omabot", "usr/bin/omabotd",
         "usr/bin/omabot-desktop", "usr/share/licenses/omabot-git/LICENSE",
         "usr/share/licenses/omabot-git/NOTICE", "usr/share/applications/omabot.desktop",
         "usr/lib/systemd/user/omabotd.service",
         "usr/share/polkit-1/actions/es.omabot.policy", "usr/share/icons/hicolor/scalable/apps/omabot.svg",
         *[f"usr/share/icons/hicolor/{size}/apps/omabot.png"
           for size in ("32x32", "64x64", "128x128", "256x256", "512x512")]]


def listing(names=NAMES):
    return "\n".join(f"{'-rwxr-xr-x' if name.startswith('usr/bin/') else '-rw-r--r--'} "
                     f"0 root root 1 Jan  1 2026 {name}" for name in names)


class NamcapTests(unittest.TestCase):
    def test_seleccion_de_paquete_por_lineas(self):
        principal = "/ruta con espacios/omabot-git-r1-1-x86_64.pkg.tar.zst"
        debug = "/ruta con espacios/omabot-git-debug-r1-1-x86_64.pkg.tar.zst"
        self.assertEqual(validator.package_from_list(f"{principal}\n{debug}\n"), Path(principal))
        for value in ("", debug, f"{principal}\n{principal}\n"):
            with self.subTest(value=value), self.assertRaisesRegex(SystemExit, "paquete principal"):
                validator.package_from_list(value)

    def test_inventario_completo_y_ruta_exacta(self):
        calls = []

        def run(args, **kwargs):
            calls.append(args)
            return subprocess.CompletedProcess(args, 0, listing(), "")

        validator.verify_inventory(Path("paquete con espacios"), run)
        self.assertEqual(calls, [["bsdtar", "-tvf", "paquete con espacios"]])

    def test_inventario_rechaza_duplicado_enlace_y_falta(self):
        valid = listing()
        for output in (valid + "\n" + listing(["./usr/bin/omabot"]),
                       valid.replace("-rwxr-xr-x 0 root root 1 Jan  1 2026 usr/bin/omabot\n",
                                     "lrwxrwxrwx 0 root root 1 Jan  1 2026 usr/bin/omabot -> ajeno\n"),
                       listing(NAMES[1:]), valid.replace("-rwxr-xr-x", "-rw-r--r--", 1)):
            def run(args, **kwargs):
                return subprocess.CompletedProcess(args, 0, output, "")
            with self.subTest(output=output), self.assertRaises(SystemExit):
                validator.verify_inventory(Path("paquete"), run)

    def test_error_de_lectura_y_lanzamiento(self):
        def fail(args, **kwargs):
            return subprocess.CompletedProcess(args, 1, "", "archivo inválido")

        def missing(args, **kwargs):
            raise FileNotFoundError("ausente")

        with self.assertRaisesRegex(SystemExit, "archivo inválido"):
            validator.verify_inventory(Path("paquete"), fail)
        with self.assertRaisesRegex(SystemExit, "bsdtar.*paquete"):
            validator.verify_inventory(Path("paquete"), missing)
        with self.assertRaisesRegex(SystemExit, "namcap.*PKGBUILD"):
            validator.verify("namcap", Path("PKGBUILD"), Path("paquete"), missing)

    def test_recorrido_completo_y_diagnosticos_en_ambos_flujos(self):
        with tempfile.TemporaryDirectory(prefix="-ruta con espacios ", dir=".") as directory:
            recipe = Path(directory) / "PKGBUILD"
            package = Path(directory) / "omabot-git-r1.pkg.tar.zst"
            recipe.touch()
            package.touch()
            calls = []
            error_at = None
            error_stream = None

            def run(args, **kwargs):
                calls.append(args)
                if args[0] == "bsdtar":
                    return subprocess.CompletedProcess(args, 0, listing(), "")
                diagnostic = "diagnóstico de namcap" if len(calls) == error_at else ""
                return subprocess.CompletedProcess(args, 0,
                                                   diagnostic if error_stream == "stdout" else "",
                                                   diagnostic if error_stream == "stderr" else "")

            expected = [["namcap", str(recipe.resolve())], ["namcap", str(package.resolve())],
                        ["bsdtar", "-tvf", str(package.resolve())]]
            validator.main([str(recipe), str(package)], which=lambda _: "namcap", run=run)
            self.assertEqual(calls, expected)
            for error_at in (1, 2):
                for error_stream in ("stdout", "stderr"):
                    with self.subTest(call=error_at, stream=error_stream):
                        calls.clear()
                        with self.assertRaisesRegex(SystemExit, "diagnóstico de namcap"):
                            validator.main([str(recipe), str(package)], which=lambda _: "namcap", run=run)
                        self.assertEqual(calls, expected[:error_at])

    def test_identidad_receta_y_ausencia_de_herramienta(self):
        with tempfile.TemporaryDirectory() as directory:
            recipe = Path(directory) / "PKGBUILD"
            package = Path(directory) / "paquete"
            recipe.touch()
            package.touch()
            with self.assertRaisesRegex(SystemExit, "llamado PKGBUILD"):
                validator.main([str(package), str(package)])
            os.unlink(package)
            os.link(recipe, package)
            with self.assertRaisesRegex(SystemExit, "mismo archivo"):
                validator.main([str(recipe), str(package)])
            os.unlink(package)
            package.touch()
            with self.assertRaisesRegex(SystemExit, "No está disponible namcap"):
                validator.main([str(recipe), str(package)], which=lambda _: None)

    def test_receta_simbolica_a_otro_paquete_se_rechaza(self):
        with tempfile.TemporaryDirectory() as directory:
            recipe = Path(directory) / "PKGBUILD"
            first_package = Path(directory) / "primero.pkg.tar.zst"
            second_package = Path(directory) / "segundo.pkg.tar.zst"
            first_package.touch()
            second_package.touch()
            recipe.symlink_to(first_package)
            with self.assertRaisesRegex(SystemExit, "enlace simbólico"):
                validator.main([str(recipe), str(second_package)])

    def test_codigo_de_error_de_namcap(self):
        def run(args, **kwargs):
            return subprocess.CompletedProcess(args, 2, "", "")

        with self.assertRaisesRegex(SystemExit, "código 2"):
            validator.verify("namcap", Path("PKGBUILD"), Path("paquete"), run)

    def test_consulta_makepkg_y_detiene_errores(self):
        with tempfile.TemporaryDirectory() as directory:
            recipe = Path(directory) / "PKGBUILD"
            package = Path(directory) / "omabot-git-r1.pkg.tar.zst"
            recipe.touch()
            package.touch()
            calls = []
            directories = []

            def run(args, **kwargs):
                calls.append(args)
                directories.append(kwargs["cwd"])
                output = f"{package.name}\nomabot-git-debug-r1.pkg.tar.zst\n" if args[0] == "makepkg" else ""
                if args[0] == "bsdtar":
                    output = listing()
                return subprocess.CompletedProcess(args, 0, output, "")

            validator.main([str(recipe), "--from-makepkg"], which=lambda _: "namcap", run=run)
            self.assertEqual(calls, [["makepkg", "--packagelist"], ["namcap", str(recipe.resolve())],
                                     ["namcap", str(package.resolve())], ["bsdtar", "-tvf", str(package.resolve())]])
            self.assertEqual(directories, [recipe.resolve().parent, None, None, None])

            def fail(args, **kwargs):
                return subprocess.CompletedProcess(args, 1, "", "fallo de consulta")

            with self.assertRaisesRegex(SystemExit, "fallo de consulta"):
                validator.main([str(recipe), "--from-makepkg"], run=fail)


if __name__ == "__main__":
    unittest.main()
