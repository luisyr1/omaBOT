#!/usr/bin/env bash
# Controles no interactivos del repositorio, sin cuentas reales ni escritorio.
#
# Uso: scripts/check.sh [--rapido|--ligero]
#
# Sin opciones ejecuta todos los controles (lo que usan las personas y la CI).
# `--rapido` (o OMABOT_CHECK_FAST=1) selecciona los controles según el alcance
# clasificado por la misma política que usa la CI. Lo usa el bucle del bot.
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
    '--rapido: omite controles largos que no corresponden al alcance (también OMABOT_CHECK_FAST=1).'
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
  "OMABOT_BROWSER_OMISSIONS=$temporal/browser-omissions"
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
npm_completo=1
check_fast_disponible=0
# shellcheck source=scripts/check-sccache.sh
source scripts/check-sccache.sh
configurar_sccache
if [[ -f scripts/check-fast.sh ]]; then
  check_fast_disponible=1
  # shellcheck source=scripts/check-fast.sh
  source scripts/check-fast.sh
else
  # Sin el auxiliar no se puede reducir npm con seguridad.
  npm_completo=1
  ajustar_npm_alcance_rust() { npm_completo=1; }
fi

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
if [[ -f scripts/check-desktop-changed.sh ]]; then
  source scripts/check-desktop-changed.sh
else
  # Las pruebas aisladas pueden copiar solo check.sh; en ese caso se ejecuta
  # la ruta conservadora, sin omitir controles de escritorio.
  escritorio_cambiado() { return 0; }
fi

rapido_alcance=todo
if (( ligero )); then
  npm_completo=0
  printf '%s\n' 'Modo ligero: se omite la batería completa; la CI de la forja comprueba el resto.'
elif (( rapido )); then
  if base=$(git rev-parse --verify origin/main^{commit} 2>/dev/null) && \
     ancestor=$(git merge-base "$base" HEAD 2>/dev/null); then
    # Carga exactamente el clasificador de la base de CI y le entrega el diff
    # combinado (HEAD, índice y árbol); los no seguidos se añaden aparte.
    if alcance=$(python3 -I - "$base" "$ancestor" <<'PY'
import os
import subprocess
import sys

base, ancestor = sys.argv[1:]
source = subprocess.run(
    ["git", "show", f"{base}:scripts/ci-alcance.py"],
    check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
).stdout
namespace = {"__name__": "ci_alcance", "__file__": "scripts/ci-alcance.py"}
exec(compile(source, namespace["__file__"], "exec"), namespace)
diff = subprocess.run(
    ["git", "diff", "--no-ext-diff", "--no-renames", "--ignore-submodules=none",
     "--raw", "--no-abbrev", "-z", ancestor, "--"],
    check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
).stdout
untracked = subprocess.run(
    ["git", "ls-files", "--others", "--exclude-standard", "-z"],
    check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
).stdout
paths, irregular = namespace["parse_raw"](diff)
for path in (p for p in untracked.split(b"\0") if p):
    decoded = os.fsdecode(path)
    paths.append(decoded)
    try:
        mode = os.stat(decoded, follow_symlinks=False).st_mode
    except OSError:
        irregular.append(decoded)
    else:
        import stat
        if not stat.S_ISREG(mode):
            irregular.append(decoded)
rust, desktop = namespace["decide"](paths, irregular)
print("docs" if not rust and not desktop else
      "app" if not rust and desktop else
      "rust" if rust and not desktop else "todo")
PY
    ); then
      rapido_alcance=$alcance
    else
      printf '%s\n' 'Modo rápido: no se pudo clasificar el diff; se ejecutan todos los controles.'
    fi
  else
    printf '%s\n' 'Modo rápido: falta origin/main o su ancestro común; se ejecutan todos los controles.'
  fi
  case "$rapido_alcance" in
    docs)
      if (( check_fast_disponible )); then
        npm_completo=0
      fi
      printf '%s\n' 'Modo rápido (docs): se omiten npm, build, Clippy, recuperación y pruebas Rust; la CI verifica el workspace completo.' ;;
    app)
      printf '%s\n' 'Modo rápido (app): se conservan npm, build y Clippy; se omiten las pruebas largas de Rust, que verifica la CI.' ;;
    rust)
      ajustar_npm_alcance_rust
      printf '%s\n' 'La CI verifica el workspace completo.' ;;
    *)
      rapido_alcance=todo
      printf '%s\n' 'Modo rápido: alcance vacío, dudoso o no reconocido; se ejecutan todos los controles.' ;;
  esac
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
paso 'Pruebas del resumen de fallos Rust' python3 -B -m unittest discover -s scripts -p test_resumen_fallos_rust.py
paso_interno 'Pruebas del alcance de la CI' test_ci_alcance.py
paso 'Prueba de invocación de Clippy ligero' bash scripts/test-check-light-rust.sh
paso 'Prueba de detección de cambios de escritorio ligero' bash scripts/test-check-desktop-changed.sh
paso 'Pruebas del temporal de navegador' python3 -B -m unittest discover -s scripts -p test_check_desktop_browser.py
paso 'Pruebas de selección de escritorio ligero' python3 -B -m unittest discover -s scripts -p test_check_desktop_light.py
paso 'Prueba de npm en alcance Rust rápido' bash scripts/test-check-fast.sh
paso_interno 'Pruebas de auditoría de publicación' test_auditoria_publicacion.py
paso_interno 'Pruebas de preparación del árbol público' test_preparar_publicacion.py
paso 'Pruebas del informe de tamaño' python3 -B -m unittest discover -s scripts -p test_tamano_binarios.py
# Aísla esta fase de un daemon de otra compilación que pudiera quedar en target/.
# La recuperación real se prueba después del build actual, con el daemon recién compilado.
paso 'Pruebas de preparación de releases' env "CARGO_TARGET_DIR=$temporal/release-target" \
  python3 -B -m unittest discover -s scripts -p test_release.py
paso 'Pruebas del CHANGELOG' python3 -B -m unittest discover -s scripts -p test_changelog.py
paso 'Pruebas de requisitos por distribución' python3 -B -m unittest discover -s scripts -p test_entorno_linux.py
paso 'Pruebas del lanzador de Omarchy' python3 -B -m unittest discover -s scripts -p test_desktop_launcher.py
if (( npm_completo )) || "${limpio[@]}" "${node_check[@]}" 2>/dev/null; then
  paso 'Prueba del primer inicio de Omarchy' python3 -B -m unittest discover -s scripts -p test_first_launch_omarchy.py
  paso 'Pruebas del complemento de la barra de Omarchy' node --test scripts/test_barra_omarchy.mjs
else
  printf '%s\n' 'Se omiten la prueba del primer inicio y la de la barra de Omarchy porque Node 26 no está disponible.'
fi
paso 'Pruebas del detector de restos temporales' bash scripts/test-restos-temporales.sh
paso 'Pruebas de sccache opcional' bash scripts/test-check-sccache.sh
paso 'Formato Rust' cargo fmt --all --check
if (( ligero )); then
  escritorio 'Dependencias de escritorio (lockfile)' npm ci --no-audit --no-fund
  if escritorio_cambiado; then
    escritorio 'Tipos de Svelte' npm run check
  fi
  escritorio 'Pruebas de la app (modo ligero)' python3 -B ../../scripts/check-desktop-light.py "${XDG_RUNTIME_DIR:-}"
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
  if [[ -s "$temporal/browser-omissions" ]]; then
    printf '\n%s\n' 'Controles parciales: no se validó el navegador.'
    cat "$temporal/browser-omissions"
  elif [[ "$light_status" == deferred ]]; then
    printf '\n%s (%s s)\n' 'Controles ligeros en verde; Rust lo comprueba la CI' "$((SECONDS - inicio_total))"
  else
    printf '\n%s (%s s)\n' 'Controles ligeros en verde; falta la CI de la forja.' "$((SECONDS - inicio_total))"
  fi
  exit 0
fi
if (( npm_completo )); then
  escritorio 'Dependencias de escritorio (lockfile)' npm ci --no-audit --no-fund
  escritorio 'Tipos de Svelte' npm run check
  escritorio 'Pruebas de la app (node --test)' bash ../../scripts/check-desktop-browser.sh "${XDG_RUNTIME_DIR:-}"
  # Tauri necesita frontendDist (apps/desktop/dist) para compilar sus pruebas.
  escritorio 'Compilación de Vite' npm run build
fi
if [[ "$rapido_alcance" != docs ]]; then
  paso 'Compilar el workspace' cargo build --locked --workspace
  if [[ "$rapido_alcance" != app ]]; then
    paso 'Recuperación tras migrar con el daemon real' \
      env OMABOT_TEST_SIMULATE_PEER=1 bash scripts/test_install_package.sh recuperacion
  fi
  if (( npm_completo )); then
    paso 'Recuperación de actualizaciones al reabrir el escritorio' node scripts/test_update_cli_desktop.mjs
  fi
  paso 'Avisos de Clippy' cargo clippy --locked --workspace --all-targets -- -D warnings
fi
if [[ "$rapido_alcance" != docs && "$rapido_alcance" != app ]]; then
  # TMPDIR corto para los sockets de los tests; trap EXIT elimina ambos árboles.
  rust_tmp=$(mktemp -d /tmp/obXXXXXX)
  trap 'rm -rf -- "$temporal" "${rust_tmp:-}"' EXIT
  # Las pruebas escriben en el TMPDIR aislado: un directorio `omabot-*` nuevo
  # en él al terminar es de esta batería y no se ha borrado (#455).
  bash scripts/restos-temporales.sh foto "$rust_tmp" > "$temporal/restos-antes"
  # Un /tmp/.git puede romper las pruebas de motores (crates/omabot-engines) que
  # miran el directorio temporal. Solo se avisa: este control no lo toca.
  if [[ -e /tmp/.git ]]; then
    printf '%s\n' 'Aviso: existe /tmp/.git; puede hacer fallar las pruebas de motores de las pruebas Rust. Este control no lo borra ni lo modifica.' >&2
  fi
  printf '\n== Pruebas Rust ==\n'
  inicio=$SECONDS
  set +e
  "${limpio[@]}" "TMPDIR=$rust_tmp" cargo test --locked --workspace 2>&1 | tee "$temporal/pruebas-rust.log"
  rust_status=${PIPESTATUS[0]}
  set -e
  if (( rust_status != 0 )); then
    printf 'Control fallido: Pruebas Rust (código %s)\n' "$rust_status" >&2
    # Al final de la salida: nombres de las pruebas fallidas y su primer error.
    resumen=$(python3 -B -I scripts/resumen-fallos-rust.py "$temporal/pruebas-rust.log" 2>/dev/null) \
      || resumen='No se pudo generar el resumen de las pruebas Rust fallidas.'
    printf '\n%s\n' "$resumen"
    # Se repite al final: la salida que recibe el bot se recorta por el principio.
    if [[ -e /tmp/.git ]]; then
      printf '%s\n' 'Aviso: existe /tmp/.git; puede haber hecho fallar las pruebas de motores. Este control no lo borra ni lo modifica.'
    fi
    exit "$rust_status"
  fi
  printf '(%s s)\n' "$((SECONDS - inicio))"
  paso 'Restos temporales de las pruebas' \
    bash scripts/restos-temporales.sh comparar "$rust_tmp" "$temporal/restos-antes"
fi
if [[ -s "$temporal/browser-omissions" ]]; then
  printf '\n%s\n' 'Controles parciales: no se validó el navegador.'
  cat "$temporal/browser-omissions"
else
  printf '\n%s (%s s)\n' 'Todos los controles terminaron correctamente.' "$((SECONDS - inicio_total))"
fi
