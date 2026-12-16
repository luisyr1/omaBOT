#!/usr/bin/env bash
# Instala o retira el lanzador y los iconos para el usuario actual.
set -euo pipefail

exec python3 -B "$(dirname -- "${BASH_SOURCE[0]}")/install-links.py" "$@"
