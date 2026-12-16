#!/usr/bin/env python3
"""Mide omabotd y omabot en release y dice qué ocupa más en el daemon (#108).

El perfil release quita los símbolos, y sin ellos no hay desglose. Por eso se mide un
build que los conserva y el tamaño que se distribuye sale de una copia pasada por `strip`:

    cargo build --locked --release --config 'profile.release.strip="debuginfo"' \\
      -p omabotd -p omabot-cli
    python3 scripts/tamano-binarios.py

Solo usa Python y binutils (`nm`, `size`, `strip`). Pasarse del presupuesto de
docs/rendimiento.md avisa, pero no es un error.
"""
import argparse
from collections import Counter
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
BUDGETS = ROOT / "docs" / "rendimiento.md"
MB = 1_000_000
DAEMON = "omabotd"
# Binario y su fila en la tabla de presupuestos.
BINARIES = ((DAEMON, "Binario del daemon"), ("omabot", "Binario de la CLI"))
NATIVE = "(C y ensamblador)"


def run(*command):
    return subprocess.run(
        [str(part) for part in command], check=True, capture_output=True, text=True,
        errors="replace", env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
    )


def budget(text, row):
    """Presupuesto en bytes de una fila de la tabla, o None si no tiene."""
    for line in text.splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) < 2 or cells[0] != row:
            continue
        if cells[1] == "Sin presupuesto":
            return None
        match = re.fullmatch(r"< (\d+(?:,\d+)?) MB", cells[1])
        if not match:
            raise ValueError(f"presupuesto ilegible en «{row}»: {cells[1]}")
        return round(float(match[1].replace(",", ".")) * MB)
    raise ValueError(f"falta la fila «{row}» en la tabla de presupuestos")


def sections(text):
    """Secciones que ocupan en el fichero, de mayor a menor (salida de `size -A -d`)."""
    found = []
    for line in text.splitlines():
        match = re.fullmatch(r"(\.\S+)\s+(\d+)\s+(\d+)", line.strip())
        # Sin dirección no se carga (símbolos, comentarios): `strip` lo quita.
        if match and int(match[3]) and match[1] not in (".bss", ".tbss", ".relro_padding"):
            found.append((match[1], int(match[2])))
    return sorted(found, key=lambda item: -item[1])


def functions(text):
    """(nombre, bytes) de cada función (salida de `nm -C -S`), sin repetir direcciones."""
    found = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([0-9a-f]+) ([0-9a-f]+) [tTwW] (.+)", line)
        if match:
            found.setdefault(match[1], (match[3], int(match[2], 16)))
    return list(found.values())


def crate(name):
    """Crate de una función. En `<T as Trait>::f` manda T, como en cargo-bloat."""
    if "::" not in name:
        return NATIVE
    name = re.sub(r"^(?:[<&*(\[]|(?:mut|const|dyn|unsafe|extern \"[^\"]*\"|for<[^>]*>) )+", "", name)
    match = re.match(r"([A-Za-z_]\w*)(?:\[[0-9a-f]+\])?::", name)
    return match[1] if match else "(otros)"


def mb(size):
    return f"{size / MB:.2f}".replace(".", ",") + " MB"


def stripped_size(path, directory):
    copy = Path(directory) / path.name
    run("strip", "--strip-all", "-o", copy, path)
    return copy.stat().st_size


def verdict(size, limit):
    if limit is None:
        return "sin presupuesto"
    if size < limit:
        return f"dentro del presupuesto (< {mb(limit)})"
    return f"AVISO: se pasa {mb(size - limit)} del presupuesto (< {mb(limit)})"


def table(title, rows, total, top):
    print(f"\n{title}")
    shown = rows[:top]
    if rows[top:]:
        shown.append((f"(los demás: {len(rows) - top})", sum(size for _, size in rows[top:])))
    for name, size in shown:
        percent = f"{100 * size / total:.1f}".replace(".", ",")
        print(f"  {mb(size):>9}  {percent:>5} %  {name}")


def breakdown(path, size, top):
    parts = sections(run("size", "-A", "-d", path).stdout)
    if not dict(parts).get(".text"):
        raise ValueError("la salida de `size` no se entiende: falta la sección .text")
    symbols = run("nm", "-C", "-S", path)
    code = functions(symbols.stdout)
    # Sin símbolos, `nm` acaba bien, no escribe nada y lo dice en stderr. Cualquier otro
    # resultado sin funciones es una medición fallida.
    stripped = not symbols.stdout.strip() and symbols.stderr.strip().endswith(": no symbols")
    if not code and not stripped:
        raise ValueError("la salida de `nm` no se entiende: no hay ninguna función")
    table("Secciones de omabotd (% del binario)", parts, size, 6)
    if not code:
        print("\nSin símbolos no hay desglose por crate. Compila con:")
        print("  --config 'profile.release.strip=\"debuginfo\"'")
        return
    crates = Counter()
    for name, length in code:
        crates[crate(name)] += length
    table("Código de omabotd por crate (% del código)", crates.most_common(), crates.total(), top)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Tamaño de los binarios release de omaBOT.")
    parser.add_argument("--dir", type=Path, default=ROOT / "target" / "release",
                        help="carpeta con los binarios (por defecto, target/release)")
    parser.add_argument("--top", type=int, default=12, help="crates que se muestran")
    args = parser.parse_args(argv)
    try:
        text = BUDGETS.read_text(encoding="utf-8")
        limits = {name: budget(text, row) for name, row in BINARIES}
        print("Tamaño de los binarios (sin símbolos, 1 MB = 1 000 000 bytes)")
        with tempfile.TemporaryDirectory(prefix="omabot-tamano-") as directory:
            sizes = {name: stripped_size(args.dir / name, directory) for name in limits}
        for name, size in sizes.items():
            print(f"  {name:<8} {mb(size):>9}  ({size} bytes)  {verdict(size, limits[name])}")
        breakdown(args.dir / DAEMON, sizes[DAEMON], args.top)
    except subprocess.CalledProcessError as error:
        print(f"error: {error.cmd[0]}: {error.stderr.strip()}", file=sys.stderr)
        return 1
    except (OSError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
