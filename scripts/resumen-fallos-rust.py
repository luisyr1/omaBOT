#!/usr/bin/env python3
# Resumen de las pruebas Rust fallidas para el final de scripts/check.sh:
# nombre de cada prueba y su primer mensaje de error, acotados en líneas.
# Uso: resumen-fallos-rust.py REGISTRO
# Solo lee el registro (pruebas-rust.log); no compila ni ejecuta nada.
import re
import sys
from pathlib import Path

MAX_PRUEBAS = 20
MAX_LINEAS = 40
MAX_MENSAJE = 200

ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
CABECERA = re.compile(r"^---- (.+) stdout ----$")
FALLIDA = re.compile(r"^test (.+?) \.\.\. FAILED$")
PANICO = re.compile(r"^thread '.*'(?: \(\d+\))? panicked at (.*)$")
PANICO_ANTIGUO = re.compile(r"^'(.*)',\s*(.*)$")
EJECUCION = re.compile(r"^\s*Running (.+)$")
# Una prueba que relanza cargo imprime «running N tests» como mensaje de su pánico.
RELANZA = re.compile(r"^running \d+ tests?$")
BINARIO = re.compile(r"^(.*?) \((.*)\)$")


def fallos(lineas):
    """Pruebas fallidas por (binario, nombre), sin repetir, con el índice de su detalle (o None).

    El binario es la línea «Running …» que cargo imprime antes de sus pruebas: dos
    binarios pueden tener pruebas con el mismo nombre y no deben fusionarse.
    """
    encontrados = {}
    binario = ""
    for i, linea in enumerate(lineas):
        ejecucion = EJECUCION.match(linea)
        if ejecucion:
            binario = ejecucion.group(1).strip()
            continue
        cabecera = CABECERA.match(linea)
        if cabecera:
            # El detalle (cabecera) aparece después de la línea «test … FAILED»: se prefiere.
            clave = (binario, cabecera.group(1))
            if encontrados.get(clave) is None:
                encontrados[clave] = i
            continue
        fallida = FALLIDA.match(linea)
        if fallida:
            encontrados.setdefault((binario, fallida.group(1)), None)
    return encontrados


def etiqueta_binario(binario):
    """«tests/cancel.rs (target/debug/deps/cancel-5f3a)» → «tests/cancel.rs, cancel»."""
    if not binario:
        return ""
    coincidencia = BINARIO.match(binario)
    if not coincidencia:
        return binario
    tipo, ruta = coincidencia.groups()
    nombre_fichero = ruta.rsplit("/", 1)[-1]
    paquete = re.sub(r"-[0-9a-f]+$", "", nombre_fichero)
    return f"{tipo}, {paquete}" if paquete else tipo


def _acotar(texto):
    return texto if len(texto) <= MAX_MENSAJE else texto[: MAX_MENSAJE - 1] + "…"


def _panico(lineas, j, resto):
    """(mensaje, ubicación) de la línea de pánico `j`, cuyo texto tras «panicked at» es `resto`."""
    antiguo = PANICO_ANTIGUO.match(resto)
    if antiguo:
        # Formato antiguo: 'mensaje', fichero:línea:columna
        return _acotar(antiguo.group(1)), antiguo.group(2).strip()
    # Formato reciente: la ubicación va en la misma línea y el mensaje en la siguiente no vacía.
    ubicacion = resto.rstrip(":").strip()
    texto = next((l.strip() for l in lineas[j + 1:] if l.strip()), "")
    if not texto or texto.startswith("note:"):
        texto = "(sin mensaje)"
    return _acotar(texto), ubicacion


def _proceso_hijo(lineas, j, ubicacion):
    """Primer error del proceso que la prueba relanzó; si no hay, lo dice."""
    # Los pánicos del hijo van tras su propio «failures:» y antes de su «test result:».
    for k in range(j + 1, len(lineas)):
        linea = lineas[k]
        if linea.startswith("test result:"):
            break
        panico = PANICO.match(linea)
        if panico:
            return _panico(lineas, k, panico.group(1))
    return "falló el proceso hijo", ubicacion


def mensaje(lineas, inicio):
    """(primer mensaje de error, fichero:línea:columna del pánico) del detalle en `inicio`."""
    if inicio is None:
        return "(sin detalle en el registro)", ""
    for j in range(inicio + 1, len(lineas)):
        linea = lineas[j]
        if linea.startswith("---- ") or linea == "failures:":
            break
        panico = PANICO.match(linea)
        if not panico:
            continue
        texto, ubicacion = _panico(lineas, j, panico.group(1))
        if RELANZA.match(texto):
            return _proceso_hijo(lineas, j, ubicacion)
        return texto, ubicacion
    return "(sin mensaje de error en el registro)", ""


def resumen(texto, max_pruebas=MAX_PRUEBAS, max_lineas=MAX_LINEAS):
    """Lista de líneas con el resumen; nunca supera `max_lineas`."""
    lineas = [ANSI.sub("", l).rstrip() for l in texto.splitlines()]
    detalles = fallos(lineas)
    if not detalles:
        errores = [l for l in lineas if l.startswith("error")][-3:]
        salida = ["No se encontraron pruebas Rust fallidas en el registro."]
        if errores:
            salida.append("Últimos errores del registro:")
            salida.extend(errores)
        return salida[:max_lineas]
    salida = [f"Pruebas Rust fallidas ({len(detalles)}):"]
    for (binario, nombre), inicio in list(detalles.items())[:max_pruebas]:
        texto, ubicacion = mensaje(lineas, inicio)
        origen = etiqueta_binario(binario)
        etiqueta = f"{nombre} ({origen})" if origen else nombre
        if ubicacion:
            texto = f"{texto} [{ubicacion}]"
        salida.append(f"- {etiqueta}: {texto}")
    if len(detalles) > max_pruebas:
        salida.append(f"… y {len(detalles) - max_pruebas} más.")
    if len(salida) > max_lineas:
        salida = salida[: max_lineas - 1] + [f"… resumen acotado a {max_lineas} líneas."]
    return salida


def main(argv):
    if len(argv) != 2:
        print("Uso: resumen-fallos-rust.py REGISTRO", file=sys.stderr)
        return 2
    try:
        texto = Path(argv[1]).read_text(encoding="utf-8", errors="replace")
    except OSError:
        print("No se pudo leer el registro de pruebas Rust.")
        return 0
    for linea in resumen(texto):
        print(linea)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
