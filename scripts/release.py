#!/usr/bin/env python3
"""Validación y empaquetado local del proceso de release de omaBOT."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SEMVER = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-((?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
    r"(?:\.(?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*))*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)
BINARIES = ("omabot", "omabotd", "omabot-desktop")
ASSETS = (
    "scripts/install.sh",
    "scripts/base-datos.py",
    "scripts/entorno-linux.sh",
    "packaging/desktop/install-links.sh",
    "packaging/desktop/install-links.py",
    "packaging/desktop/omabot.desktop",
    "packaging/systemd/omabotd.service",
    "packaging/systemd/restore-install-backup.py",
    "LICENSE",
    "CHANGELOG.md",
    *(f"apps/desktop/src-tauri/icons/{name}" for name in (
        "icon.svg", "32x32.png", "64x64.png", "128x128.png", "128x128@2x.png", "icon.png"
    )),
)
EXECUTABLES = {*BINARIES, "install.sh", "scripts/entorno-linux.sh", "packaging/desktop/install-links.sh"}


def archive_path(relative: str) -> str:
    return "install.sh" if relative == "scripts/install.sh" else relative


class ReleaseError(Exception):
    """Error de entrada o de preparación con un mensaje apto para el log."""


def workspace_version(root: Path = ROOT) -> str:
    try:
        cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
        versions = {
            cargo["workspace"]["package"]["version"],
            json.loads((root / "apps/desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"],
            json.loads((root / "apps/desktop/package.json").read_text(encoding="utf-8"))["version"],
        }
    except (OSError, KeyError, TypeError, json.JSONDecodeError, tomllib.TOMLDecodeError) as error:
        raise ReleaseError("No se pudieron leer las tres versiones del workspace.") from error
    if len(versions) != 1:
        raise ReleaseError("Cargo.toml, tauri.conf.json y package.json deben tener la misma versión.")
    version = versions.pop()
    if not isinstance(version, str) or not SEMVER.fullmatch(version):
        raise ReleaseError("La versión del workspace no es SemVer válido.")
    return version


def checked_tag(tag: str, root: Path = ROOT) -> str:
    if not tag.startswith("v") or not SEMVER.fullmatch(tag[1:]):
        raise ReleaseError("La etiqueta debe ser v seguida de una versión SemVer válida.")
    version = workspace_version(root)
    if tag != f"v{version}":
        raise ReleaseError("La etiqueta y las tres versiones del workspace no coinciden.")
    return version


def required_file(path: Path) -> None:
    if not path.is_file() or path.is_symlink():
        raise ReleaseError(f"Falta un fichero requerido: {path.name}.")


def package(version: str, target: Path, output: Path, root: Path = ROOT) -> tuple[Path, Path]:
    if not SEMVER.fullmatch(version):
        raise ReleaseError("La versión de salida no es SemVer válida.")
    files = [target / name for name in BINARIES]
    files.extend(root / name for name in ASSETS)
    for path in files:
        required_file(path)
    changelog = (root / "CHANGELOG.md").read_bytes()
    if not changelog.strip():
        raise ReleaseError("CHANGELOG.md está vacío.")

    output.mkdir(parents=True, exist_ok=True)
    package_name = f"omabot-{version}-linux-x86_64"
    archive = output / f"{package_name}.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        for path in files:
            if path.parent == target:
                relative = path.name
            else:
                relative = archive_path(path.relative_to(root).as_posix())
            archive_name = f"{package_name}/{relative}"
            mode = 0o755 if relative in EXECUTABLES else 0o644
            info = tar.gettarinfo(str(path), arcname=archive_name)
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            info.mtime = 0
            info.mode = mode
            with path.open("rb") as source:
                tar.addfile(info, source)

    (output / "CHANGELOG.md").write_bytes(changelog)
    checksums = [
        (hashlib.sha256(archive.read_bytes()).hexdigest(), archive.name),
        (hashlib.sha256(changelog).hexdigest(), "CHANGELOG.md"),
    ]
    sums = output / "SHA256SUMS"
    sums.write_text("".join(f"{digest}  {name}\n" for digest, name in checksums), encoding="ascii")
    return archive, sums


def verify_sums(directory: Path, expected_files: set[str] | None = None) -> None:
    sums = directory / "SHA256SUMS"
    required_file(sums)
    try:
        entries = sums.read_text(encoding="ascii").splitlines()
    except UnicodeDecodeError as error:
        raise ReleaseError("SHA256SUMS tiene un formato inválido.") from error
    if not entries:
        raise ReleaseError("SHA256SUMS está vacío.")
    seen: set[str] = set()
    for entry in entries:
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._+-]+)", entry)
        if not match:
            raise ReleaseError("SHA256SUMS tiene un formato inválido.")
        expected, name = match.groups()
        if name in seen:
            raise ReleaseError("SHA256SUMS repite un fichero.")
        seen.add(name)
        path = directory / name
        required_file(path)
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise ReleaseError(f"La suma no coincide: {name}.")
    if expected_files is not None and seen != expected_files:
        raise ReleaseError("SHA256SUMS no contiene exactamente los artefactos esperados.")


def read_packaged_changelog(archive: Path, version: str) -> bytes:
    member_name = f"omabot-{version}-linux-x86_64/CHANGELOG.md"
    try:
        with tarfile.open(archive, "r:gz") as tar:
            member = tar.getmember(member_name)
            if not member.isfile():
                raise ReleaseError("El CHANGELOG del paquete no es un fichero regular.")
            source = tar.extractfile(member)
            if source is None:
                raise ReleaseError("No se pudo leer el CHANGELOG del paquete.")
            changelog = source.read()
            if not changelog.strip():
                raise ReleaseError("El CHANGELOG del paquete está vacío.")
            prefix = f"omabot-{version}-linux-x86_64/"
            expected = {*BINARIES, *(archive_path(path) for path in ASSETS)}
            members = tar.getmembers()
            names = [item.name for item in members]
            if any(any(ord(char) < 32 or ord(char) == 127 for char in name) for name in names):
                raise ReleaseError("El tarball contiene caracteres de control en una ruta.")
            paths = set(names)
            if any("/".join(name.split("/")[:i]) in paths
                   for name in names for i in range(1, len(name.split("/")))):
                raise ReleaseError("El tarball contiene una ruta que es fichero y carpeta.")
            if len(members) != len(expected) or {item.name for item in members} != {
                prefix + name for name in expected
            }:
                raise ReleaseError("El tarball no contiene exactamente los archivos de instalación esperados.")
            for item in members:
                mode = 0o755 if item.name.removeprefix(prefix) in EXECUTABLES else 0o644
                if not item.isfile() or item.mode != mode or not item.size:
                    raise ReleaseError(f"Archivo de instalación inválido: {item.name}.")
            return changelog
    except (OSError, KeyError, tarfile.TarError) as error:
        raise ReleaseError("El tarball no contiene un CHANGELOG válido.") from error


def verify_package(directory: Path, tag: str, root: Path = ROOT) -> None:
    version = checked_tag(tag, root)
    archive_name = f"omabot-{version}-linux-x86_64.tar.gz"
    expected_names = {archive_name, "SHA256SUMS", "CHANGELOG.md"}
    try:
        actual_names = {path.name for path in directory.iterdir()}
    except OSError as error:
        raise ReleaseError("No se pudo leer la carpeta del paquete.") from error
    if actual_names != expected_names:
        raise ReleaseError("El paquete debe contener exactamente el tarball esperado, SHA256SUMS y CHANGELOG.md.")
    archive = directory / archive_name
    changelog_file = directory / "CHANGELOG.md"
    for path in (archive, directory / "SHA256SUMS", changelog_file):
        required_file(path)
    verify_sums(directory, {archive_name, "CHANGELOG.md"})
    changelog_bytes = changelog_file.read_bytes()
    packaged_changelog = read_packaged_changelog(archive, version)
    if packaged_changelog != changelog_bytes:
        raise ReleaseError("CHANGELOG.md no coincide byte a byte con el incluido en el tarball.")
    try:
        changelog = changelog_bytes.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ReleaseError("CHANGELOG.md del paquete no es UTF-8 válido.") from error
    if not changelog.strip():
        raise ReleaseError("CHANGELOG.md del paquete está vacío.")


def input_tag() -> str | None:
    tag = os.environ.get("OMABOT_RELEASE_TAG")
    if tag is not None:
        return tag
    event_path = os.environ.get("GITHUB_EVENT_PATH")
    if not event_path:
        return None
    try:
        event = json.loads(Path(event_path).read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        return None
    inputs = event.get("inputs") if isinstance(event, dict) else None
    tag = inputs.get("tag") if isinstance(inputs, dict) else None
    return tag if isinstance(tag, str) else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    default_tag = input_tag()
    check = subparsers.add_parser("check", help="Comprueba las versiones y la etiqueta.")
    check.add_argument("--tag", default=default_tag)
    check.add_argument("--root", type=Path, default=ROOT)
    build = subparsers.add_parser("package", help="Prepara tarball y SHA256SUMS.")
    build.add_argument("--tag", default=default_tag)
    build.add_argument("--target", type=Path, default=ROOT / "target/release")
    build.add_argument("--output", type=Path, default=ROOT / "dist")
    build.add_argument("--root", type=Path, default=ROOT)
    verify = subparsers.add_parser("verify-package", help="Comprueba los artefactos y sus sumas.")
    verify.add_argument("directory", type=Path, nargs="?", default=Path.cwd())
    verify.add_argument("--tag", default=default_tag)
    verify.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    try:
        if args.command in ("check", "package", "verify-package") and not args.tag:
            raise ReleaseError("Falta la etiqueta de entrada.")
        if args.command == "check":
            print(f"Versión comprobada: {checked_tag(args.tag, args.root)}")
        elif args.command == "package":
            version = checked_tag(args.tag, args.root)
            archive, sums = package(version, args.target, args.output, args.root)
            print(f"Paquete preparado: {archive.name}; SHA256SUMS")
        elif args.command == "verify-package":
            verify_package(args.directory, args.tag, args.root)
            print("Paquete y SHA256SUMS verificados.")
    except (ReleaseError, OSError) as error:
        print(f"Error de release: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
