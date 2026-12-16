# Configura el wrapper solo con opt-in y en el PATH que usarán los controles.
configurar_sccache() {
  local envoltorio
  if [[ "${OMABOT_CHECK_SCCACHE:-}" == 1 ]] &&
    envoltorio=$("${limpio[@]}" /bin/sh -c 'command -v sccache') &&
    [[ "$envoltorio" == /* && -x "$envoltorio" ]]; then
    limpio+=("RUSTC_WRAPPER=$envoltorio" "SCCACHE_DIR=$cache/sccache" "SCCACHE_CACHE_SIZE=5G")
  fi
}
