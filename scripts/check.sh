#!/usr/bin/env bash
# Controles no interactivos del repositorio, sin cuentas reales ni escritorio.
#
# Uso: scripts/check.sh [--rapido|--ligero]
#
# Sin opciones ejecuta todos los controles (lo que usan las personas y la CI).
# `--rapido` (o OMABOT_CHECK_FAST=1) omite los pasos de npm cuando apps/desktop
# no cambia respecto a origin/main y ya existe apps/desktop/dist. Lo usa el
# bucle del bot programador tras cada turno. Rust se comprueba siempre entero.
# `--ligero` (o OMABOT_CHECK_LIGHT=1) comprueba formato, guiones, Clippy de los
# paquetes Rust tocados y, si apps/desktop cambia, tipos y pruebas de la app.
# Las pruebas Rust dirigidas y el resto los pasa la CI de la forja. Lo usa el
# daemon con OMABOT_CHECK_WHERE=ci. No sustituye a la CI en verde.
set -euo pipefail
omabot_check_result_path=${OMABOT_CHECK_RESULT_PATH:-}
unset OMABOT_CHECK_RESULT_PATH

uso() {
  printf '%s\n' 'Uso: scripts/check.sh [--rapido|--ligero]' \
    '--ligero: controles dirigidos; las pruebas Rust y el resto los comprueba la CI (también OMABOT_CHECK_LIGHT=1).' \
    '--rapido: omite npm si apps/desktop no cambia frente a origin/main (también OMABOT_CHECK_FAST=1).'
}

rapido=0
[[ "${OMABOT_CHECK_FAST:-0}" == 1 ]] && rapido=1
ligero=0
[[ "${OMABOT_CHECK_LIGHT:-0}" == 1 ]] && ligero=1
for opcion in "$@"; do
  case "$opcion" in
    --ligero) ligero=1 ;;
    --rapido) rapido=1 ;;
    -h|--help) uso; exit 0 ;;
    *) uso >&2; exit 2 ;;
  esac
done

raiz=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$raiz"
rust=1.100.1
rust_toolchain_changed=0
if [[ -f rust-toolchain.toml ]]; then
  declarado=$(sed -nE 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([^"]+)".*$/\1/p' \
    rust-toolchain.toml)
  if [[ "$declarado" != "$rust" ]]; then
    if (( ligero )); then
      rust_toolchain_changed=1
      printf 'Rust: lo comprueba la CI; la versión declarada no coincide con la versión esperada.\n'
    else
      printf 'La versión esperada es Rust %s. Alinea rust-toolchain.toml y la CI.\n' "$rust" >&2
      exit 1
    fi
  fi
fi

# Dónde vive Cargo durante los controles:
# 1. CARGO_HOME/RUSTUP_HOME si vienen dados (CI, devcontainer).
# 2. El prefijo aislado de scripts/setup-dev.sh, si existe.
# 3. Si no, una caché propia sin credenciales (~/.cache/omabot-check/cargo): el
#    registro se descarga una vez y se reutiliza, y nunca se leen el
#    credentials.toml ni el config.toml personales de ~/.cargo. Los toolchains
#    siguen siendo los del usuario (rustup en ~/.rustup o el Rust del sistema).
prefijo="${XDG_DATA_HOME:-$HOME/.local/share}/omabot-dev"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/omabot-check"
if [[ -n "${CARGO_HOME:-}" ]]; then
  cargo_home=$CARGO_HOME
elif [[ -d "$prefijo/cargo" ]]; then
  cargo_home=$prefijo/cargo
else
  cargo_home=$cache/cargo
fi
if [[ -n "${RUSTUP_HOME:-}" ]]; then
  rustup_home=$RUSTUP_HOME
elif [[ -d "$prefijo/rustup" ]]; then
  rustup_home=$prefijo/rustup
else
  rustup_home=$HOME/.rustup
fi
if [[ -e "$cargo_home/credentials" || -e "$cargo_home/credentials.toml" ]]; then
  printf 'La comprobación requiere un CARGO_HOME sin credenciales (%s las tiene).\n' \
    "$cargo_home" >&2
  exit 1
fi
mkdir -p "$cargo_home" "$cache/npm"

temporal=$(mktemp -d)
trap 'rm -rf -- "$temporal"' EXIT
trap 'exit 1' HUP INT TERM
mkdir -p "$temporal/home" "$temporal/bin" "$temporal/run" "$temporal/data"
: > "$temporal/npm-usuario"
: > "$temporal/npm-global"
: > "$temporal/gitconfig"

# Dobles que tapan las CLI reales de motores y de Hyprland que haya en el PATH:
# nunca se ejecuta una por accidente. Responden con error (el catálogo las ve
# «rotas», no ausentes); los tests de procesos usan sus propias rutas.
for programa in claude codex grok ollama hyprctl; do
  cat > "$temporal/bin/$programa" <<'DOBLE'
#!/bin/sh
printf '%s\n' 'Omitida integración real en modo de pruebas.' >&2
exit 127
DOBLE
  chmod 0700 "$temporal/bin/$programa"
done

# ~/.cargo/bin aporta los proxies de rustup cuando CARGO_HOME es la caché propia.
limpio=(
  env -i
  "PATH=$temporal/bin:$prefijo/node/bin:$prefijo/bin:$cargo_home/bin:$HOME/.cargo/bin:$PATH"
  "HOME=$temporal/home"
  "TMPDIR=$temporal"
  "XDG_RUNTIME_DIR=$temporal/run"
  "XDG_DATA_HOME=$temporal/data"
  "CARGO_HOME=$cargo_home"
  "RUSTUP_HOME=$rustup_home"
  "RUSTUP_TOOLCHAIN=$rust"
  "NPM_CONFIG_USERCONFIG=$temporal/npm-usuario"
  "NPM_CONFIG_GLOBALCONFIG=$temporal/npm-global"
  "NPM_CONFIG_CACHE=$cache/npm"
  "GIT_CONFIG_GLOBAL=$temporal/gitconfig"
  "GIT_CONFIG_NOSYSTEM=1"
  "GIT_TERMINAL_PROMPT=0"
  "OMABOT_ENGINE=fake"
  "OMABOT_SECRETS=memory"
  "OMABOT_SOCKET=$temporal/run/omabotd.sock"
  "OMABOT_DATA_DIR=$temporal/data"
)
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  limpio+=("CARGO_TARGET_DIR=$CARGO_TARGET_DIR")
fi
if [[ -v CARGO_BUILD_JOBS ]]; then
  limpio+=("CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS")
fi
# shellcheck source=scripts/check-sccache.sh
source scripts/check-sccache.sh
configurar_sccache

paso() {
  local nombre=$1
  shift
  printf '\n== %s ==\n' "$nombre"
  local inicio=$SECONDS
  if ! "${limpio[@]}" "$@"; then
    printf 'Control fallido: %s\n' "$nombre" >&2
    exit 1
  fi
  printf '(%s s)\n' "$((SECONDS - inicio))"
}

# Pruebas de herramientas que la copia pública no incluye (scripts/publicacion-exclusiones.json).
paso_interno() {
  local prueba=$2
  if [[ -f "scripts/$prueba" ]]; then
    paso "$1" python3 -B -m unittest discover -s scripts -p "$prueba"
  else
    printf 'Se omite «%s»: scripts/%s no está en esta copia.\n' "$1" "$prueba"
  fi
}

escritorio() {
  local nombre=$1
  shift
  (cd apps/desktop && paso "$nombre" "$@")
}

# ¿Hay cambios en apps/desktop frente a origin/main (commits, índice, árbol o
# archivos nuevos)? Sin origin/main se asume que sí.
escritorio_cambiado() {
  local base
  base=$(git merge-base HEAD origin/main 2>/dev/null) || return 0
  git diff --quiet "$base" -- apps/desktop || return 0
  [[ -n $(git ls-files --others --exclude-standard -- apps/desktop) ]]
}

npm_completo=1
if (( ligero )); then
  npm_completo=0
  printf '%s\n' 'Modo ligero: se omite la batería completa; la CI de la forja comprueba el resto.'
elif (( rapido )); then
  if escritorio_cambiado; then
    printf '%s\n' 'Modo rápido: apps/desktop ha cambiado; se ejecutan también los controles de npm.'
  elif [[ -d apps/desktop/dist && -d apps/desktop/node_modules ]]; then
    npm_completo=0
    printf '%s\n' 'Modo rápido: apps/desktop no cambia frente a origin/main; se omiten npm ci, check y build.'
  else
    printf '%s\n' 'Modo rápido: falta apps/desktop/dist; se prepara una vez.'
  fi
fi

printf '%s\n' 'Modo de pruebas: motor falso, llavero en memoria, sin Hyprland ni CLIs reales.'
inicio_total=$SECONDS
# Con rustup, RUSTUP_TOOLCHAIN elige la versión; sin él (Rust del sistema) se
# exige que la instalada sea la misma.
if (( ligero && rust_toolchain_changed )); then
  paso 'Comprobar herramientas Rust disponibles' bash -c 'cargo fmt --version; cargo clippy --version'
else
  paso 'Comprobar Rust' bash -c '
    set -e
    version=$(rustc --version)
    printf "%s\n" "$version"
    [[ "$version" == "rustc $1 "* ]] || { echo "Se necesita Rust $1" >&2; exit 1; }
    cargo fmt --version
    cargo clippy --version' _ "$rust"
fi
node_check=(node -e 'if (process.versions.node.split(".")[0] !== "26") { console.error("Se necesita Node 26"); process.exit(1); }')
if (( npm_completo )); then
  paso 'Comprobar Node 26' "${node_check[@]}"
fi
# Importa solo la política del control en el entorno aislado.
edad_env=()
for variable in CI OMABOT_MIN_DEP_AGE_DAYS; do
  [[ -v "$variable" ]] && edad_env+=("$variable=${!variable}")
done
paso 'Edad de dependencias nuevas' env "${edad_env[@]}" python3 -I scripts/edad-dependencias.py --cache "$cache/edad"
paso 'Pruebas de edad de dependencias' python3 -B -m unittest discover -s scripts -p test_edad_dependencias.py
paso 'Pruebas de convenciones de PR' python3 -B -m unittest discover -s scripts -p test_check_pr.py
paso 'Pruebas del guion de base de datos' python3 -B -m unittest discover -s scripts -p test_base_datos.py
paso 'Pruebas de selección de paquetes Rust' python3 -B -m unittest discover -s scripts -p test_check_light_rust.py
paso_interno 'Pruebas del alcance de la CI' test_ci_alcance.py
paso 'Prueba de invocación de Clippy ligero' bash scripts/test-check-light-rust.sh
paso_interno 'Pruebas de auditoría de publicación' test_auditoria_publicacion.py
paso_interno 'Pruebas de preparación del árbol público' test_preparar_publicacion.py
paso 'Pruebas del informe de tamaño' python3 -B -m unittest discover -s scripts -p test_tamano_binarios.py
paso 'Pruebas de preparación de releases' python3 -B -m unittest discover -s scripts -p test_release.py
paso 'Pruebas de requisitos por distribución' python3 -B -m unittest discover -s scripts -p test_entorno_linux.py
paso 'Pruebas del lanzador de Omarchy' python3 -B -m unittest discover -s scripts -p test_desktop_launcher.py
if (( npm_completo )) || "${limpio[@]}" "${node_check[@]}" 2>/dev/null; then
  paso 'Prueba del primer inicio de Omarchy' python3 -B -m unittest discover -s scripts -p test_first_launch_omarchy.py
else
  printf '%s\n' 'Se omite la prueba del primer inicio de Omarchy porque Node 26 no está disponible.'
fi
paso 'Pruebas del detector de restos temporales' bash scripts/test-restos-temporales.sh
paso 'Pruebas de sccache opcional' bash scripts/test-check-sccache.sh
paso 'Formato Rust' cargo fmt --all --check
if (( ligero )); then
  if escritorio_cambiado; then
    escritorio 'Dependencias de escritorio (lockfile)' npm ci --no-audit --no-fund
    escritorio 'Tipos de Svelte' npm run check
    escritorio 'Pruebas de la app (node --test)' npm run test:unit
  fi
  plan=$("${limpio[@]}" python3 -B scripts/check-light-rust.py "$raiz") || {
    selector_exit=$?
    [[ "$selector_exit" != 86 ]] || selector_exit=1
    exit "$selector_exit"
  }
  light_status=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["status"])' <<< "$plan") || {
    selector_exit=$?
    [[ "$selector_exit" != 86 ]] || selector_exit=1
    exit "$selector_exit"
  }
  reason=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["reason"] or "")' <<< "$plan") || {
    selector_exit=$?
    [[ "$selector_exit" != 86 ]] || selector_exit=1
    exit "$selector_exit"
  }
  if (( rust_toolchain_changed )) && [[ "$light_status" != unverified ]]; then
    light_status=deferred
    reason='Rust: lo comprueba la CI; la versión declarada no coincide con la versión esperada.'
  fi
  source scripts/check-light-rust.sh
  if git merge-base HEAD origin/main >/dev/null 2>&1; then
    printf '%s\n' 'Base Rust: ancestro común de origin/main local; la referencia local puede estar atrasada y seleccionar paquetes de más. No se hace fetch.'
  else
    printf '%s\n' 'Base Rust: no se pudo calcular el ancestro común local; no se hace fetch.'
  fi
  load_light_rust_packages "$plan"
  jobs=${CARGO_BUILD_JOBS:-2}
  if [[ ! "$jobs" =~ ^[1-9][0-9]*$ ]]; then
    jobs=2
  fi
  if [[ "$light_status" == ready ]]; then
    run_light_rust_clippy "$jobs"
  fi
  if [[ "$light_status" == unverified ]]; then
    report_light_rust_result "$light_status" "$reason" || exit $?
  fi
  report_light_rust_result "$light_status" "$reason"
  if [[ "$light_status" == ready ]] && ((${#LIGHT_RUST_PACKAGES[@]})); then
    printf '%s\n' 'Ejecuta con tu motor las pruebas dirigidas de Rust; la CI comprueba el workspace completo.'
  fi
  if [[ "$light_status" == deferred ]]; then
    printf '\n%s (%s s)\n' 'Controles ligeros en verde; Rust lo comprueba la CI' "$((SECONDS - inicio_total))"
  else
    printf '\n%s (%s s)\n' 'Controles ligeros en verde; falta la CI de la forja.' "$((SECONDS - inicio_total))"
  fi
  exit 0
fi
if (( npm_completo )); then
  escritorio 'Dependencias de escritorio (lockfile)' npm ci --no-audit --no-fund
  escritorio 'Tipos de Svelte' npm run check
  escritorio 'Pruebas de la app (node --test)' npm run test:unit
  # Tauri necesita frontendDist (apps/desktop/dist) para compilar sus pruebas.
  escritorio 'Compilación de Vite' npm run build
fi
paso 'Compilar el workspace' cargo build --locked --workspace
paso 'Recuperación tras migrar con el daemon real' \
  env OMABOT_TEST_SIMULATE_PEER=1 bash scripts/test_install_package.sh recuperacion
if (( npm_completo )); then
  paso 'Recuperación de actualizaciones al reabrir el escritorio' node scripts/test_update_cli_desktop.mjs
fi
paso 'Avisos de Clippy' cargo clippy --locked --workspace --all-targets -- -D warnings
# Las pruebas escriben en el TMPDIR aislado ($temporal): un directorio `omabot-*` nuevo
# en él al terminar es de esta batería y no se ha borrado (#455).
bash scripts/restos-temporales.sh foto "$temporal" > "$temporal/restos-antes"
paso 'Pruebas Rust' cargo test --locked --workspace
paso 'Restos temporales de las pruebas' \
  bash scripts/restos-temporales.sh comparar "$temporal" "$temporal/restos-antes"
printf '\n%s (%s s)\n' 'Todos los controles terminaron correctamente.' "$((SECONDS - inicio_total))"
