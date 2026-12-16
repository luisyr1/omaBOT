import json
import shutil
import subprocess
import tempfile
import types
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("check-light-rust.py")
REPORT_SCRIPT = Path(__file__).with_name("check-light-rust.sh")
check_light_rust = types.ModuleType("check_light_rust")
exec(compile(SCRIPT.read_text(), str(SCRIPT), "exec"), check_light_rust.__dict__)


class ChangedPackagesTests(unittest.TestCase):
    def git(self, root, *args, check=True):
        return subprocess.run(args, cwd=root, check=check, capture_output=True)

    def create_workspace(self, root):
        self.git(root, "git", "init", "-q")
        (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n')
        for name in ("alpha", "beta", "gone"):
            package = root / "crates" / name
            (package / "src").mkdir(parents=True)
            (package / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion = "0.1.0"\n'
            )
            (package / "src" / "lib.rs").write_text("pub fn item() {}\n")
        self.git(root, "git", "add", ".")
        self.git(
            root,
            "git",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        )
        self.git(root, "git", "update-ref", "refs/remotes/origin/main", "HEAD")

    def commit(self, root, message):
        self.git(root, "git", "add", "-A")
        self.git(
            root,
            "git",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            message,
        )

    def metadata(self, root, packages):
        return json.dumps(
            {
                "packages": [
                    {
                        "name": name,
                        "manifest_path": str(root / "crates" / name / "Cargo.toml"),
                    }
                    for name in packages
                ]
            }
        ).encode()

    def run_plan(self, root, packages, git_failure=None, cargo_failure=False):
        cargo_calls = []

        def fake_run(cwd, *args):
            if args[0] == "cargo":
                cargo_calls.append(args)
                if cargo_failure:
                    return subprocess.CompletedProcess(args, 1, b"", b"fallo Cargo")
                return subprocess.CompletedProcess(args, 0, self.metadata(root, packages), b"")
            if args[0] == "git" and args[1] == git_failure:
                return subprocess.CompletedProcess(args, 1, b"", b"fallo Git")
            return subprocess.run(args, cwd=cwd, check=False, capture_output=True)

        with patch.object(check_light_rust, "run", side_effect=fake_run):
            plan = check_light_rust.changed_packages(root)
        return plan, cargo_calls

    def test_temporary_git_repository_cases(self):
        def no_changes(root):
            return ["alpha", "beta", "gone"], [], "Sin paquetes Rust que comprobar."

        def spaced_accented_path(root):
            path = root / "crates" / "alpha" / "src" / "archivo con acento á.rs"
            path.write_text("pub fn added() {}\n")
            return ["alpha", "beta", "gone"], ["alpha"], "Clippy se limita"

        def moved_between_packages(root):
            source = root / "crates" / "alpha" / "src" / "lib.rs"
            target = root / "crates" / "beta" / "src" / 'movido\n"ñ.rs'
            source.rename(target)
            return ["alpha", "beta", "gone"], ["alpha", "beta"], "Clippy se limita"

        def deleted_file(root):
            (root / "crates" / "alpha" / "src" / "lib.rs").unlink()
            return ["alpha", "beta", "gone"], ["alpha"], "Clippy se limita"

        def removed_package(root):
            shutil.rmtree(root / "crates" / "gone")
            return ["alpha", "beta"], [], "Rust: lo comprueba la CI", "deferred"

        def root_manifest_changed(root):
            with (root / "Cargo.toml").open("a") as manifest:
                manifest.write("# cambio de workspace\n")
            return ["alpha", "beta", "gone"], [], "Rust: lo comprueba la CI", "deferred"

        def lockfile_changed(root):
            (root / "Cargo.lock").write_text("# lockfile cambiado\n")
            return ["alpha", "beta", "gone"], [], "Rust: lo comprueba la CI", "deferred"

        def toolchain_changed(root):
            (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "stable"\n')
            return ["alpha", "beta", "gone"], [], "Rust: lo comprueba la CI", "deferred"

        def origin_main_missing(root):
            self.git(root, "git", "update-ref", "-d", "refs/remotes/origin/main")
            return ["alpha", "beta", "gone"], [], "no comprobado", "unverified"

        def untracked_file(root):
            path = root / "crates" / "beta" / "src" / "nuevo.rs"
            path.write_text("pub fn untracked() {}\n")
            return ["alpha", "beta", "gone"], ["beta"], "Clippy se limita"

        def committed_change(root):
            path = root / "crates" / "alpha" / "src" / "committed.rs"
            path.write_text("pub fn committed() {}\n")
            self.commit(root, "cambio confirmado")
            return ["alpha", "beta", "gone"], ["alpha"], "Clippy se limita"

        def mixed_changes(root):
            (root / "crates" / "alpha" / "src" / "committed.rs").write_text("pub fn one() {}\n")
            self.commit(root, "cambio confirmado")
            (root / "crates" / "alpha" / "src" / "lib.rs").write_text("pub fn pending() {}\n")
            staged = root / "crates" / "alpha" / "src" / "staged.rs"
            staged.write_text("pub fn staged() {}\n")
            self.git(root, "git", "add", "crates/alpha/src/staged.rs")
            (root / "crates" / "beta" / "src" / "new.rs").write_text("pub fn three() {}\n")
            return ["alpha", "beta", "gone"], ["alpha", "beta"], "Clippy se limita"

        def staged_then_restored(root):
            path = root / "crates" / "alpha" / "src" / "lib.rs"
            path.write_text("pub fn staged() {}\n")
            self.git(root, "git", "add", "crates/alpha/src/lib.rs")
            path.write_text("pub fn item() {}\n")
            return ["alpha", "beta", "gone"], ["alpha"], "Clippy se limita"

        def rust_change(root):
            path = root / "crates" / "alpha" / "src" / "changed.rs"
            path.write_text("pub fn changed() {}\n")
            return ["alpha", "beta", "gone"], [], "no comprobado", "unverified"

        cases = [
            ("sin cambios", no_changes, None, False, "ready"),
            ("ruta con espacios y acentos", spaced_accented_path, None, False, "ready"),
            ("movido entre paquetes", moved_between_packages, None, False, "ready"),
            ("fichero borrado", deleted_file, None, False, "ready"),
            ("paquete eliminado", removed_package, None, False, "deferred"),
            ("Cargo.toml raíz", root_manifest_changed, None, False, "deferred"),
            ("Cargo.lock", lockfile_changed, None, False, "deferred"),
            ("versión de Rust", toolchain_changed, None, False, "deferred"),
            ("fichero nuevo sin confirmar", untracked_file, None, False, "ready"),
            ("cambio ya confirmado con origin/main atrasada", committed_change, None, False, "ready"),
            ("mezcla sin duplicar paquetes", mixed_changes, None, False, "ready"),
            ("preparado y restaurado en el árbol", staged_then_restored, None, False, "ready"),
            ("origin/main ausente", origin_main_missing, None, False, "unverified"),
            ("fallo de Git", no_changes, "diff", False, "unverified"),
            ("fallo de Cargo", rust_change, None, True, "unverified"),
        ]

        for label, arrange, git_failure, cargo_failure, expected_status in cases:
            with self.subTest(case=label), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                self.create_workspace(root)
                arranged = arrange(root)
                package_names, expected, reason = arranged[:3]
                plan, cargo_calls = self.run_plan(
                    root,
                    package_names,
                    git_failure=git_failure,
                    cargo_failure=cargo_failure,
                )
                self.assertEqual(plan["packages"], expected)
                self.assertIn("no comprobado" if git_failure else reason, plan["reason"])
                self.assertEqual(plan["status"], expected_status)
                expected_metadata = cargo_failure or (
                    expected_status == "ready" and label != "sin cambios"
                )
                self.assertEqual(bool(cargo_calls), expected_metadata, cargo_calls)
                reported = subprocess.run(
                    [
                        "bash",
                        "-c",
                        'source "$1"; report_light_rust_result "$2" "$3"',
                        "test",
                        str(REPORT_SCRIPT),
                        plan["status"],
                        plan["reason"],
                    ],
                    check=False,
                    capture_output=True,
                    text=True,
                )
                expected_exit = 86 if expected_status == "unverified" else 0
                self.assertEqual(reported.returncode, expected_exit, reported.stdout)
                if expected_status == "unverified":
                    self.assertEqual(reported.stdout, "")
                    self.assertIn("no comprobado", reported.stderr)
                    self.assertEqual(
                        reported.stderr.splitlines()[-1], "OMABOT_CHECK_UNVERIFIED"
                    )
                elif expected_status == "deferred":
                    self.assertIn("Rust: lo comprueba la CI", reported.stdout)
                else:
                    self.assertIn("Sin paquetes Rust" if not expected else "Clippy", reported.stdout)


if __name__ == "__main__":
    unittest.main()
