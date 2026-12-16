#!/usr/bin/env bash
# Directorios `omabot-*` que las pruebas dejan sin borrar en un TMPDIR privado (#455).
#
# Uso:
#   scripts/restos-temporales.sh foto DIR > FOTO        apunta los que ya hay
#   scripts/restos-temporales.sh comparar DIR FOTO      falla si hay alguno nuevo
#
# Solo cuentan los directorios del primer nivel que empiezan por `omabot-`: los
# ficheros, los demás nombres y los que ya estaban en la foto no. Si no se puede
# listar DIR o leer la foto, termina con código 2: nunca dice «Sin restos» a ciegas.
set -euo pipefail

uso() {
  printf '%s\n' 'Uso: scripts/restos-temporales.sh foto DIR | comparar DIR FOTO' >&2
  exit 2
}

# Un nombre por línea, ordenado. Falla si `find` falla (directorio ausente o ilegible).
listar() {
  local salida
  salida=$(find "$1" -mindepth 1 -maxdepth 1 -type d -name 'omabot-*' -printf '%f\n') ||
    return 1
  [[ -z "$salida" ]] || printf '%s\n' "$salida" | LC_ALL=C sort
}

case "${1:-}" in
  foto)
    [[ $# -eq 2 ]] || uso
    listar "$2" || { printf 'No se pudo listar %s.\n' "$2" >&2; exit 2; }
    ;;
  comparar)
    [[ $# -eq 3 ]] || uso
    # Los dos listados se calculan antes y con su estado comprobado: un fallo dentro de
    # una sustitución de proceso pasaría inadvertido.
    if [[ ! -f "$3" || ! -r "$3" ]]; then
      printf 'No se puede leer la foto: %s\n' "$3" >&2
      exit 2
    fi
    antes=$(LC_ALL=C sort -- "$3") || { printf 'No se pudo leer la foto: %s\n' "$3" >&2; exit 2; }
    ahora=$(listar "$2") || { printf 'No se pudo listar %s.\n' "$2" >&2; exit 2; }
    nuevos=$(LC_ALL=C comm -13 <(printf '%s' "${antes:+$antes$'\n'}") \
      <(printf '%s' "${ahora:+$ahora$'\n'}"))
    if [[ -n "$nuevos" ]]; then
      printf 'Las pruebas han dejado en el directorio temporal:\n%s\n' "$nuevos" >&2
      printf '%s\n' 'Usa tempfile::TempDir (o un guard con Drop) en el test que los crea.' >&2
      exit 1
    fi
    echo 'Sin restos.'
    ;;
  *) uso ;;
esac
