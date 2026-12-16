#!/usr/bin/env bash
# Simula los proxies sin requerir rustup, el destino Darwin ni la red.
set -eu
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

rustc() {
    if [[ ${RUSTUP_AUTO_INSTALL-} != 0 ]]; then
        echo 'ERROR: el proxy intentaría instalar el toolchain' >&2
        return 99
    fi
    if [[ $toolchain == absent ]]; then
        echo 'toolchain fijado no instalado' >&2
        return 1
    fi
}

cargo() {
    if [[ $toolchain != installed || ${RUSTUP_AUTO_INSTALL-} != 0 || " $* " != *" --offline "* ]]; then
        echo 'ERROR: llamada a Cargo sin protección o con toolchain ausente' >&2
        return 99
    fi
    echo "Cargo sin instalación automática: $*"
}

export -f rustc cargo
export RUSTUP_AUTO_INSTALL=1
export toolchain=absent
status=0
output=$(bash scripts/check-macos-core.sh 2>&1) || status=$?
[[ $status == 2 && $output == *'toolchain fijado no instalado'* && $output != *'ERROR:'* ]]

export toolchain=installed
status=0
output=$(bash scripts/check-macos-core.sh 2>&1) || status=$?
[[ $status == 2 && $output == *'Cargo sin instalación automática:'* && $output != *'ERROR:'* ]]
echo 'OK: ningún proxy instala el toolchain automáticamente'
