#!/usr/bin/env python3
"""Genera CHANGELOG.md con git y la biblioteca estándar, solo con los asuntos de los commits."""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

TAG = re.compile(r"^v[0-9]\S*$")
EMAIL = re.compile(r"[\w.%+-]+@[\w.-]+\.[^\W\d_]{2,}")


class ChangelogError(Exception):
    """Error con un mensaje apto para el log."""


def git(root: Path, *args: str) -> str:
    try:
        done = subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True, text=True, encoding="utf-8")
    except (OSError, subprocess.CalledProcessError, UnicodeDecodeError) as error:
        raise ChangelogError("Git no pudo leer el historial.") from error
    return done.stdout


def subjects(root: Path, *revisions: str) -> list[str]:
    lines = git(root, "log", "--no-merges", "--reverse", "--format=%s", *revisions, "--").splitlines()
    return [line[0].upper() + line[1:] for line in map(str.strip, lines) if line]


def generate(root: Path) -> str:
    if git(root, "rev-parse", "--is-shallow-repository").strip() != "false":
        raise ChangelogError("Falta historial: hace falta una copia completa del repositorio.")
    tags = [tag for tag in git(root, "tag", "--merged", "HEAD", "--sort=creatordate").splitlines() if TAG.match(tag)]
    sections = []
    previous: list[str] = []
    for tag in tags:
        sections.append((tag, subjects(root, f"refs/tags/{tag}", *previous)))
        previous.append(f"^refs/tags/{tag}")
    pending = subjects(root, "HEAD", *previous)
    if pending or not sections:
        sections.append(("Sin versión", pending))
    text = "# Cambios de omaBOT\n"
    for title, items in reversed(sections):
        text += f"\n## {title}\n\n" + "".join(f"- {item}\n" for item in items)
    # El CHANGELOG se publica dentro del paquete: el texto que coincide no se repite en el log.
    if EMAIL.search(text):
        raise ChangelogError("Un asunto o una etiqueta contiene texto con forma de correo.")
    return text


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        args.output.write_text(generate(Path(__file__).resolve().parent.parent), encoding="utf-8")
    except (ChangelogError, OSError) as error:
        print(f"No se pudo generar el CHANGELOG: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
