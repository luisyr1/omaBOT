#!/usr/bin/env bash

report_light_rust_result() {
  local status=$1
  local reason=$2
  case "$status" in
    ready)
      printf '%s\n' "$reason"
      ;;
    deferred)
      printf '%s\n' "$reason"
      if [[ -n ${omabot_check_result_path:-} ]]; then
        printf '%s' 'OMABOT_RUST_DEFERRED' > "$omabot_check_result_path" || return 1
      fi
      ;;
    unverified)
      printf '%s\n' "$reason" >&2
      printf '%s\n' 'OMABOT_CHECK_UNVERIFIED' >&2
      if [[ -n ${omabot_check_result_path:-} ]]; then
        printf '%s' 'OMABOT_CHECK_UNVERIFIED' > "$omabot_check_result_path" || return 1
      fi
      return 86
      ;;
    *)
      printf '%s\n' 'Resultado: no comprobado; el selector devolvió un estado inválido.' >&2
      printf '%s\n' 'OMABOT_CHECK_UNVERIFIED' >&2
      if [[ -n ${omabot_check_result_path:-} ]]; then
        printf '%s' 'OMABOT_CHECK_UNVERIFIED' > "$omabot_check_result_path" || return 1
      fi
      return 86
      ;;
  esac
}

load_light_rust_packages() {
  LIGHT_RUST_PACKAGES=()
  while IFS= read -r package; do
    if [[ -n "$package" ]]; then
      LIGHT_RUST_PACKAGES+=("$package")
    fi
  done < <(
    python3 -c 'import json,sys; [print(p) for p in json.load(sys.stdin)["packages"]]' <<< "$1"
  )
}

run_light_rust_clippy() {
  local jobs=$1
  local -a packages=()
  for package in "${LIGHT_RUST_PACKAGES[@]}"; do
    packages+=(-p "$package")
  done
  ((${#packages[@]})) || return 0

  paso 'Clippy de los paquetes Rust tocados' env "CARGO_BUILD_JOBS=$jobs" \
    cargo clippy --locked "${packages[@]}" --all-targets -- -D warnings
}
