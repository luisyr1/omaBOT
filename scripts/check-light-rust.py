#!/usr/bin/env python3
"""Identifica los paquetes Rust modificados para el control ligero."""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path


def run(root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    try:
        return subprocess.run(args, cwd=root, check=False, capture_output=True)
    except OSError as error:
        return subprocess.CompletedProcess(args, 127, b"", os.fsencode(error))


def result(packages: list[str], reason: str, status: str = "ready") -> dict[str, object]:
    return {"packages": packages, "reason": reason, "status": status}


def changed_packages(root: Path) -> dict[str, object]:
    root = root.resolve()
    base = run(root, "git", "merge-base", "HEAD", "origin/main")
    if base.returncode:
        return result(
            [],
            "Resultado: no comprobado; Git no pudo determinar la base origin/main y lo decidirá la CI.",
            status="unverified",
        )

    diffs = (
        (
            "base→HEAD",
            (
                "git",
                "diff",
                "--no-renames",
                "--name-only",
                "-z",
                base.stdout.strip().decode(),
                "HEAD",
                "--",
            ),
        ),
        (
            "HEAD→índice",
            ("git", "diff", "--cached", "--no-renames", "--name-only", "-z", "HEAD", "--"),
        ),
        ("índice→árbol de trabajo", ("git", "diff", "--no-renames", "--name-only", "-z", "--")),
    )
    paths = set()
    for label, args in diffs:
        changed = run(root, *args)
        if changed.returncode:
            return result(
                [],
                f"Resultado: no comprobado; Git no pudo leer el diff {label} y lo decidirá la CI.",
                status="unverified",
            )
        paths.update(Path(os.fsdecode(path)) for path in changed.stdout.split(b"\0") if path)

    untracked = run(root, "git", "ls-files", "--others", "--exclude-standard", "-z")
    if untracked.returncode:
        return result(
            [],
            "Resultado: no comprobado; Git no pudo leer los ficheros nuevos y lo decidirá la CI.",
            status="unverified",
        )

    paths.update(Path(os.fsdecode(path)) for path in untracked.stdout.split(b"\0") if path)
    paths = sorted(paths)
    if not paths:
        return result([], "Sin paquetes Rust que comprobar.")

    broad_inputs = {Path("Cargo.toml"), Path("Cargo.lock"), Path("rust-toolchain.toml")}
    if any(path in broad_inputs for path in paths):
        return result(
            [],
            "Rust: lo comprueba la CI; cambió Cargo.toml, Cargo.lock o rust-toolchain.toml.",
            status="deferred",
        )

    rust_paths = [path for path in paths if path.suffix == ".rs" or path.name == "Cargo.toml"]
    if not rust_paths:
        return result([], "Sin paquetes Rust que comprobar.")

    def has_package_manifest_in_workspace(path: Path) -> bool:
        candidate = (root / path).parent
        while candidate != root:
            if (candidate / "Cargo.toml").is_file():
                return True
            if root not in candidate.parents:
                return False
            candidate = candidate.parent
        return False

    has_package_manifest = any(has_package_manifest_in_workspace(path) for path in rust_paths)
    if not has_package_manifest:
        return result(
            [],
            "Rust: lo comprueba la CI; los cambios pertenecían a un paquete eliminado del workspace.",
            status="deferred",
        )

    metadata = run(root, "cargo", "metadata", "--locked", "--no-deps", "--format-version", "1")
    if metadata.returncode:
        return result(
            [],
            "Resultado: no comprobado; Cargo no pudo leer el workspace sin cambiar el lockfile y lo decidirá la CI.",
            status="unverified",
        )
    try:
        package_data = json.loads(metadata.stdout)
        packages = package_data["packages"]
    except (json.JSONDecodeError, KeyError, TypeError):
        return result(
            [],
            "Resultado: no comprobado; no se pudo interpretar el workspace Rust y lo decidirá la CI.",
            status="unverified",
        )
    if not isinstance(packages, list) or not all(isinstance(package, dict) for package in packages):
        return result(
            [],
            "Resultado: no comprobado; Cargo devolvió un workspace no válido y lo decidirá la CI.",
            status="unverified",
        )

    roots: list[tuple[str, Path]] = []
    for package in packages:
        name = package.get("name")
        manifest_path = package.get("manifest_path")
        if not isinstance(name, str) or not isinstance(manifest_path, str):
            return result(
                [],
                "Resultado: no comprobado; Cargo devolvió un paquete sin manifest válido y lo decidirá la CI.",
                status="unverified",
            )
        roots.append((name, Path(manifest_path).parent.resolve()))

    touched = set()
    unmatched = []
    for relative in rust_paths:
        absolute = (root / relative).resolve()
        matched = False
        for name, package_root in roots:
            if absolute == package_root / "Cargo.toml" or absolute.is_relative_to(package_root):
                touched.add(name)
                matched = True
        if not matched:
            unmatched.append(relative)

    selected = sorted(touched)
    if unmatched and selected:
        return result(
            selected,
            "Clippy se limita a paquetes modificados; los ficheros de paquetes que ya no están en el workspace quedan para la CI.",
        )
    if selected:
        return result(
            selected,
            "Clippy se limita a paquetes modificados; la CI comprueba los consumidores de dependencias internas y el resto del workspace.",
        )
    if unmatched:
        return result(
            [],
            "Rust: lo comprueba la CI; los ficheros modificados pertenecían a paquetes eliminados del workspace.",
            status="deferred",
        )
    return result([], "Sin paquetes Rust que comprobar.")


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    print(json.dumps(changed_packages(root), ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
