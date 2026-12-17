#!/usr/bin/env bash
set -euo pipefail

raiz=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source "$raiz/scripts/check-fast.sh"
temporal=$(mktemp -d)
trap 'rm -rf -- "$temporal"' EXIT
cd "$temporal"

npm_completo=1
mkdir -p apps/desktop/dist apps/desktop/node_modules
ajustar_npm_alcance_rust >/dev/null
[[ "$npm_completo" == 0 ]]

npm_completo=1
rm -rf apps/desktop/dist
ajustar_npm_alcance_rust >/dev/null
[[ "$npm_completo" == 1 ]]

printf '%s\n' 'OK: Rust omite npm solo cuando existen dist y node_modules.'
