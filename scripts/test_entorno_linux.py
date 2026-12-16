#!/usr/bin/env python3
"""Pruebas de scripts/entorno-linux.sh con distribuciones ficticias.

El PATH solo contiene dobles: no se consulta ni se cambia nada del equipo real.
"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "entorno-linux.sh"

OMARCHY = 'NAME="Omarchy"\nPRETTY_NAME="Omarchy"\nID=omarchy\nID_LIKE=arch\n'
ARCH = 'PRETTY_NAME="Arch Linux"\nID=arch\n'
DEBIAN = 'PRETTY_NAME="Debian GNU/Linux 12 (bookworm)"\nID=debian\n'
UBUNTU = 'PRETTY_NAME="Ubuntu 24.04.5 LTS"\nID=ubuntu\nID_LIKE=debian\n'
FEDORA = 'PRETTY_NAME="Fedora Linux 45"\nID=fedora\n'
OPENSUSE = 'PRETTY_NAME="openSUSE Tumbleweed"\nID="opensuse-tumbleweed"\nID_LIKE="opensuse suse"\n'

MANAGERS = ("pacman", "apt", "dnf", "zypper")
# Distribución, su gestor, WebKitGTK de ejecución y WebKitGTK de desarrollo.
DISTROS = {
    "fedora43": ('PRETTY_NAME="Fedora Linux 43"\nID=fedora\nVERSION_ID=43\n', "dnf", "webkit2gtk4.1", "webkit2gtk4.1-devel"),
    "omarchy": (OMARCHY, "pacman", "webkit2gtk-4.1", "webkit2gtk-4.1"),
    "arch": (ARCH, "pacman", "webkit2gtk-4.1", "webkit2gtk-4.1"),
    "debian": (DEBIAN, "apt", "libwebkit2gtk-4.1-0", "libwebkit2gtk-4.1-dev"),
    "ubuntu": (UBUNTU, "apt", "libwebkit2gtk-4.1-0", "libwebkit2gtk-4.1-dev"),
    "fedora": (FEDORA, "dnf", "webkit2gtk4.1", "webkit2gtk4.1-devel"),
    "opensuse": (OPENSUSE, "zypper", "libwebkit2gtk-4_1-0", "'pkgconfig(webkit2gtk-4.1)'"),
}
LIBRARIES = (
    "libwebkit2gtk-4.1.so.0", "libjavascriptcoregtk-4.1.so.0", "libgtk-3.so.0",
    "libsoup-3.0.so.0", "libdbus-1.so.3", "libayatana-appindicator3.so.1",
)
WEBKIT = LIBRARIES[:2]


class EntornoLinux(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.tmp = Path(directory.name)
        self.bin = self.tmp / "bin"
        self.root = self.tmp / "raiz"
        self.home = self.tmp / "home"
        for path in (self.bin, self.root / "etc", self.root / "run/systemd/system", self.home):
            path.mkdir(parents=True)
        self.tool("uname", 'case "$1" in -s) echo Linux;; -m) echo x86_64;; esac')
        self.tool("ldd", "exit 1")
        self.tool("cat", "while IFS= read -r line; do printf '%s\\n' \"$line\"; done")
        for name in ("python3", "flock", "systemctl"):
            self.tool(name, "exit 0")
        self.tool("timeout", 'shift; exec "$@"')
        self.glibc("2.39")
        self.libraries(LIBRARIES)

    def tool(self, name, body):
        path = self.bin / name
        path.write_text(f"#!{shutil.which('bash')}\n{body}\n", encoding="utf-8")
        path.chmod(0o755)

    def glibc(self, version):
        self.tool("getconf", f"echo 'glibc {version}'")

    def libraries(self, names, abi="libc6,x86-64"):
        lines = "\n".join(f"\t{name} ({abi}) => /usr/lib/{name}" for name in names)
        self.tool("ldconfig", f"printf '%s\\n' '{lines}'")

    def system(self, os_release, *managers):
        path = self.root / "etc/os-release"
        path.unlink(missing_ok=True)
        if os_release is not None:
            path.write_text(os_release, encoding="utf-8")
        for name in MANAGERS:
            (self.bin / name).unlink(missing_ok=True)
        for name in managers:
            # Ejecutar el gestor sería un error: el ayudante solo enseña la orden.
            self.tool(name, 'echo "EJECUTADO $0 $*"; exit 99')

    def run_script(self, *args):
        result = subprocess.run(
            [shutil.which("bash"), str(SCRIPT), "--raiz", str(self.root), *args],
            env={"PATH": str(self.bin), "HOME": str(self.home), "LC_ALL": "C.UTF-8"},
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(result.stderr, "")
        self.assertNotIn("EJECUTADO", result.stdout)
        return result.returncode, result.stdout

    def assert_only_manager(self, output, manager):
        for name in MANAGERS:
            present = f"sudo {name}" in output
            self.assertEqual(present, name == manager, f"{name} en:\n{output}")

    def test_equipo_listo(self):
        for name, (release, manager, *_rest) in DISTROS.items():
            with self.subTest(name):
                self.system(release, manager)
                code, output = self.run_script()
                self.assertEqual(code, 0, output)
                self.assertIn("No falta nada", output)
                self.assert_only_manager(output, None)

    def test_cada_distribucion_ofrece_su_gestor_y_paquetes_de_ejecucion(self):
        self.libraries(set(LIBRARIES) - set(WEBKIT))
        for name, (release, manager, package, _devel) in DISTROS.items():
            with self.subTest(name):
                self.system(release, manager)
                code, output = self.run_script()
                self.assertEqual(code, 1)
                self.assertIn("libwebkit2gtk-4.1.so.0 (WebKitGTK 4.1", output)
                self.assert_only_manager(output, manager)
                order = next(line for line in output.splitlines() if line.startswith("  sudo "))
                self.assertEqual(order.split()[-1], package)
                self.assertNotRegex(order, r"-dev(el)?\b|pkgconfig")
                self.assertIn("WebKitGTK 4.0 y 6.0 no sustituyen", output)

    def test_build_pide_paquetes_de_desarrollo(self):
        for name, (release, manager, _package, devel) in DISTROS.items():
            with self.subTest(name):
                self.system(release, manager)
                code, output = self.run_script("--build")
                self.assertEqual(code, 1)
                self.assertIn("compilar desde el código", output)
                self.assertIn("webkit2gtk-4.1 (ficheros de desarrollo)", output)
                order = next(line for line in output.splitlines() if line.startswith("  sudo "))
                self.assertIn(f" {devel}", order)
                self.assert_only_manager(output, manager)
                # Rust: paquete en Arch y Omarchy, rustup oficial en el resto.
                self.assertEqual("https://rustup.rs" in output, manager != "pacman")
                self.assertEqual("https://nodejs.org" in output, manager == "apt")

    def test_build_webkit_y_gestor_esperado(self):
        for name in ("cc", "npm", "cargo", "rustc"):
            self.tool(name, "exit 0")
        self.tool("node", "echo v22.12.0")
        self.tool("pkg-config", '[[ "$*" != "--exists webkit2gtk-4.1" ]]')
        cases = (
            (OMARCHY, "pacman"), (ARCH, "pacman"), (UBUNTU, "apt"), (DEBIAN, "apt"),
            (FEDORA, "dnf"),
            ("ID=ejemplo\nID_LIKE=arch\n", "pacman"),
            ('ID=ejemplo\nID_LIKE="ubuntu debian"\n', "apt"),
            ("ID=ejemplo\n", None),
        )
        orders = {
            "pacman": "sudo pacman -S --needed webkit2gtk-4.1",
            "apt": "sudo apt install libwebkit2gtk-4.1-dev",
            "dnf": "sudo dnf install webkit2gtk4.1-devel",
        }
        for release, manager in cases:
            scenarios = {"absent": (), "foreign": tuple(m for m in MANAGERS if m != manager)}
            if manager:
                scenarios.update(disabled=MANAGERS, fifo=(), available=MANAGERS)
            for state, tools in scenarios.items():
                with self.subTest(release=release, state=state):
                    self.system(release, *tools)
                    if state == "disabled":
                        (self.bin / manager).chmod(0o644)
                    elif state == "fifo":
                        os.mkfifo(self.bin / manager)
                        (self.bin / manager).chmod(0o755)
                    code, output = self.run_script("--build", "--sin-servicio")
                    self.assertEqual(code, 1, output)
                    self.assertNotIn("No falta nada", output)
                    self.assertIn("webkit2gtk-4.1 (ficheros de desarrollo)", output)
                    self.assertIn("WebKitGTK 4.0 y 6.0 no sustituyen", output)
                    if state == "available":
                        self.assert_only_manager(output, manager)
                        self.assertIn("  " + orders[manager], output.splitlines())
                        if release.startswith("ID=ejemplo"):
                            self.assertIn("algún nombre puede cambiar", output)
                    else:
                        self.assertNotIn("sudo ", output)
                        self.assertNotIn("omarchy update", output)
                        self.assertIn("Busca en el tuyo", output)

        # Con todos los requisitos presentes, compilar no exige un gestor.
        self.system(ARCH)
        self.tool("pkg-config", "exit 0")
        code, output = self.run_script("--build", "--sin-servicio")
        self.assertEqual(code, 0, output)
        self.assertIn("No falta nada", output)

    def test_build_listo_y_node_antiguo(self):
        self.system(UBUNTU, "apt")
        for name in ("cc", "pkg-config", "npm", "cargo", "rustc"):
            self.tool(name, "exit 0")
        for version, valid in (
            ("v18.19.1", False), ("v20.18.0", False), ("v20.19.2", True), ("v21.7.0", False),
            ("v22.11.0", False), ("v22.12.0", True), ("v26.12.0", True),
        ):
            with self.subTest(version):
                self.tool("node", f"echo {version}")
                code, output = self.run_script("--build")
                self.assertEqual(code, 0 if valid else 1, output)
                self.assertEqual(f"tienes {version}" in output, not valid)

    def version_tool(self, name, state):
        if state == "missing":
            (self.bin / name).unlink(missing_ok=True)
            return
        if name == "npm":
            offline = (
                '[[ $npm_config_offline == true && $npm_config_update_notifier == false '
                '&& ${npm_config_logs_max:-} == 0 ]]'
            )
            version = "10.9.0"
        else:
            offline = '[[ $RUSTUP_AUTO_INSTALL == 0 && $CARGO_NET_OFFLINE == true ]]'
            version = "cargo 1.100.1"
        # Incluso una versión plausible debe descartarse si la orden falla.
        self.tool(name, f"""
echo "{name} $*" >> "$HOME/probes"
{offline} || exit 99
echo "{version}"
echo "detalle interno" >&2
exit {1 if state == "broken" else 0}
""")

    def test_npm_and_cargo_only_for_build(self):
        for tool in ("cc", "pkg-config", "rustc"):
            self.tool(tool, "exit 0")
        self.tool("node", "echo v22.12.0")
        log = self.home / "probes"
        cases = (
            ("missing", "ok"), ("ok", "missing"), ("broken", "ok"),
            ("ok", "broken"), ("broken", "broken"), ("ok", "ok"),
        )
        for name in ("omarchy", "debian", "fedora"):
            release, manager, *_ = DISTROS[name]
            self.system(release, manager)
            for npm, cargo in cases:
                with self.subTest(distro=name, npm=npm, cargo=cargo):
                    self.version_tool("npm", npm)
                    self.version_tool("cargo", cargo)
                    log.write_text("")
                    code, output = self.run_script("--sin-servicio")
                    self.assertEqual(code, 0, output)
                    self.assertEqual(log.read_text(), "")

                    code, output = self.run_script("--build", "--sin-servicio")
                    ready = npm == cargo == "ok"
                    self.assertEqual(code, 0 if ready else 1, output)
                    self.assertEqual("No falta nada" in output, ready)
                    self.assertNotIn("detalle interno", output)
                    if "missing" not in (npm, cargo):
                        self.assert_only_manager(output, None)
                    expected = []
                    for tool, state in (("npm", npm), ("cargo", cargo)):
                        if state == "missing":
                            self.assertIn(tool, output)
                            self.assertIn("rustup" if tool == "cargo" else "nodejs", output)
                        else:
                            expected.append(f"{tool} --version")
                        self.assertEqual(f"{tool} --version" in output, state == "broken", output)
                        if state == "broken":
                            self.assertIn("rust-toolchain.toml" if tool == "cargo" else "Ejecuta npm", output)
                    self.assertCountEqual(log.read_text().splitlines(), expected)

    def test_node_presente_pero_no_funciona(self):
        for tool in ("cc", "pkg-config", "npm", "cargo", "rustc"):
            self.tool(tool, "exit 0")
        self.tool("node", "exit 1")
        for name in ("fedora43", "omarchy"):
            with self.subTest(name):
                release, manager, *_ = DISTROS[name]
                self.system(release, manager)
                code, output = self.run_script("--build")
                self.assertEqual(code, 1, output)
                self.assertIn("node --version", output)
                self.assert_only_manager(output, None)

    def test_node_sin_version_valida(self):
        for tool in ("cc", "pkg-config", "npm", "cargo", "rustc"):
            self.tool(tool, "exit 0")
        for name in ("fedora43", "omarchy"):
            release, manager, *_ = DISTROS[name]
            self.system(release, manager)
            for version in ("", "v20.19.", "v22.12.bad", "v22.12.0extra"):
                with self.subTest(name=name, version=version):
                    self.tool("node", f"echo '{version}'")
                    code, output = self.run_script("--build")
                    self.assertEqual(code, 1, output)
                    self.assertIn("node --version", output)
                    self.assertNotIn("tienes ", output)
                    self.assertNotIn("https://nodejs.org", output)
                    self.assert_only_manager(output, None)

    def test_linux_desconocido_o_sin_metadatos_no_supone_gestor(self):
        self.libraries(())
        cases = {
            "sin metadatos": None,
            "vacío": "",
            "desconocido": 'ID=ejemplo\nPRETTY_NAME="Ejemplo Linux"\n',
            "RHEL no es Fedora": 'ID=rocky\nID_LIKE="rhel centos fedora"\n',
            "SteamOS es de solo lectura": "ID=steamos\nID_LIKE=arch\n",
            "MicroOS es de solo lectura": 'ID="opensuse-microos"\nID_LIKE="suse opensuse"\n',
        }
        for name, release in cases.items():
            with self.subTest(name):
                # Que haya un gestor instalado no basta para recomendarlo.
                self.system(release, *MANAGERS)
                code, output = self.run_script()
                self.assertEqual(code, 1)
                self.assert_only_manager(output, None)
                for library in LIBRARIES:
                    self.assertIn(library, output)
                self.assertIn("no hacen falta los paquetes de desarrollo", output)
                self.assertNotIn("Omarchy", output)

    def test_fedora_atomica_no_ofrece_dnf(self):
        self.system(FEDORA, "dnf")
        self.libraries(())
        (self.root / "run/ostree-booted").touch()
        _code, output = self.run_script()
        self.assert_only_manager(output, None)
        self.assertIn("no se cambia con un gestor de paquetes corriente", output)

    def test_derivada_avisa_de_que_los_nombres_pueden_cambiar(self):
        self.libraries(())
        self.system('ID=linuxmint\nID_LIKE="ubuntu debian"\n', "apt")
        _code, output = self.run_script()
        self.assert_only_manager(output, "apt")
        self.assertIn("algún nombre puede cambiar", output)

    def test_sin_el_gestor_esperado_no_hay_orden(self):
        self.libraries(())
        self.system(DEBIAN)
        _code, output = self.run_script()
        self.assert_only_manager(output, None)

    def test_os_release_no_se_ejecuta(self):
        mark = self.tmp / "marca"
        self.system(f"ID=$(>{mark})\nPRETTY_NAME=\"`>{mark}`\"\n")
        self.run_script()
        self.assertFalse(mark.exists())

    def test_glibc(self):
        self.system(DEBIAN, "apt")
        for version, valid in (("2.31", False), ("2.33", False), ("2.34", True), ("2.40", True)):
            with self.subTest(version):
                self.glibc(version)
                code, output = self.run_script()
                self.assertEqual(code, 0 if valid else 1)
                if not valid:
                    self.assertIn(f"tiene glibc {version} y el paquete de omaBOT necesita glibc 2.34", output)
                    self.assertIn("No cambies glibc por tu cuenta", output)
                    self.assert_only_manager(output, None)

    def test_glibc_antigua_no_impide_compilar(self):
        self.system(DEBIAN, "apt")
        self.glibc("2.31")
        _code, output = self.run_script("--build")
        self.assertNotIn("No puede arrancar aquí", output)

    def test_musl_no_es_una_biblioteca_ausente(self):
        self.system('ID=alpine\nPRETTY_NAME="Alpine Linux v3.22"\n')
        self.tool("getconf", "exit 1")
        self.tool("ldd", "echo 'musl libc (x86_64)' >&2; exit 1")
        self.libraries(())
        code, output = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("usa musl", output)
        self.assertIn("instalar bibliotecas no lo arregla", output)
        self.assertNotIn("Falta:", output)

    def test_una_biblioteca_de_32_bits_no_cuenta(self):
        self.system(FEDORA, "dnf")
        self.libraries(LIBRARIES, abi="libc6")
        code, output = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("libgtk-3.so.0", output)

    def test_servicio_de_usuario_no_disponible(self):
        self.tool("systemctl", "exit 1")
        for name, (release, manager, *_rest) in DISTROS.items():
            with self.subTest(name):
                self.system(release, manager)
                code, output = self.run_script()
                self.assertEqual(code, 1)
                self.assertIn("servicios de tu usuario no responden", output)
                self.assertIn("No falta ningún paquete", output)
                self.assertIn("--sin-servicio", output)
                self.assertNotIn("Falta:", output)
                self.assertEqual("sesión de Omarchy" in output, name == "omarchy")
                self.assertEqual(self.run_script("--sin-servicio")[0], 0)
                _code, message = self.run_script("--mensaje-sesion")
                self.assertEqual("Omarchy" in message, name == "omarchy")

    def test_sin_systemd(self):
        self.system(DEBIAN, "apt")
        (self.root / "run/systemd/system").rmdir()
        code, output = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("no es quien ha arrancado este sistema", output)
        (self.bin / "systemctl").unlink()
        code, output = self.run_script()
        self.assertEqual(code, 1)
        self.assertIn("no tiene systemd", output)
        self.assert_only_manager(output, None)

    def test_omarchy_antiguo_identificado_como_arch(self):
        self.system(ARCH, "pacman")
        (self.home / ".local/share/omarchy/bin").mkdir(parents=True)
        self.assertIn("Omarchy", self.run_script("--mensaje-sesion")[1])

    def test_opcion_desconocida(self):
        result = subprocess.run(
            [shutil.which("bash"), str(SCRIPT), "--otra"], capture_output=True, text=True, timeout=30
        )
        self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
