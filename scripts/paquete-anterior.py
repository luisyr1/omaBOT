#!/usr/bin/env python3
"""Busca un paquete de la rama con compilación e instalaciones limpias verificadas."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


MATRIZ = {f"Probar en {s}" for s in ("Arch", "Debian 12", "Ubuntu 24.04", "Fedora")}
PASOS = {
    "Descargar el paquete",
    "Preparar los usuarios y las bibliotecas",
    "Instalación limpia con los permisos habituales de Ubuntu",
    "Instalación limpia con permisos estrictos",
    "Rechazo de una carpeta compartida y reintento",
}
VALIDACION = "Validar base para actualizaciones"


def gh(*args):
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout


def paginas(endpoint):
    return json.loads(gh("api", "--paginate", "--slurp", endpoint))


def base_validada(paginas_trabajos, exigir_validacion=True):
    trabajos = [job for pagina in paginas_trabajos for job in pagina["jobs"]]
    def corresponde(nombre, esperado):
        return nombre == esperado or (esperado in MATRIZ and nombre.startswith(esperado + " ("))

    requeridos = MATRIZ | {"Compilar", "Servicio real en Ubuntu"}
    if exigir_validacion:
        requeridos.add(VALIDACION)
    if any(sum(corresponde(job["name"], nombre) for job in trabajos) != 1 for nombre in requeridos):
        return False
    for job in trabajos:
        if any(corresponde(job["name"], nombre) for nombre in MATRIZ | {"Compilar", VALIDACION}) and job["conclusion"] != "success":
            if not exigir_validacion and job["name"] == VALIDACION:
                continue
            return False
        if job["name"] == "Servicio real en Ubuntu":
            pasos = job["steps"]
            if any(sum(p["name"] == nombre and p["conclusion"] == "success" for p in pasos) != 1
                   for nombre in PASOS):
                return False
    return True


def descargar(destino):
    repo = os.environ["GITHUB_REPOSITORY"]
    ejecucion = os.environ["GITHUB_RUN_ID"]
    numero_actual = int(os.environ["GITHUB_RUN_NUMBER"])
    ids = json.loads(gh("run", "list", "-R", repo, "--workflow", os.environ["GITHUB_WORKFLOW"],
                        "--branch", os.environ["GITHUB_REF_NAME"], "--status", "completed",
                        "--limit", "20", "--json", "databaseId,number"))
    destino.mkdir(exist_ok=True)
    for run in ids:
        run_id = str(run["databaseId"])
        if run_id == ejecucion or run["number"] >= numero_actual:
            continue
        trabajos = paginas(f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100")
        if not base_validada(trabajos):
            continue
        artefactos = [a for pagina in paginas(f"repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100")
                      for a in pagina["artifacts"] if a["name"] == "omabot-linux-x86_64" and not a["expired"]]
        if len(artefactos) != 1:
            continue
        # No dejar archivos parciales que puedan confundirse con un paquete descargado.
        with tempfile.TemporaryDirectory() as temporal:
            gh("run", "download", run_id, "-R", repo, "-n", "omabot-linux-x86_64", "-D", temporal)
            carpeta = Path(temporal)
            archivos = list(carpeta.glob("omabot-*-linux-x86_64.tar.gz"))
            if len(archivos) != 1:
                raise ValueError("El artefacto anterior no contiene exactamente un paquete Linux")
            lineas = (carpeta / "SHA256SUMS").read_text().splitlines()
            entradas = [re.fullmatch(r"[0-9a-f]{64}  ([^/]+)", linea) for linea in lineas]
            if any(entrada is None for entrada in entradas) or {e[1] for e in entradas} != {
                archivos[0].name, "CHANGELOG.md"
            } or len(entradas) != 2:
                raise ValueError("SHA256SUMS no identifica exactamente el paquete y el changelog")
            subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=carpeta, check=True)
            for fichero in carpeta.iterdir():
                if not fichero.is_file():
                    raise ValueError("El artefacto anterior contiene una ruta inesperada")
                shutil.copy2(fichero, destino / fichero.name)
        return
    raise ValueError("No se encontró el último paquete correcto para probar la actualización")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--validar"]:
            repo = os.environ["GITHUB_REPOSITORY"]
            run_id = os.environ["GITHUB_RUN_ID"]
            if not base_validada(paginas(f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100"), False):
                raise ValueError("La compilación o las instalaciones limpias no se han acreditado")
        elif not sys.argv[1:]:
            descargar(Path("anterior"))
            Path("anterior.validado").touch()
        else:
            raise ValueError("Argumentos no admitidos")
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        print(f"::error::No se pudo obtener el paquete anterior validado: {error}", file=sys.stderr)
        sys.exit(1)
