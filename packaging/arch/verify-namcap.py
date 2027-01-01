"""Valida la receta y un artefacto concreto con namcap, sin construir el paquete."""

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path


def command(args, run, cwd=None):
    try:
        return run(args, capture_output=True, text=True, check=False,
                   env={**os.environ, "LC_ALL": "C"}, cwd=cwd)
    except OSError as error:
        raise SystemExit(f"No se pudo ejecutar {args[0]} para {args[-1]}: {error}") from error


def verify(namcap, recipe, package, run=subprocess.run):
    for path in (recipe, package):
        result = command([namcap, str(path)], run)
        output = (result.stdout + result.stderr).strip()
        if result.returncode:
            raise SystemExit(f"namcap falló para {path.name} (código {result.returncode}): {output}")
        if output:
            raise SystemExit(f"namcap encontró avisos o errores en {path.name}: {output}")


def package_from_list(output):
    candidates = [Path(line) for line in output.splitlines()
                  if re.fullmatch(r"omabot-git-(?!debug-).+\.pkg\.tar(?:\.[A-Za-z0-9]+)?",
                                  Path(line).name)]
    if len(candidates) != 1:
        raise SystemExit(f"Se esperaba un paquete principal; encontrados: {len(candidates)}")
    return candidates[0]


def verify_inventory(package, run=subprocess.run):
    result = command(["bsdtar", "-tvf", str(package)], run)
    if result.returncode or result.stderr.strip():
        raise SystemExit(f"No se pudo leer {package.name}: {(result.stderr or result.stdout).strip()}")
    files = {f"usr/bin/{name}": "-rwxr-xr-x" for name in ("omabot", "omabotd", "omabot-desktop")}
    files.update({f"usr/share/licenses/omabot-git/{name}": "-rw-r--r--" for name in ("LICENSE", "NOTICE")})
    files.update({name: "-rw-r--r--" for name in (
        "usr/share/applications/omabot.desktop", "usr/lib/systemd/user/omabotd.service",
        "usr/share/polkit-1/actions/es.omabot.policy",
        "usr/share/icons/hicolor/scalable/apps/omabot.svg", ".BUILDINFO", ".MTREE", ".PKGINFO")})
    files.update({f"usr/share/icons/hicolor/{size}/apps/omabot.png": "-rw-r--r--"
                  for size in ("32x32", "64x64", "128x128", "256x256", "512x512")})
    seen = set()
    for line in result.stdout.splitlines():
        # La salida detallada de libarchive termina en la ruta; se exige un formato reconocible.
        match = re.fullmatch(r"([bcdlps-][rwxStTs-]{9})\s+\d+\s+\S+\s+\S+\s+\d+\s+\S+\s+\d+\s+[\d:]+\s+(.+)", line)
        if not match:
            raise SystemExit(f"Entrada de bsdtar no reconocida: {line}")
        mode, name = match.groups()
        while name.startswith("./"):
            name = name[2:]
        if name in seen:
            raise SystemExit(f"Entrada duplicada en {package.name}: {name}")
        seen.add(name)
        if mode.startswith("d") and (name in ("", ".") or
                                     name.endswith("/") and any(path.startswith(name) for path in files)):
            continue
        if name not in files or mode != files[name]:
            raise SystemExit(f"Entrada o permisos incorrectos en {package.name}: {name} ({mode})")
    missing = files.keys() - seen
    if missing:
        raise SystemExit(f"Inventario incompleto en {package.name}: {sorted(missing)}")


def main(args=None, which=shutil.which, run=subprocess.run):
    args = sys.argv[1:] if args is None else args
    if len(args) != 2:
        raise SystemExit("Uso: verify-namcap.py PKGBUILD PAQUETE|--from-makepkg")
    recipe = Path(args[0])
    if recipe.name != "PKGBUILD" or recipe.is_symlink() or not recipe.is_file():
        raise SystemExit("Se necesita un archivo de receta llamado PKGBUILD que no sea un enlace simbólico")
    recipe = recipe.resolve()
    if args[1] == "--from-makepkg":
        result = command(["makepkg", "--packagelist"], run, cwd=recipe.parent)
        if result.returncode:
            raise SystemExit(f"makepkg --packagelist falló: {result.stderr.strip()}")
        package = package_from_list(result.stdout)
        if not package.is_absolute():
            package = recipe.parent / package
    else:
        package = Path(args[1])
    if not package.is_file():
        raise SystemExit("Falta el paquete indicado")
    if recipe.samefile(package):
        raise SystemExit("La receta y el paquete son el mismo archivo")
    package = package.resolve()
    namcap = which("namcap")
    if not namcap:
        raise SystemExit("No está disponible namcap; no se puede validar")
    verify(namcap, recipe, package, run)
    verify_inventory(package, run)
    print(f"namcap e inventario correctos: {recipe.name} y {package.name}")


if __name__ == "__main__":
    main()
