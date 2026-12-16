#!/usr/bin/env bash
set -euo pipefail

source scripts/check-light-rust.sh
clippy_calls=0
paso() {
  clippy_calls=$((clippy_calls + 1))
}

for plan in \
  '{"packages":[],"reason":"sin cambios Rust"}' \
  '{"packages":[],"reason":"Cargo.lock modificado"}' \
  '{"packages":[],"reason":"manifest raíz modificado"}' \
  '{"packages":[],"reason":"toolchain modificado"}'; do
  load_light_rust_packages "$plan"
  run_light_rust_clippy 2
  [[ "$clippy_calls" == 0 ]]
done

if output=$(report_light_rust_result ready 'Sin paquetes Rust que comprobar.'); then
  status=0
else
  status=$?
fi
[[ "$status" == 0 ]]
[[ "$output" == 'Sin paquetes Rust que comprobar.' ]]

if output=$(report_light_rust_result deferred 'Rust: lo comprueba la CI; cambió Cargo.lock.'); then
  status=0
else
  status=$?
fi
[[ "$status" == 0 ]]
[[ "$output" == 'Rust: lo comprueba la CI; cambió Cargo.lock.' ]]

if output=$(report_light_rust_result unverified 'Resultado: no comprobado; fallo Git.' 2>&1); then
  printf '%s\n' 'Se esperaba un resultado no comprobado.' >&2
  exit 1
else
  status=$?
fi
[[ "$status" == 86 ]]
[[ "$output" == $'Resultado: no comprobado; fallo Git.\nOMABOT_CHECK_UNVERIFIED' ]]

load_light_rust_packages '{"packages":["omabotd"],"reason":"paquete tocado"}'
run_light_rust_clippy 2
[[ "$clippy_calls" == 1 ]]

printf '%s\n' 'OK: resultados listo, aplazado y no comprobado conservan su código y mensaje.'
