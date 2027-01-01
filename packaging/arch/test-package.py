"""Comprueba el contenido de omabot-git sin compilar, instalar ni arrancar nada."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def check_engines(metadata):
    packages = {"depend": set(), "makedepend": set(), "optdepend": set()}
    for line in metadata:
        field, _, value = line.partition(" = ")
        if field in packages:
            # Ignora la restricción de versión y la descripción opcional.
            packages[field].add(re.split(r"[<>=:]", value, maxsplit=1)[0])
    for engine in ("claude-code", "openai-codex", "ollama"):
        for field in ("depend", "makedepend"):
            if engine in packages[field]:
                raise SystemExit(f"El motor {engine} no debe figurar en {field}")
        if engine not in packages["optdepend"]:
            raise SystemExit(f"Falta el motor opcional {engine} en optdepend")


def unit_lines(lines):
    # En systemd los comentarios intermedios no terminan una continuación.
    pending = ""
    for line in lines:
        if line.lstrip().startswith(("#", ";")):
            continue
        trailing = len(line) - len(line.rstrip("\\"))
        if trailing % 2:
            pending += line[:-1] + " "
            continue
        yield pending + line
        pending = ""
    if pending:
        raise SystemExit("Continuación sin terminar en la unidad de usuario")


def check_launcher(file, section, key, binary, inventory):
    commands = []
    current = None
    lines = file.read_text().splitlines()
    for line in unit_lines(lines) if key == "ExecStart" else lines:
        line = line.strip()
        if line.startswith("["):
            current = line
        field, sep, value = line.partition("=")
        if current == section and sep and field.strip() == key:
            commands.append(value.split())

    if len(commands) != 1 or not commands[0]:
        raise SystemExit(f"Se esperaba un único {key} con comando en {file.name} {section}")
    command = commands[0][0]
    # El escritorio busca el nombre simple en PATH. Solo cuenta el bin del paquete.
    if key == "Exec" and "/" not in command:
        command = f"/usr/bin/{command}"
    target = Path("usr/bin") / binary
    if command != f"/{target}" or target not in inventory:
        raise SystemExit(f"{file.name}: {key} apunta a {command}, se esperaba /{target} en el paquete")


root = Path(__file__).resolve().parents[2]
with tempfile.TemporaryDirectory(prefix="omabot-arch-") as directory:
    work = Path(directory).resolve()
    src = work / "src/omabot"
    out = work / "out"
    env = dict(HOME=str(work), PATH="/usr/bin:/bin", LC_ALL="C", PACMAN="/usr/bin/true",
               TMPDIR=str(work), PKGDEST=str(work), XDG_CONFIG_HOME=str(work))

    def run(*args):
        subprocess.run(args, cwd=work, env=env, check=True)

    shutil.copyfile(root / "packaging/arch/PKGBUILD", work / "PKGBUILD")
    expected = {}
    for binary in ("omabot", "omabotd", "omabot-desktop"):
        expected[f"bin/{binary}"] = f"binario ficticio {binary}".encode()
        target = src / "target/release" / binary
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(expected[f"bin/{binary}"])

    def resource(origin, destination):
        target = src / origin
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / origin, target)
        expected[destination] = target.read_bytes()

    for name in ("LICENSE", "NOTICE"):
        resource(name, f"share/licenses/omabot-git/{name}")
    desktop = "share/applications/omabot.desktop"
    resource("packaging/desktop/omabot.desktop", desktop)
    resource("packaging/polkit/es.omabot.policy", "share/polkit-1/actions/es.omabot.policy")
    unit = "lib/systemd/user/omabotd.service"
    resource("packaging/systemd/omabotd.service", unit)
    expected[unit] = expected[unit].replace(b"ExecStart=%h/.local/bin/", b"ExecStart=/usr/bin/")
    icons = "apps/desktop/src-tauri/icons"
    theme = "share/icons/hicolor"
    for size in (32, 64, 128, 256, 512):
        name = {256: "128x128@2x", 512: "icon"}.get(size, f"{size}x{size}")
        resource(f"{icons}/{name}.png", f"{theme}/{size}x{size}/apps/omabot.png")
    resource(f"{icons}/icon.svg", f"{theme}/scalable/apps/omabot.svg")

    # Comprueba la receta incluso si el archivo generado omite makedepend.
    recipe = subprocess.check_output(
        ["bash", "-ec", r'''
            source ./PKGBUILD
            printf 'depend = %s\n' "${depends[@]}" "${depends_x86_64[@]}"
            printf 'makedepend = %s\n' "${makedepends[@]}" "${makedepends_x86_64[@]}"
            printf 'optdepend = %s\n' "${optdepends[@]}" "${optdepends_x86_64[@]}"
        '''],
        cwd=work, env=env, text=True,
    ).splitlines()
    check_engines(recipe)
    if "depend = webkit2gtk-4.1" not in recipe:
        raise SystemExit("Falta en depends: webkit2gtk-4.1")

    out.mkdir()
    if shutil.which("makepkg", path=env["PATH"]) and os.getuid() != 0 and os.uname().machine == "x86_64":
        run("makepkg", "--repackage", "--nodeps", "--nosign")
        archive, = work.glob("omabot-git-*.pkg.tar*")
        run("bsdtar", "-xf", archive, "-C", out)
        metadata = (out / ".PKGINFO").read_text().splitlines()
        for field in ("pkgname = omabot-git", "license = Apache-2.0",
                      "depend = git", "depend = webkit2gtk-4.1"):
            if field not in metadata:
                raise SystemExit(f"Falta en .PKGINFO: {field}")
        check_engines(metadata)
        for name in (".BUILDINFO", ".MTREE", ".PKGINFO"):
            (out / name).unlink()
    else:
        print("Se comprueban depends y package() con Bash. No se genera el paquete.")
        run("bash", "-ec", 'srcdir=$PWD/src; pkgdir=$PWD/out; source ./PKGBUILD; package')

    actual = {p.relative_to(out) for p in out.rglob("*") if p.is_symlink() or not p.is_dir()}
    wanted = {Path("usr") / name for name in expected}
    if actual != wanted:
        raise SystemExit(f"Diferencias en el inventario: {actual ^ wanted}")
    for name, content in expected.items():
        file = out / "usr" / name
        mode = 0o755 if name.startswith("bin/") else 0o644
        if file.is_symlink() or file.stat().st_mode & 0o7777 != mode or file.read_bytes() != content:
            raise SystemExit(f"Contenido o permisos incorrectos en {name}")
    check_launcher(out / "usr" / desktop, "[Desktop Entry]", "Exec", "omabot-desktop", actual)
    check_launcher(out / "usr" / unit, "[Service]", "ExecStart", "omabotd", actual)
    if shutil.which("desktop-file-validate", path=env["PATH"]):
        run("desktop-file-validate", out / "usr" / desktop)
    print(f"Contenido y permisos correctos en {len(expected)} archivos.")
