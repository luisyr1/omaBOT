#!/usr/bin/env bash
# Comprueba código Rust; no enlaza ni ejecuta binarios de macOS.
set -eu
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

target=aarch64-apple-darwin
with_sdk=false
case "$#:${1-}" in
    0:) ;;
    1:--con-sdk) with_sdk=true ;;
    *) echo "Uso: bash scripts/check-macos-core.sh [--con-sdk]" >&2; exit 64 ;;
esac

# Los proxies de rustup actúan antes que Cargo y su opción --offline.
export RUSTUP_AUTO_INSTALL=0

if ! rustc --target "$target" --crate-name omabot_target_probe --crate-type lib \
    --emit=metadata=- - </dev/null >/dev/null; then
    echo "OMITIDOS: omabot-proto, omabot-transport, omabot-store, omabot-forge, omabot-engines, omabotd y omabot-cli. Rust no pudo generar metadatos para $target." >&2
    echo "Si falta la biblioteca estándar y usas rustup: rustup target add $target" >&2
    exit 2
fi

failed=0
check() {
    local package=$1
    shift
    if cargo check --locked --offline --target "$target" -p "$package" "$@"; then
        echo "COMPROBADO: $package (cargo check, sin ejecutar)."
    else
        echo "FALLÓ: $package (véase la salida de Cargo)." >&2
        failed=1
    fi
}

check omabot-proto --lib
check omabot-transport --lib
check omabot-cli --bin omabot
if "$with_sdk"; then
    check omabot-store --lib
    check omabot-forge --lib
    check omabot-engines --lib
else
    echo "OMITIDO: omabot-store (SQLite incluido requiere un compilador C para el destino)."
    echo "OMITIDOS: omabot-forge y omabot-engines (TLS con ring requiere un compilador C para el destino)."
    echo "Usa --con-sdk si ya tienes el SDK y un compilador C para $target."
fi

echo "OMITIDO: omabotd (accesos exclusivos de Linux sin alternativa, véase docs/desarrollo.md)."
if (( failed )); then
    exit 1
fi
echo "Comprobación parcial: quedan paquetes sin comprobar."
exit 2
