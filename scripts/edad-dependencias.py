#!/usr/bin/env python3
"""Comprueba la fecha de publicación de las versiones nuevas de ambos lockfiles."""

import argparse
from datetime import datetime, timezone
from functools import cache
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
from urllib.error import HTTPError, URLError
from urllib.parse import quote, unquote
from urllib.request import Request, urlopen

DAY = 86400
ROOT = Path(__file__).resolve().parent.parent
NPM = "https://registry.npmjs.org/"
CRATES_IO = {
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
}
LOCKS = ("Cargo.lock", "apps/desktop/package-lock.json")
# Versiones exactas que la persona ha aceptado antes de cumplir la edad mínima, por ser el
# arreglo de un aviso de seguridad. Cada una caduca cuando ya habría cumplido el plazo.
# RUSTSEC-2026-0740 y RUSTSEC-2026-0724: zbus 6.10.0 y las piezas que exige.
EXCEPTIONS = {
    ("crates.io", name, version): datetime(2027, 1, 6, tzinfo=timezone.utc)
    for name, version in (
        ("zbus", "6.10.0"),
        ("zbus_macros", "6.10.0"),
        ("zbus_utils", "6.2.1"),
        ("zocket", "0.2.3"),
        ("zruntime", "0.3.1"),
    )
}


class Unavailable(Exception):
    """El registro no ha respondido por un problema transitorio."""


def cargo_versions(raw):
    return {
        ("crates.io", p["name"], p["version"], "publico" if p["source"] in CRATES_IO else "otro:" + p["source"])
        for p in tomllib.loads(raw)["package"]
        if "source" in p
    }


def npm_versions(raw):
    lock = json.loads(raw)
    if lock["lockfileVersion"] not in (2, 3):
        raise ValueError("se necesita un package-lock.json v2 o v3")
    result = set()
    for path, p in lock["packages"].items():
        if not path or p.get("link") or not path.startswith("node_modules/"):
            continue
        name = p.get("name", path.rsplit("node_modules/", 1)[-1])
        version = p.get("version", "?")
        tarball = f"{NPM}{name}/-/{name.rsplit('/', 1)[-1]}-{version}.tgz"
        source = "publico" if unquote(p.get("resolved", "")) == tarball and version != "?" else "otro:" + p.get("resolved", "")
        result.add(("npm", name, version, source))
    return result


@cache
def registry_json(url):
    request = Request(url, headers={"Accept": "application/json", "User-Agent": "omaBOT/1.0 (dependency age check)"})
    try:
        with urlopen(request, timeout=5) as response:
            return json.load(response)
    except HTTPError as err:
        if err.code in (408, 429) or 500 <= err.code < 600:
            raise Unavailable(f"HTTP {err.code}") from err
        raise ValueError(f"HTTP {err.code}") from err
    except (URLError, OSError, http.client.HTTPException) as err:
        raise Unavailable(type(err).__name__) from err


def parse_date(raw):
    date = datetime.fromisoformat(raw.replace("Z", "+00:00"))
    if date.tzinfo is None:
        raise ValueError("fecha de publicación sin zona horaria")
    return date


def publication(dep, cache_dir, fetch):
    registry, name, version, source = dep
    if source != "publico":
        raise ValueError("el origen no es un artefacto del registro público")
    key = sha256(json.dumps(dep).encode()).hexdigest()
    path = cache_dir / key
    try:
        return parse_date(path.read_text(encoding="utf-8").strip())
    except (OSError, ValueError):
        pass
    if registry == "crates.io":
        url = f"https://crates.io/api/v1/crates/{quote(name, safe='')}/{quote(version, safe='')}"
        entry = fetch(url)["version"]
        if (entry["crate"], entry["num"]) != (name, version):
            raise ValueError("la API devolvió otra versión")
        date = parse_date(entry["created_at"])
    else:
        date = parse_date(fetch(NPM + quote(name, safe=""))["time"][version])
    # Solo se conserva la fecha de esta versión, no la respuesta del registro.
    try:
        cache_dir.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(mode="w", dir=cache_dir, delete=False) as tmp:
            tmp_path = Path(tmp.name)
            try:
                tmp.write(date.isoformat() + "\n")
                tmp.close()
                tmp_path.replace(path)
            finally:
                tmp_path.unlink(missing_ok=True)
    except OSError:
        print("Aviso: no se pudo guardar la caché de fechas.", file=sys.stderr)
    return date


def review(added, days, strict, cache_dir, fetch=registry_json, now=None):
    now = now or datetime.now(timezone.utc)
    errors = pending = 0
    for dep in sorted(added):
        registry, name, version, _ = dep
        label = f"{registry} {name}@{version}"
        try:
            date = publication(dep, cache_dir, fetch)
        except Unavailable as err:
            pending += 1
            print(f"{'Error' if strict else 'Aviso'}: {label}: registro no disponible ({err}).", file=sys.stderr)
        except (AttributeError, KeyError, TypeError, ValueError):
            errors += 1
            print(f"Error: {label}: no se pudo verificar la fecha de esta versión en el registro público.", file=sys.stderr)
        else:
            age = (now - date).total_seconds() / DAY
            until = EXCEPTIONS.get((registry, name, version))
            if age < days and until and now < until:
                print(f"Excepción: {label}: {age:.2f} días, aceptada hasta el {until.date().isoformat()}.")
            elif age < days:
                errors += 1
                print(f"Error: {label}: publicado el {date.isoformat()} ({age:.2f} días). "
                      f"Se requieren {days} días completos. Usa una versión anterior o espera.", file=sys.stderr)
    if errors or (strict and pending):
        return 1
    print(f"Edad de dependencias: {len(added) - pending} versiones nuevas verificadas, {pending} sin verificar.")
    return 0


def git(*args):
    return subprocess.check_output(["git", "-C", str(ROOT), *args], text=True, stderr=subprocess.DEVNULL)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="origin/main", help="revisión de referencia")
    parser.add_argument("--days", type=int, default=os.environ.get("OMABOT_MIN_DEP_AGE_DAYS", "7"),
                        help="días completos de antigüedad (por defecto, 7)")
    parser.add_argument("--ci", action="store_true", help="falla si no se puede verificar la base o consultar el registro")
    default_cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "omabot-check" / "edad"
    parser.add_argument("--cache", type=Path, default=default_cache, help="directorio de caché de fechas")
    args = parser.parse_args()
    if args.days < 1:
        parser.error("la edad mínima debe ser al menos un día")
    strict = args.ci or os.environ.get("CI", "").lower() in {"1", "true"}
    try:
        base = git("rev-parse", "--verify", "--end-of-options", args.base + "^{commit}").strip()
    except subprocess.CalledProcessError:
        print(f"{'Error' if strict else 'Aviso'}: falta la base Git para comprobar la edad de las dependencias.", file=sys.stderr)
        return int(strict)
    added = set()
    try:
        for path, versions in zip(LOCKS, (cargo_versions, npm_versions)):
            before = git("show", f"{base}:{path}")
            after = (ROOT / path).read_text(encoding="utf-8")
            if before != after:
                added.update(versions(after) - versions(before))
    except (OSError, subprocess.CalledProcessError, KeyError, TypeError, ValueError) as err:
        print(f"Error: no se pudo comparar {path} con la base ({type(err).__name__}).", file=sys.stderr)
        return 1
    return review(added, args.days, strict, args.cache)


if __name__ == "__main__":
    sys.exit(main())
