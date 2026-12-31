import hashlib
import io
import json
import os
import platform
import re
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
from itertools import product
from pathlib import Path
from unittest.mock import patch

import release

try:
    import yaml
except ImportError:
    yaml = None


# Solo tiene que cortar un ensayo colgado. Suelto tarda menos de un minuto, pero con varios bots
# compilando a la vez pasaba de 60 s sin que nada fallara (#1556).
INSTALL_TIMEOUT_SECS = 240
INSTALL_TIMEOUT = f"Paquete Linux excedió {INSTALL_TIMEOUT_SECS} s"


def run_install_test(*args):
    test = Path(release.__file__).with_name("test_install_package.sh")
    started = time.monotonic()
    try:
        return subprocess.run(
            ["bash", str(test), *args], text=True, capture_output=True, timeout=INSTALL_TIMEOUT_SECS
        )
    except subprocess.TimeoutExpired as error:
        elapsed = time.monotonic() - started
        # TimeoutExpired conserva bytes incluso con text=True. Solo se admiten
        # las etiquetas literales declaradas por el ensayo, nunca texto libre.
        phases = set(re.findall(rb"^ *phase ([a-z-]+)$", test.read_bytes(), re.MULTILINE))
        phase = "inicio"
        since = 0
        for line in (error.stderr or b"").split(b"\n")[:-1]:
            marker = re.fullmatch(rb"OMABOT_PHASE ([a-z-]+) ([0-9]{1,6})", line)
            if marker and marker[1] in phases:
                phase = marker[1].decode("ascii")
                since = int(marker[2])
        # C comprueba la presencia de la variable y Python exige el valor 1.
        peer = os.getenv("OMABOT_TEST_SIMULATE_PEER")
        mode = {None: "real", "1": "simulado"}.get(peer, "incoherente")
        raise AssertionError(
            f"{INSTALL_TIMEOUT}: fase={phase} desde={since}s "
            f"transcurrido={elapsed:.1f}s socket={mode}"
        ) from None


def install_test_parts(real_daemon):
    if real_daemon.is_file():
        return ("instalacion", "recuperacion")
    print(
        "No comprobada: la prueba de recuperación con daemon real necesita "
        f"{real_daemon}; se ejecutará después de compilarlo."
    )
    return ("instalacion",)


class ReleaseTests(unittest.TestCase):
    def run(self, result=None):
        # unittest ya ha formateado los marcos (también los de subTest)
        # cuando termina el caso, pero aún no ha impreso el informe.
        first = len(result.failures) if result is not None else 0
        result = super().run(result)
        for index in range(first, len(result.failures)):
            case, message = result.failures[index]
            if INSTALL_TIMEOUT in message:
                message = message.replace(str(Path(__file__).absolute()), "scripts/test_release.py")
                result.failures[index] = (case, message)
        return result

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name) / "repo"
        (self.root / "apps/desktop/src-tauri").mkdir(parents=True)
        (self.root / "apps/desktop").mkdir(exist_ok=True)
        (self.root / "packaging/desktop").mkdir(parents=True)
        (self.root / "packaging/systemd").mkdir(parents=True)
        (self.root / "Cargo.toml").write_text('[workspace.package]\nversion = "1.2.3"\n')
        (self.root / "apps/desktop/src-tauri/tauri.conf.json").write_text('{"version":"1.2.3"}')
        (self.root / "apps/desktop/package.json").write_text('{"version":"1.2.3"}')
        (self.root / "packaging/desktop/omabot.desktop").write_text("[Desktop Entry]\n")
        (self.root / "packaging/systemd/omabotd.service").write_text("[Unit]\n")
        (self.root / "LICENSE").write_text("Apache-2.0\n")
        (self.root / "CHANGELOG.md").write_text("# Cambios\n")
        for relative in release.ASSETS:
            asset = self.root / relative
            if not asset.exists():
                asset.parent.mkdir(parents=True, exist_ok=True)
                asset.write_text("archivo de prueba\n")

    def tearDown(self):
        self.temporary.cleanup()

    def test_versions_and_tag_must_match(self):
        self.assertEqual(release.checked_tag("v1.2.3", self.root), "1.2.3")
        (self.root / "apps/desktop/package.json").write_text('{"version":"1.2.4"}')
        with self.assertRaisesRegex(release.ReleaseError, "misma versión"):
            release.checked_tag("v1.2.3", self.root)

    def test_rejects_invalid_and_mismatched_tags(self):
        for tag in ("1.2.3", "v01.2.3", "v1.2.3/../../main", "v1.2.4"):
            with self.subTest(tag=tag), self.assertRaises(release.ReleaseError):
                release.checked_tag(tag, self.root)

    def test_cli_check_reads_tag_from_runner_event(self):
        result = self._run_cli("check", root_arg=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Versión comprobada: 1.2.3", result.stdout)
        invalid = self._run_cli("check", tag="v9.9.9", root_arg=True)
        self.assertNotEqual(invalid.returncode, 0)
        self.assertIn("no coinciden", invalid.stderr)

    def test_package_uses_fake_binaries_and_verifies_sums(self):
        output = self._package()
        archive = output / "omabot-1.2.3-linux-x86_64.tar.gz"
        self.assertEqual((output / "CHANGELOG.md").read_bytes(), b"# Cambios\n")
        release.verify_package(output, "v1.2.3", self.root)
        with tarfile.open(archive, "r:gz") as packaged:
            self.assertEqual(
                set(packaged.getnames()),
                {
                    "omabot-1.2.3-linux-x86_64/omabot",
                    "omabot-1.2.3-linux-x86_64/omabotd",
                    "omabot-1.2.3-linux-x86_64/omabot-desktop",
                    "omabot-1.2.3-linux-x86_64/install.sh",
                    "omabot-1.2.3-linux-x86_64/scripts/base-datos.py",
                    "omabot-1.2.3-linux-x86_64/scripts/entorno-linux.sh",
                    "omabot-1.2.3-linux-x86_64/packaging/desktop/install-links.sh",
                    "omabot-1.2.3-linux-x86_64/packaging/desktop/install-links.py",
                    "omabot-1.2.3-linux-x86_64/packaging/desktop/omabot.desktop",
                    "omabot-1.2.3-linux-x86_64/packaging/systemd/omabotd.service",
                    "omabot-1.2.3-linux-x86_64/packaging/systemd/restore-install-backup.py",
                    *(f"omabot-1.2.3-linux-x86_64/apps/desktop/src-tauri/icons/{name}" for name in (
                        "icon.svg", "32x32.png", "64x64.png", "128x128.png", "128x128@2x.png", "icon.png"
                    )),
                    "omabot-1.2.3-linux-x86_64/LICENSE",
                    "omabot-1.2.3-linux-x86_64/NOTICE",
                    "omabot-1.2.3-linux-x86_64/CHANGELOG.md",
                },
            )

    def test_frontend_build_also_generates_the_embedded_web(self):
        # Un actualizador antiguo solo ejecuta «npm run build».
        scripts = json.loads((release.ROOT / "apps/desktop/package.json").read_text())["scripts"]
        self.assertIn("npm run build:web", scripts["build"])
        self.assertIn("--outDir dist-web", scripts["build:web"])

    def test_package_fails_when_a_file_is_missing(self):
        target = self.root / "fake-release"
        target.mkdir()
        for name in release.BINARIES[:-1]:
            (target / name).write_bytes(b"fake")
        with self.assertRaisesRegex(release.ReleaseError, "Falta un fichero"):
            release.package("1.2.3", target, self.root / "salida", self.root)

    @unittest.skipUnless(sys.platform == "linux" and platform.machine() == "x86_64", "paquete Linux x86_64")
    def test_install_from_extracted_package_with_simulated_systemd(self):
        # La recuperación necesita el daemon real. Si falta, check.sh la ejecuta después del build.
        root = Path(__file__).resolve().parent.parent
        target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
        if not target.is_absolute():
            target = root / target
        real_daemon = target / "debug" / "omabotd"
        for part in install_test_parts(real_daemon):
            # El límite se aplica a cada parte.
            with self.subTest(part=part):
                result = run_install_test(part)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    @unittest.skipUnless(sys.platform == "linux" and platform.machine() == "x86_64", "instalación Linux x86_64")
    def test_directory_install_moves_to_the_complete_one_keeping_data(self):
        result = run_install_test("directorio")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_real_daemon_recovery_test_is_deferred_until_compiled(self):
        daemon = self.root / "target/debug/omabotd"
        with patch("builtins.print") as message:
            self.assertEqual(install_test_parts(daemon), ("instalacion",))
        message.assert_called_once()
        self.assertIn("No comprobada", message.call_args.args[0])
        self.assertIn("después de compilarlo", message.call_args.args[0])
        daemon.parent.mkdir(parents=True)
        daemon.touch()
        self.assertEqual(install_test_parts(daemon), ("instalacion", "recuperacion"))

    @unittest.skipUnless(sys.platform == "linux" and platform.machine() == "x86_64", "paquete Linux x86_64")
    def test_package_timeout_report(self):
        copy = self.root / "marca-copia" / "scripts" / "test_release.py"
        copy.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(__file__, copy)
        tests = runpy.run_path(str(copy))["ReleaseTests"]
        timeout = subprocess.TimeoutExpired(
            ["bash", "/privado/script"], 60, output=b"/privado/salida",
            stderr=b"OMABOT_PHASE preparacion 0\nOMABOT_PHASE espera-bots 51\n"
                   b"/privado/error\xff\nOMABOT_PHASE privado 59\nOMABOT_PHASE activacion 6",
        )
        methods = (
            "test_install_from_extracted_package_with_simulated_systemd",
            "test_install_from_source_with_simulated_systemd",
        )
        modes = ((None, "real"), ("1", "simulado"), ("0", "incoherente"))
        for method, (peer, mode) in product(methods, modes):
            with self.subTest(method=method, peer=peer), patch.dict(os.environ):
                if peer is None:
                    os.environ.pop("OMABOT_TEST_SIMULATE_PEER", None)
                else:
                    os.environ["OMABOT_TEST_SIMULATE_PEER"] = peer
                stream = io.StringIO()
                runner = unittest.TextTestRunner(stream=stream, failfast=True)
                with patch.object(subprocess, "run", side_effect=timeout), patch.object(
                    time, "monotonic", side_effect=[10, 70.2]
                ):
                    result = runner.run(tests(method))
                message = stream.getvalue()
                self.assertEqual(len(result.failures), 1)
                self.assertIn("FAILED (failures=1)", message)
                self.assertIn(f"fase=espera-bots desde=51s transcurrido=60.2s socket={mode}\n", message)
                self.assertEqual(len(re.findall(r'File "scripts/test_release.py", line \d+', message)), 2)
                for marker in ("marca-copia", "privado", "TimeoutExpired"):
                    self.assertNotIn(marker, message)

    @unittest.skipUnless(sys.platform == "linux" and platform.machine() == "x86_64", "instalación Linux x86_64")
    def test_install_from_source_with_simulated_systemd(self):
        for distro, failure in product(("omarchy", "debian", "fedora43"), ("", "inicio", "sin-respuesta")):
            with self.subTest(distro=distro, failure=failure):
                result = run_install_test("--build", distro, failure)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_cli_package_succeeds_and_rejects_missing_binary(self):
        target = self.root / "fake-release"
        target.mkdir()
        for name in release.BINARIES:
            (target / name).write_bytes(b"binario falso")
        good = self._run_cli(
            "package", "--target", str(target), "--output", str(self.root / "cli-dist"), root_arg=True
        )
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertTrue((self.root / "cli-dist/SHA256SUMS").is_file())

        (target / release.BINARIES[-1]).unlink()
        bad = self._run_cli(
            "package", "--target", str(target), "--output", str(self.root / "cli-dist-bad"), root_arg=True
        )
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("Falta un fichero", bad.stderr)

    def test_cli_verify_package_succeeds_and_rejects_bad_checksum(self):
        output = self._package("cli-verify")
        good = self._run_cli("verify-package", str(output), root_arg=True)
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertIn("Paquete y SHA256SUMS verificados", good.stdout)

        archive = output / "omabot-1.2.3-linux-x86_64.tar.gz"
        (output / "SHA256SUMS").write_text(f"{'0' * 64}  {archive.name}\n")
        bad = self._run_cli("verify-package", str(output), root_arg=True)
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("no coincide", bad.stderr)

    @unittest.skipIf(yaml is None, "no hay analizador YAML disponible en este entorno")
    def test_all_gitea_workflows_are_valid_yaml(self):
        workflows = Path(release.__file__).resolve().parent.parent / ".gitea/workflows"
        if not workflows.is_dir():
            self.skipTest("esta copia no incluye los workflows de Gitea")
        files = sorted((*workflows.glob("*.yml"), *workflows.glob("*.yaml")))
        self.assertTrue(files, "No se encontraron workflows de Gitea")
        for path in files:
            with self.subTest(path=path.name):
                with path.open(encoding="utf-8") as source:
                    yaml.safe_load(source)

    def test_verifier_rejects_mismatched_checksum(self):
        output = self._package()
        sums = output / "SHA256SUMS"
        sums.write_text(f"{'0' * 64}  omabot-1.2.3-linux-x86_64.tar.gz\n")
        with self.assertRaisesRegex(release.ReleaseError, "no coincide"):
            release.verify_package(output, "v1.2.3", self.root)

    def test_verifier_requires_exact_files_and_manifest(self):
        for case in ("extra", "missing", "wrong_name", "missing_manifest_entry"):
            with self.subTest(case=case):
                output = self._package(f"salida-{case}")
                archive = output / "omabot-1.2.3-linux-x86_64.tar.gz"
                if case == "extra":
                    (output / "extra.txt").write_text("extra")
                elif case == "missing":
                    (output / "CHANGELOG.md").unlink()
                elif case == "wrong_name":
                    archive.rename(output / "omabot-1.2.3-linux-aarch64.tar.gz")
                else:
                    digest = hashlib.sha256((output / "CHANGELOG.md").read_bytes()).hexdigest()
                    (output / "SHA256SUMS").write_text(f"{digest}  CHANGELOG.md\n")
                with self.assertRaises(release.ReleaseError):
                    release.verify_package(output, "v1.2.3", self.root)

    def test_verifier_rejects_control_and_file_directory_conflicts(self):
        for suffix in ("extra\nname", "omabot/child"):
            with self.subTest(suffix=suffix):
                output = self._package("malformed-" + str(len(suffix)))
                archive = output / "omabot-1.2.3-linux-x86_64.tar.gz"
                with tarfile.open(archive, "r:gz") as tar:
                    entries = [(member, tar.extractfile(member).read()) for member in tar.getmembers()]
                with tarfile.open(archive, "w:gz") as tar:
                    for member, data in entries:
                        tar.addfile(member, io.BytesIO(data))
                    info = tarfile.TarInfo("omabot-1.2.3-linux-x86_64/" + suffix)
                    info.size = 1
                    tar.addfile(info, io.BytesIO(b"x"))
                self._write_sums(output)
                with self.assertRaises(release.ReleaseError):
                    release.verify_package(output, "v1.2.3", self.root)

    def test_changelog_is_compared_byte_for_byte_after_recalculating_sums(self):
        output = self._package()
        (output / "CHANGELOG.md").write_bytes(b"# Cambios\r\n")
        self._write_sums(output)
        with self.assertRaisesRegex(release.ReleaseError, "byte a byte"):
            release.verify_package(output, "v1.2.3", self.root)

    def test_empty_or_missing_packaged_changelog_after_recalculating_sums(self):
        for case in ("missing", "empty"):
            with self.subTest(case=case):
                output = self._package(f"salida-{case}")
                archive = output / "omabot-1.2.3-linux-x86_64.tar.gz"
                self._rewrite_archive_changelog(archive, None if case == "missing" else b"")
                self._write_sums(output)
                with self.assertRaisesRegex(
                    release.ReleaseError,
                    "tarball no contiene" if case == "missing" else "CHANGELOG del paquete está vacío",
                ):
                    release.verify_package(output, "v1.2.3", self.root)

    def _package(self, output_name="salida"):
        target = self.root / "fake-release"
        target.mkdir(exist_ok=True)
        for name in release.BINARIES:
            (target / name).write_bytes(b"binario falso")
        output = self.root / output_name
        release.package("1.2.3", target, output, self.root)
        return output

    def _run_cli(self, command, *arguments, tag="v1.2.3", root_arg=False):
        environment = os.environ.copy()
        event_path = self.root / "event.json"
        event_path.write_text(json.dumps({"inputs": {"tag": tag}}), encoding="utf-8")
        environment.pop("OMABOT_RELEASE_TAG", None)
        environment["GITHUB_EVENT_PATH"] = str(event_path)
        args = [sys.executable, "-I", str(Path(release.__file__).resolve()), command, *arguments]
        if root_arg:
            args.extend(("--root", str(self.root)))
        return subprocess.run(args, env=environment, capture_output=True, text=True, check=False)

    def _write_sums(self, output):
        archive = next(output.glob("omabot-*-linux-x86_64.tar.gz"))
        changelog = output / "CHANGELOG.md"
        entries = (
            (hashlib.sha256(archive.read_bytes()).hexdigest(), archive.name),
            (hashlib.sha256(changelog.read_bytes()).hexdigest(), changelog.name),
        )
        (output / "SHA256SUMS").write_text(
            "".join(f"{digest}  {name}\n" for digest, name in entries)
        )

    def _rewrite_archive_changelog(self, archive, changelog):
        temporary = archive.with_suffix(".tmp")
        with tarfile.open(archive, "r:gz") as source, tarfile.open(temporary, "w:gz") as target:
            for member in source.getmembers():
                if member.name.endswith("/CHANGELOG.md"):
                    if changelog is None:
                        continue
                    member.size = len(changelog)
                    target.addfile(member, io.BytesIO(changelog))
                else:
                    file = source.extractfile(member)
                    if file is not None:
                        target.addfile(member, file)
        temporary.replace(archive)


if __name__ == "__main__":
    unittest.main()
