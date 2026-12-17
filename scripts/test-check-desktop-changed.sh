#!/usr/bin/env bash
set -euo pipefail

raiz=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source "$raiz/scripts/check-desktop-changed.sh"
temporal=$(mktemp -d)
trap 'rm -rf -- "$temporal"' EXIT
repositorio=$temporal/repo
mkdir -p "$repositorio/apps/desktop/src"
git -C "$repositorio" init -q -b main
git -C "$repositorio" config user.name Prueba
git -C "$repositorio" config user.email prueba@example.invalid
printf '%s\n' 'base' > "$repositorio/apps/desktop/src/App.svelte"
git -C "$repositorio" add apps/desktop/src/App.svelte
git -C "$repositorio" commit -qm base
git -C "$repositorio" update-ref refs/remotes/origin/main HEAD

if (cd "$repositorio" && escritorio_cambiado); then
  printf '%s\n' 'El árbol limpio no debe activar npm.' >&2
  exit 1
fi
printf '%s\n' 'cambio' > "$repositorio/apps/desktop/src/App.svelte"
if ! (cd "$repositorio" && escritorio_cambiado); then
  printf '%s\n' 'Un cambio de escritorio debe activar npm en --ligero.' >&2
  exit 1
fi
printf '%s\n' 'OK: --ligero detecta cambios de escritorio y activa npm.'
