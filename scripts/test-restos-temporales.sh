#!/usr/bin/env bash
# Pruebas de scripts/restos-temporales.sh (#455).
set -euo pipefail

script="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/restos-temporales.sh"
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
fallos=0

comprobar() {
  local nombre=$1 esperado=$2 foto=${3:-$dir/foto} tmp=${4:-$dir/tmp} obtenido=0 salida
  salida=$(bash "$script" comparar "$tmp" "$foto" 2>/dev/null) || obtenido=$?
  if [[ "$esperado" -ne 0 && "$salida" == *'Sin restos'* ]]; then
    printf 'FALLA: %s (dice «Sin restos» y no debería)\n' "$nombre" >&2
    fallos=1
    return
  fi
  if [[ "$obtenido" -ne "$esperado" ]]; then
    printf 'FALLA: %s (código %s, se esperaba %s)\n' "$nombre" "$obtenido" "$esperado" >&2
    fallos=1
  else
    printf 'ok: %s\n' "$nombre"
  fi
}

mkdir -p "$dir/tmp/omabot-ya-estaba" "$dir/tmp/otro-directorio"
bash "$script" foto "$dir/tmp" > "$dir/foto"
comprobar 'sin cambios no hay restos' 0

: > "$dir/tmp/omabot-fichero"
mkdir "$dir/tmp/ajeno-nuevo"
comprobar 'se ignoran los ficheros y otros nombres' 0

mkdir "$dir/tmp/omabot-tests-nuevo"
comprobar 'se detecta un directorio omabot-* nuevo' 1

rmdir "$dir/tmp/omabot-tests-nuevo"
rmdir "$dir/tmp/omabot-ya-estaba"
comprobar 'que desaparezca uno de antes no es un resto' 0

comprobar 'sin foto falla con 2' 2 "$dir/no-existe"
comprobar 'si no se puede listar el directorio falla con 2' 2 "$dir/foto" "$dir/no-existe"

# Foto vacía (TMPDIR sin ningún omabot-* al empezar) y un resto nuevo: se detecta.
mkdir "$dir/vacio"
bash "$script" foto "$dir/vacio" > "$dir/foto-vacia"
comprobar 'foto vacía y sin restos' 0 "$dir/foto-vacia" "$dir/vacio"
mkdir "$dir/vacio/omabot-x"
comprobar 'foto vacía y un resto nuevo' 1 "$dir/foto-vacia" "$dir/vacio"

exit "$fallos"
