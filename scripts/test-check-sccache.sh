#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/check-sccache.sh"
temporal=$(mktemp -d)
trap 'rm -rf -- "$temporal"' EXIT
cache="$temporal/cache"
limpio=(env -i "PATH=$temporal")
OMABOT_CHECK_SCCACHE=1
configurar_sccache
[[ ${#limpio[@]} == 3 ]]
printf '%s\n' '#!/bin/sh' 'exit 0' > "$temporal/sccache"
chmod 700 "$temporal/sccache"
OMABOT_CHECK_SCCACHE=off
configurar_sccache
[[ ${#limpio[@]} == 3 ]]
OMABOT_CHECK_SCCACHE=1
configurar_sccache
[[ ${limpio[3]} == "RUSTC_WRAPPER=$temporal/sccache" ]]
[[ ${limpio[4]} == "SCCACHE_DIR=$cache/sccache" ]]
[[ ${limpio[5]} == SCCACHE_CACHE_SIZE=5G ]]
