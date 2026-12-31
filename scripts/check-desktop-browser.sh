#!/usr/bin/env bash
# Ejecutado desde apps/desktop. No modifica el TMPDIR del resto de controles.
set -euo pipefail
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
runtime=${1:-${XDG_RUNTIME_DIR:-}}
shift || true
private_tmp=
trap 'if [[ -n "$private_tmp" ]]; then rm -rf -- "$private_tmp"; fi' EXIT
trap 'exit 1' HUP INT TERM
for base in "${TMPDIR:-/tmp}" /tmp "$runtime"; do
  [[ "$base" == /* && -d "$base" ]] || continue
  # Bytes, no caracteres; sin exportar LC_ALL, que Chromium heredaría.
  longitud=$(printf %s "$base" | wc -c)
  ((longitud + 9 <= 27)) || continue
  if private_tmp=$(mktemp -d "${base%/}/obXXXXXX" 2>/dev/null); then break; fi
  private_tmp=
done
if [[ -z "$private_tmp" ]]; then
  if [[ ${1:-} == --selected ]]; then
    shift
    for file in "$@"; do printf '  Omitido: %s (sin carpeta temporal corta permitida)\n' "$file"; done
    printf 'Se omiten %s ficheros: sin carpeta temporal corta permitida.\n' "$#"
    if [[ -n ${OMABOT_BROWSER_OMISSIONS:-} ]]; then
      printf 'Se omiten %s ficheros: sin carpeta temporal corta permitida.\n' "$#" >> "$OMABOT_BROWSER_OMISSIONS"
    fi
    exit 0
  fi
  exec python3 -B "$script_dir/check-desktop-light.py" --sin-navegador
fi
export TMPDIR=$private_tmp
if [[ ${1:-} == --selected ]]; then
  shift
  node --test --import ./tests/open-handles.ts --test-timeout=180000 "$@"
else
  npm run test:unit
fi
