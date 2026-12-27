#!/usr/bin/env bash
# Compila, instala o retira la instalación local de omaBOT.
set -euo pipefail

usage() {
  echo "Uso: $0 [--build] [--sin-servicio] [--yes] | $0 [--sin-servicio] DIRECTORIO | $0 --uninstall [--yes]" >&2
  echo "       $0 --verificar-servicio DATOS SOCKET ID (recuperación guiada; no arranca ni habilita)" >&2
  echo "  --build  Compila daemon, CLI y escritorio en release desde este checkout y los instala." >&2
  echo "           Puede descargar dependencias y usa las cachés habituales de npm y Cargo." >&2
  echo "           No se permite como root. Ejecútalo sin sudo." >&2
  exit 2
}

resolve_dir() {
  local physical
  # El sufijo evita que la sustitución de órdenes recorte saltos de línea de la ruta.
  physical=$(CDPATH= cd -P -- "$2" && printf '%s.' "$PWD") || return 1
  printf -v "$1" '%s' "${physical%.}"
}

uninstall=0
build=0
yes=0
without_service=0
source_dir=
verify_service=0
# La CLI ejecuta los bytes elegidos con bash -c desde la raíz del paquete.
# Solo la reinstalación recibe un canal privado por la entrada estándar.
cli_package=0
if [[ ${1:-} == --paquete-cli ]]; then
  cli_package=1
  shift
  if [[ ${1:-} != --verificar-servicio ]]; then
    [[ $# == 1 && $1 == --yes ]] || usage
    exec {update_fd}<&0
    exec </dev/null
  fi
fi
if [[ ${1:-} == --verificar-servicio ]]; then
  verify_service=1
  shift
  (($# == 3)) || usage
  data_dir=$1 service_socket=$2 installation_id=$3
  [[ "$data_dir" == /* && "$service_socket" == /* &&
     "$installation_id" =~ ^[0-9a-f]{32}$ ]] || usage
  shift 3
fi
while (($#)); do
  case "$1" in
    --uninstall) uninstall=1 ;;
    --build) build=1 ;;
    --yes) yes=1 ;;
    --sin-servicio) without_service=1 ;;
    --help|-h) usage ;;
    --*) usage ;;
    *)
      [[ -z "$source_dir" ]] || usage
      source_dir=$1
      ;;
  esac
  shift
done

script_dir=.
if ((!cli_package)) && [[ "${BASH_SOURCE[0]}" == */* ]]; then
  script_dir=${BASH_SOURCE[0]%/*}
fi
resolve_dir script_dir "$script_dir"
if [[ -d "$script_dir/packaging" ]]; then
  repo_root=$script_dir
else
  resolve_dir repo_root "$script_dir/.."
fi

fail_install() { printf '%s\n' "$*" >&2; exit 1; }
confirm_install() {
  ((yes)) && return 0
  local answer
  [[ -t 0 ]] || fail_install "No hay terminal para confirmar. Usa --yes si aceptas este plan."
  read -r -p "$1 [s/N] " answer || answer=
  if [[ "$answer" != [sS] && "$answer" != [sS][iI] ]]; then
    echo "Instalación cancelada. No se han cambiado los programas ni los datos."
    exit 0
  fi
}
systemd() { LC_ALL=C timeout --kill-after=2s "${1}" systemctl --user "${@:2}"; }
authorize_update_stop() {
  local answer
  # Una vez iniciada la parada, la recuperación ya no depende del daemon.
  ((cli_package)) || return 0
  (trap '' PIPE; printf '?' >&"$update_fd") 2>/dev/null &&
    IFS= read -r -t 10 -u "$update_fd" answer &&
    [[ "$answer" == ready ]] || {
    echo "Se perdió la espera de la actualización. No se parará omaBOT." >&2
    return 1
  }
  exec {update_fd}>&-
}
probe() { timeout --kill-after=1s 2s "$1" status >/dev/null 2>&1; }

read_service() {
  systemd 3s show omabotd.service \
    --property=LoadState,ActiveState,MainPID,FragmentPath,NeedDaemonReload,UnitFileState,Environment,EnvironmentFiles,UnsetEnvironment,DropInPaths,ExecStart
}
property() { sed -n "s/^$1=//p" <<< "${2:-$service_before}"; }
rejected_dropin=
block_unverified=0
general_dropins=()
# Que el bloqueo figure en DropInPaths no basta: un ajuste posterior puede vaciar las condiciones.
# Se pregunta al gestor por las efectivas; `systemctl show` no sabe escribirlas.
start_is_blocked() {
  local conditions
  if conditions=$(LC_ALL=C timeout --kill-after=1s 3s busctl --user --json=short get-property \
       org.freedesktop.systemd1 /org/freedesktop/systemd1/unit/omabotd_2eservice \
       org.freedesktop.systemd1.Unit Conditions 2>/dev/null) &&
     python3 -B -c '
import json
import sys

# Nombre, alternativa, negada y parámetro; el quinto campo es el último resultado.
wanted = ["ConditionPathExists", False, True, "/dev/null"]
try:
    blocked = any(entry[:4] == wanted for entry in json.loads(sys.argv[1])["data"])
except (ValueError, KeyError, TypeError):
    blocked = False
sys.exit(not blocked)
' "$conditions"; then
    return 0
  fi
  block_unverified=1
  return 1
}
# La salida que da omaBOT para un proyecto fuera de la carpeta personal: un ajuste propio que solo
# añade carpetas donde escribir. Con cualquier otra línea, una lista vacía o una carpeta del sistema,
# no se admite. Sin awk: el de cada distribución entiende expresiones distintas.
only_adds_folders() {
  local line folder found=0
  local plain='^ReadWritePaths=-?(/[^[:space:]%$\"'\'']*)$' quoted='^ReadWritePaths="-?(/[^%$\"'\'']*)"$'
  [[ "$1" == "$unit.d/"* && "${1#"$unit.d/"}" != */* && -f "$1" && ! -L "$1" ]] || return 1
  # Un byte nulo o un retorno de carro podría esconder otra directiva: `read` y systemd no
  # parten igual la línea. El tabulador sí se admite. grep no sirve: no ve el byte nulo.
  (($(LC_ALL=C tr -cd '\000-\010\013-\037\177' < "$1" | wc -c) == 0)) || return 1
  while IFS= read -r line || [[ -n "$line" ]]; do
    [[ ! "$line" =~ ^[[:space:]]*([#\;].*)?$ && "$line" != '[Service]' ]] || continue
    [[ "$line" =~ $plain || "$line" =~ $quoted ]] || return 1
    folder=${BASH_REMATCH[1]}
    case "$folder/" in
      //|*//*/|*/./*|*/../*|/usr/*|/etc/*) return 1 ;;
    esac
    found=1
  done < "$1"
  ((found))
}
# Algunas distribuciones ajustan todos los servicios de usuario desde /usr/lib (en Fedora,
# 10-timeout-abort.conf). Solo se admiten esos ficheros y los que solo añaden carpetas; cualquier
# otro se rechaza y se recuerda.
check_dropins() {
  local found=$1 expected=$2 entry entries=() others=()
  # systemctl separa las rutas con espacios y entrecomilla las que llevan alguno dentro:
  # sus trozos no encajan aquí y se rechazan.
  read -r -a entries <<< "$found"
  general_dropins=()
  for entry in "${entries[@]}"; do
    if [[ "$entry" =~ ^/usr/lib/systemd/user/service\.d/[^/]+\.conf$ ]] || only_adds_folders "$entry"; then
      general_dropins+=("$entry")
    else
      others+=("$entry")
    fi
  done
  [[ "${others[*]}" != "$expected" ]] || return 0
  for entry in "${others[@]}"; do
    if [[ "$entry" != "$expected" ]]; then rejected_dropin=$entry; break; fi
  done
  return 1
}
explain_rejected_dropin() {
  if ((block_unverified)); then
    echo "No se pudo comprobar que el bloqueo temporal de arranque de omaBOT esté vigente. Sin él no es seguro cambiar los programas." >&2
    if ((${#general_dropins[@]})); then
      echo "Puede anularlo uno de los ajustes generales de systemd de este equipo:" >&2
      printf '  %s\n' "${general_dropins[@]}" >&2
    fi
  fi
  [[ -n "$rejected_dropin" ]] || return 0
  printf 'systemd aplica a omaBOT un ajuste que el instalador no admite: %s\n' "$rejected_dropin" >&2
  echo "Revísalo, porque puede cambiar cómo arranca omaBOT. Si no lo necesitas, retíralo, ejecuta systemctl --user daemon-reload y repite la instalación." >&2
}
check_loaded_unit() {
  local snapshot=$1 command=$2 expected_dropin=${3:-}
  check_dropins "$(property DropInPaths "$snapshot")" "$expected_dropin" || return 1
  [[ -z "$expected_dropin" ]] || start_is_blocked || return 1
  [[ $(property LoadState "$snapshot") == loaded &&
     $(property NeedDaemonReload "$snapshot") == no &&
     $(property FragmentPath "$snapshot") == "$unit" &&
     -z $(property EnvironmentFiles "$snapshot") &&
     -z $(property UnsetEnvironment "$snapshot") &&
     ! $(property Environment "$snapshot") =~ (^|[[:space:]])(HOME|XDG_DATA_HOME|XDG_RUNTIME_DIR|OMABOT_DATA_DIR|OMABOT_SOCKET)= &&
     $(property ExecStart "$snapshot") == "{ path=$command ; argv[]=$command ; "* ]]
}
check_process() {
  local snapshot=$1 command=$2 pid
  check_loaded_unit "$snapshot" "$command" &&
    [[ $(property Environment "$snapshot") =~ (^|[[:space:]])OMABOT_INSTALLATION_ID=$installation_id($|[[:space:]]) ]] || return 1
  pid=$(property MainPID "$snapshot")
  [[ $(property ActiveState "$snapshot") == active && "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
  python3 -B - "$pid" "$command" "$data_dir" "$service_socket" "$installation_id" <<'PY'
import os
from pathlib import Path
import socket
import struct
import sys

pid, command, data, location, installation = sys.argv[1:]
proc = Path("/proc") / pid
try:
    if not os.path.samefile(proc / "exe", command):
        sys.exit(1)
    if (proc / "cmdline").read_bytes() != os.fsencode(command) + b"\0":
        sys.exit(1)
    env = dict(item.split(b"=", 1) for item in (proc / "environ").read_bytes().split(b"\0") if b"=" in item)
    def value(key):
        return os.fsdecode(env.get(key, b""))
    effective_data = value(b"OMABOT_DATA_DIR") or str(Path(value(b"XDG_DATA_HOME") or Path(value(b"HOME")) / ".local/share") / "omabot")
    effective_socket = value(b"OMABOT_SOCKET") or str(Path(value(b"XDG_RUNTIME_DIR")) / "omabot/omabotd.sock")
    if effective_data != data or effective_socket != location or value(b"OMABOT_INSTALLATION_ID") != installation:
        sys.exit(1)
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(1)
        conn.connect(location)
        peer, uid, _ = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")))
        sys.exit(0 if peer == int(pid) and uid == os.geteuid() else 1)
except OSError:
    sys.exit(1)
PY
}
wait_for_service() {
  local command=$1 cli=$2 snapshot deadline=$((SECONDS + 30))
  while ((SECONDS < deadline)); do
    if snapshot=$(read_service) &&
       check_process "$snapshot" "$command" &&
       OMABOT_SOCKET="$service_socket" probe "$cli" &&
       [[ $(read_service) == "$snapshot" ]] &&
       check_process "$snapshot" "$command"; then
      return 0
    fi
    sleep 1
  done
  return 1
}

if ((verify_service)); then
  bin_dir="$HOME/.local/bin"
  unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/omabotd.service"
  wait_for_service "$bin_dir/omabotd" "$bin_dir/omabot" || {
    explain_rejected_dropin
    fail_install "El socket no responde desde la unidad, ejecutable y perfil esperados. No habilites el servicio."
  }
  echo "El servicio de omaBOT está activo y responde desde el perfil esperado."
  exit 0
fi

complete=0
if ((!uninstall)) && [[ -z "$source_dir" ]]; then complete=1; fi
service=0
if ((complete && !without_service)); then service=1; fi

# El ayudante conoce los paquetes de cada distribución; aquí solo se enseña lo que diga.
linux_helper="$repo_root/scripts/entorno-linux.sh"
linux_session() { "$BASH" "$linux_helper" --mensaje-sesion; }
# Sin --sin-servicio revisa también el servicio de usuario.
check_linux() {
  local report
  if ((build)); then set -- --build "$@"; fi
  if report=$("$BASH" "$linux_helper" "$@" 2>&1); then return 0; fi
  printf '%s\n\n' "$report" >&2
  return 1
}
fail_session() {
  check_linux || fail_install "$1 No se ha instalado nada."
  fail_install "$1 $(linux_session) También puedes usar --sin-servicio."
}

preflight() {
  local available required=0 path parent
  ((EUID != 0)) || fail_install "No se permite --build como root ni instalar como root. Ejecútalo sin sudo."
  [[ -f "$linux_helper" ]] ||
    fail_install "Falta scripts/entorno-linux.sh. Descomprime el paquete completo o usa una copia completa del código."
  if ((build)); then
    [[ -f "$repo_root/Cargo.toml" ]] || fail_install "El paquete ya está compilado. Ejecuta ./install.sh sin --build."
  fi
  check_linux --sin-servicio ||
    fail_install "No se ha instalado nada. Resuelve lo anterior y repite la orden."
  if ((build)); then
    (cd -- "$repo_root" && RUSTUP_AUTO_INSTALL=0 cargo --version && RUSTUP_AUTO_INSTALL=0 rustc --version) >/dev/null 2>&1 ||
      fail_install "Falta la toolchain de Rust indicada en rust-toolchain.toml. Ejecuta cargo --version desde el checkout para prepararla."
  else
    source_dir=$script_dir
    for name in omabot omabotd omabot-desktop; do
      [[ -f "$source_dir/$name" && -x "$source_dir/$name" ]] ||
        fail_install "Falta $name. Descomprime el paquete completo o usa scripts/install.sh --build desde el código."
      required=$((required + $(stat -Lc '%s' -- "$source_dir/$name")))
    done
  fi
  for path in "$HOME/.local/bin" "${XDG_DATA_HOME:-$HOME/.local/share}" "${XDG_CONFIG_HOME:-$HOME/.config}" "${TMPDIR:-/tmp}"; do
    parent=$path
    [[ "$parent" == /* ]] || fail_install "Las rutas de instalación deben ser absolutas."
    while [[ ! -d "$parent" ]]; do parent=${parent%/*}; parent=${parent:-/}; done
    available=$(df -Pk -- "$parent" | awk 'END { print $4 }')
    [[ "$available" =~ ^[0-9]+$ ]] && ((available >= required / 1024 + 16384)) ||
      fail_install "No hay espacio suficiente en $parent. Libera espacio y repite la instalación."
  done
  if ((build)); then
    for path in "${TMPDIR:-/tmp}" "$repo_root"; do
      available=$(df -Pk -- "$path" | awk 'END { print $4 }')
      ((available >= 8388608)) || fail_install "Deja al menos 8 GiB libres en $path para compilar."
    done
  fi
}

unit=
service_before=
data_dir=
service_socket=
installed_service=0
if ((complete)); then
  preflight
  if ((service)); then
    command -v systemctl >/dev/null ||
      fail_session "No está disponible el inicio automático de tu sesión."
    manager_env=$(systemd 3s show-environment 2>/dev/null) ||
      fail_session "No responde el inicio automático de tu sesión."
    manager_value() { sed -n "s/^$1=//p" <<< "$manager_env"; }
    manager_home=$(manager_value HOME)
    if [[ -z "$manager_home" ]]; then
      manager_home=$(python3 -B -c 'import os, pwd; print(pwd.getpwuid(os.geteuid()).pw_dir)')
    fi
    [[ "$manager_home" == "$HOME" ]] ||
      fail_install "El HOME del gestor no coincide con esta terminal. Usa una terminal de tu sesión gráfica."
    data_home=$(manager_value XDG_DATA_HOME)
    runtime=$(manager_value XDG_RUNTIME_DIR)
    data_override=$(manager_value OMABOT_DATA_DIR)
    data_dir=${data_override:-${data_home:-$HOME/.local/share}/omabot}
    service_socket=$(manager_value OMABOT_SOCKET)
    [[ -n "$service_socket" || "$runtime" == /* ]] ||
      fail_install "El gestor no declara la ruta de ejecución. $(linux_session)"
    service_socket=${service_socket:-$runtime/omabot/omabotd.sock}
    [[ "$data_dir" == /* && "$service_socket" == /* ]] ||
      fail_install "El servicio tiene rutas de datos o socket que no se pueden verificar."
    unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/omabotd.service"
    manager_config=$(manager_value XDG_CONFIG_HOME)
    [[ "${manager_config:-$HOME/.config}/systemd/user/omabotd.service" == "$unit" ]] ||
      fail_install "El inicio automático usa otra configuración. Usa una terminal de tu sesión gráfica."
    service_before=$(read_service 2>/dev/null) ||
      fail_install "No se pudo consultar el inicio automático de omaBOT."
    if [[ $(property LoadState) == not-found && $(property ActiveState) =~ ^(inactive|failed)$ &&
       $(property MainPID) == 0 && -z $(property FragmentPath) &&
       ! -e "$unit" && ! -L "$unit" ]]; then
      installed_service=0
    elif [[ $(property LoadState) == loaded && -f "$unit" && ! -L "$unit" ]]; then
      installed_service=1
    else
      fail_install "Ya hay una configuración de arranque de omaBOT que no se puede reconocer. No se cambiará."
    fi
  fi
  if ((without_service)); then
    echo "Se preparará una copia separada de omaBOT, sin modificar los programas instalados, el lanzador ni el servicio."
    confirm_install "¿Preparar la copia?"
  elif ((!yes && !installed_service)) && [[ ! -e "$HOME/.local/bin/omabot" && ! -t 0 ]]; then
    fail_install "No hay terminal para confirmar. Usa --yes si aceptas este plan."
  fi
fi

build_dir=
cleanup_build() {
  if [[ -n "$build_dir" ]]; then rm -rf -- "$build_dir"; fi
}
trap 'cleanup_build; cleanup_web' EXIT

# Solo reproducimos fragmentos conocidos. Una línea suelta puede ser el valor
# de una credencial multilínea. El estado 42 indica una descarga reintentable.
run_build_step() {
  local failure=$1 retry='scripts/install.sh --build' tool=$2
  local -a result
  shift
  if "$@" 2>&1 | awk -v tool="$1" -v action="$2" '
    function show(pattern) {
      if (match(line, pattern))
        print substr($0, RSTART, RLENGTH)
    }
    BEGIN {
      npm_network = "eai_again|enotfound|econnreset|etimedout|econnrefused|esockettimedout"
      auth = "authentication required|failed to authenticate|ssh-agent|e401|e403"
      local_error = "\\(os error (13|1)\\)"
      denied = "permission denied( \\(publickey\\))?|operation not permitted|eacces|eperm"
      transient = "transferred a partial file|timeout was reached|timed out|could not resolve host|connection reset|failed to connect|connection refused"
    }
    {
      line = tolower($0)
      if (line ~ auth || line ~ denied || line ~ local_error ||
          line ~ /http response.*(: |got |status code )4[0-9][0-9]|checksum .*failed/)
        non_retryable = 1
      if (tool == "npm" && action == "ci" &&
          line ~ ("^npm (err!|error) code (" npm_network ")([[:space:]]|$)"))
        network = 1
      if (tool == "cargo") {
        # Una advertencia recuperada no explica un error posterior.
        if (line ~ /^error(:|\[)/) {
          download = 0
          network = 0
        }
        if (line ~ /^(error: |  +)(failed to (download|fetch)|download of .* failed)/)
          download = 1
        if (download && line ~ /^(error: |  +)/ &&
            (line ~ transient || line ~ /http response.*(: |got |status code )5[0-9][0-9]/))
          network = 1
      }
      show(auth)
      show("(" denied ")( " local_error ")?|" local_error)
      show(npm_network "|eusage|eresolve|enoent|eintegrity|elifecycle")
      show("^error\\[e[0-9][0-9][0-9][0-9]\\](: mismatched types)?|failed to download|failed to fetch|could not compile")
      show(transient)
      if (line ~ /http response/) show("(got |status code |: )[45][0-9][0-9]")
      fflush()
    }
    END { if (network && !non_retryable) exit 42 }
  ' >&2; then
    return 0
  else
    result=("${PIPESTATUS[@]}")
  fi
  if ((result[1] != 0 && result[1] != 42)); then
    fail_install "No se pudo procesar el diagnóstico de $tool."
  fi
  if ((result[0] == 0)); then return 0; fi
  if ((result[1] == 42)); then
    if ((without_service)); then retry+=' --sin-servicio'; fi
    if [[ $tool == cargo ]]; then tool=Cargo; fi
    echo "Falló la descarga de dependencias con $tool. No se han cambiado los programas ni el servicio." >&2
    echo "Comprueba la conexión, el DNS y el proxy. Cuando vuelva la conexión, reintenta desde la raíz del código con $retry" >&2
  else
    echo "$failure" >&2
  fi
  return "${result[0]}"
}

# --build siempre pasa antes por preflight, que rechaza root y comprueba las herramientas.
build_release() {
  trap 'exit 130' INT
  trap 'exit 143' TERM
  build_dir=$(mktemp -d "${TMPDIR:-/tmp}/omabot-release.XXXXXXXX")
  resolve_dir build_dir "$build_dir"
  (
    cd -- "$repo_root/apps/desktop"
    run_build_step "No se pudieron preparar las dependencias del frontend." npm ci --no-audit --no-fund
    run_build_step "No se pudo compilar el frontend." npm run build
    if [[ -f package.json ]] && python3 -B -c 'import json; import sys; sys.exit(0 if json.load(open("package.json")).get("scripts", {}).get("build:web") else 1)' 2>/dev/null; then
      run_build_step "No se pudo compilar la interfaz web local." npm run build:web
      [[ -d dist-web && -f dist-web/index.html ]] || {
        echo "La compilación web no produjo apps/desktop/dist-web/index.html." >&2
        return 1
      }
      mkdir -p -- "$build_dir/web"
      cp -a -- dist-web/. "$build_dir/web/"
      web_available=1
    fi
  )
  if [[ -d "$build_dir/web" ]]; then web_available=1; fi
  (
    cd -- "$repo_root"
    CARGO_BUILD_BUILD_DIR="$build_dir/target" \
      RUSTUP_AUTO_INSTALL=0 run_build_step "No se pudo compilar omaBOT con Cargo." \
      cargo build --release --locked --target-dir "$build_dir/target" \
      -p omabotd -p omabot-cli -p omabot-desktop --features omabot-desktop/custom-protocol
  )
  source_dir="$build_dir/target/release"
  [[ -d "$source_dir" ]] || {
    echo "Cargo no produjo la salida release esperada. Comprueba si hay un target de compilación configurado." >&2
    return 1
  }
  trap - INT TERM
}

web_available=0
web_data_home=${XDG_DATA_HOME:-"$HOME/.local/share"}
web_target=
if [[ "$web_data_home" == /* ]]; then
  web_target="$web_data_home/omabot-web"
else
  echo "Aviso: XDG_DATA_HOME no es una ruta absoluta; se omite la interfaz web local." >&2
  web_available=0
fi
web_stage=
cleanup_web() {
  [[ -n "$web_stage" ]] && rm -rf -- "$web_stage"
  return 0
}

if [[ "$uninstall" == 1 ]]; then
  [[ -z "$source_dir" && "$build" == 0 && "$without_service" == 0 ]] || usage
else
  ((complete)) || [[ "$yes" == 0 && "$build" == 0 ]] || usage
  if [[ "$build" == 1 ]]; then
    [[ -z "$source_dir" ]] || usage
    build_release
  else
    [[ -n "$source_dir" ]] || usage
  fi
  [[ -d "$source_dir" ]] || { echo "No existe el directorio de binarios indicado." >&2; exit 1; }
  resolve_dir source_dir "$source_dir"
  names=(omabotd omabot)
  if [[ "$build" == 1 || ( -f "$source_dir/omabot-desktop" && -x "$source_dir/omabot-desktop" ) ]]; then
    names+=(omabot-desktop)
    desktop_available=1
  else
    desktop_available=0
  fi
  if ((!build)) || ((!web_available)); then
    echo "Aviso: no hay una interfaz web compilada en esta copia; se omite su instalación." >&2
    web_available=0
  fi
  for name in "${names[@]}"; do
    [[ -f "$source_dir/$name" && -x "$source_dir/$name" ]] || {
      echo "Falta el binario obligatorio ejecutable: $name" >&2
      exit 1
    }
  done
fi

if ((without_service)); then
  mkdir -p -- "$HOME/.local" 2>/dev/null ||
    fail_install 'No se puede preparar la carpeta ~/.local. Comprueba el tipo y los permisos con: ls -ld "$HOME/.local". Corrige el problema y repite la orden de instalación.'
  staged=$(mktemp -d "$HOME/.local/omabot-preparado.XXXXXXXX" 2>/dev/null) ||
    fail_install 'No se pudo crear la carpeta temporal de omaBOT en ~/.local. Comprueba que tienes espacio y permisos de escritura con: ls -ld "$HOME/.local". Corrige el problema y repite la orden de instalación.'
  for name in "${names[@]}"; do
    if ! install -m 755 -- "$source_dir/$name" "$staged/$name" 2>/dev/null; then
      rm -rf -- "$staged"
      fail_install "No se pudo copiar $name a la carpeta temporal de omaBOT. Comprueba que ~/.local tiene espacio y permisos de escritura con: ls -ld \"\$HOME/.local\". Corrige el problema y repite la orden de instalación."
    fi
  done
  if ((web_available)); then
    if ! mkdir -p -- "$staged/web" 2>/dev/null; then
      rm -rf -- "$staged"
      fail_install 'No se pudo crear la carpeta de la interfaz web en la preparación temporal de omaBOT.'
    fi
    if ! cp -a -- "$build_dir/web/." "$staged/web/" 2>/dev/null; then
      rm -rf -- "$staged"
      fail_install 'No se pudo copiar la interfaz web a la carpeta temporal de omaBOT.'
    fi
  fi
  printf 'Programas preparados en %q. No se ha publicado ni arrancado nada.\n' "$staged"
  echo "Para actualizar, detén la instancia y verifica una copia de su base antes de cambiar la unidad. Consulta la guía del servicio."
  exit 0
fi

if ((!uninstall && !complete)); then
  echo 'Aviso: con DIRECTORIO solo se copian los programas. omaBOT no se podrá actualizar después desde la aplicación ni con «omabot actualizar», aunque añadas el servicio a mano.' >&2
  echo 'Si quieres actualizaciones, usa la instalación completa: ./install.sh en el paquete o scripts/install.sh --build en el código.' >&2
fi

requested_bin_dir="$HOME/.local/bin"
if [[ "$uninstall" != 1 && ! -d "$requested_bin_dir" ]]; then
  mkdir -p -- "$requested_bin_dir" 2>/dev/null ||
    fail_install 'No se puede preparar ~/.local/bin. Comprueba el tipo y los permisos con: ls -ld "$HOME/.local" "$HOME/.local/bin". Corrige el problema y repite la orden de instalación.'
fi
if [[ -d "$requested_bin_dir" ]]; then
  # La raíz elegida puede ser un enlace de dotfiles. Resolverla una vez y usar desde aquí
  # la ruta resuelta para registro, publicación y retirada.
  resolve_dir bin_dir "$requested_bin_dir"
else
  bin_dir=$requested_bin_dir
fi
[[ "$bin_dir" != *$'\t'* && "$bin_dir" != *$'\n'* ]] || {
  echo "La ruta de ~/.local/bin contiene caracteres no admitidos por el registro." >&2
  exit 1
}

registry="$bin_dir/.omabot-install-v1"
registry_owner="$registry/.created-by-install-v1"
registry_token=
registry_owned=0
if [[ -e "$registry" || -L "$registry" ]]; then
  [[ -d "$registry" && ! -L "$registry" ]] || {
    echo "El registro de instalación no es un directorio normal; no se modifica." >&2
    exit 1
  }
  if [[ -e "$registry_owner" || -L "$registry_owner" ]]; then
    [[ -f "$registry_owner" && ! -L "$registry_owner" ]] || {
      echo "El identificador del registro no es un fichero normal; no se modifica." >&2
      exit 1
    }
    registry_token=$(cat -- "$registry_owner")
    [[ "$registry_token" =~ ^[0-9a-f]{32}$ ]] || {
      echo "El identificador del registro no es válido; no se modifica." >&2
      exit 1
    }
    registry_owned=1
  fi
fi

# Leer por stdin evita que sha256sum escape la salida cuando el nombre contiene saltos.
hash_file() { sha256sum < "$1" | { read -r sum _; printf '%s' "$sum"; }; }
file_identity() {
  local info digest
  info=$(stat -Lc '%d:%i' -- "$1") || return 1
  digest=$(hash_file "$1") || return 1
  printf '%s:%s' "$info" "$digest"
}
candidate_identity() {
  local info
  if [[ -L "$1" ]]; then
    info=$(stat -c '%d:%i' -- "$1") || return 1
    printf 'symlink:%s:%s' "$info" "$(readlink -- "$1")"
  elif [[ -f "$1" ]]; then
    printf 'file:%s' "$(file_identity "$1")"
  elif [[ -e "$1" ]]; then
    printf 'other:%s' "$(stat -c '%d:%i:%F' -- "$1")"
  else
    printf 'missing'
  fi
}
dir_identity() { stat -Lc '%d:%i' -- "$1"; }
publication_identity() {
  local identity
  identity=$(candidate_identity "$1") || return 1
  if [[ "$identity" == file:* ]]; then
    identity+=":$(stat -Lc '%a' -- "$1")" || return 1
  fi
  printf '%s' "$identity"
}
systemctl_properties() {
  LC_ALL=C timeout --kill-after=1s 3s systemctl --user show omabotd \
    --property=LoadState,ActiveState,MainPID,FragmentPath,NeedDaemonReload 2>&1
}
systemctl_reports_no_user_manager() {
  # El último texto es el de timeout en uutils, las coreutils de Ubuntu 26.04.
  case "$1" in
    *"Failed to connect to bus: No medium found"|*"Failed to connect to bus: No such file or directory"|*"systemctl: command not found"|*"timeout: failed to run command 'systemctl': No such file or directory"*|*"timeout: failed to execute process: No such file or directory"*) return 0 ;;
    *) return 1 ;;
  esac
}
cli_response_confirms_no_installed_unit() {
  local response=$1 first second
  [[ "$response" == *$'\n'* ]] || return 1
  first=${response%%$'\n'*}
  second=${response#*$'\n'}
  [[ "$second" != *$'\n'* &&
     "$first" == 'Unidad:   no instalada (omabot service install)' &&
     "$second" == 'Systemd:  no disponible ('*')' ]]
}
cli_probe_confirms_no_installed_unit() {
  local response cli_probe_status
  if response=$(timeout --kill-after=1s 3s "$omabot_bin" service status 2>&1); then
    cli_probe_status=0
  else
    cli_probe_status=$?
  fi
  ((cli_probe_status == 0)) || return 1
  cli_response_confirms_no_installed_unit "$response"
}
slot_dir() { printf '%s/%s' "$registry" "$1"; }
new_token() { od -An -N16 -tx1 /dev/urandom | tr -d ' \n'; }

ensure_slot() {
  local name=$1 slot marker token
  slot=$(slot_dir "$name")
  marker="$slot/.created-by-install-v1"
  if [[ ! -e "$slot" && ! -L "$slot" ]]; then
    if mkdir -m 700 -- "$slot"; then
      token=$(new_token)
      (umask 077; printf '%s\n' "$token" > "$marker")
    fi
  fi
  [[ -d "$slot" && ! -L "$slot" ]] || { echo "El registro de $name no es un directorio normal." >&2; return 1; }
  if [[ -e "$marker" || -L "$marker" ]]; then
    [[ -f "$marker" && ! -L "$marker" && "$(cat -- "$marker")" =~ ^[0-9a-f]{32}$ ]] || {
      echo "El identificador del registro de $name no es válido." >&2
      return 1
    }
  else
    echo "El registro de $name no está acreditado; no se modifica." >&2
    return 1
  fi
}

accredited_slot() {
  local name=$1 slot marker token
  slot=$(slot_dir "$name")
  marker="$slot/.created-by-install-v1"
  [[ -d "$slot" && ! -L "$slot" && -f "$marker" && ! -L "$marker" ]] || return 1
  token=$(cat -- "$marker")
  [[ "$token" =~ ^[0-9a-f]{32}$ ]]
}

valid_version_record() {
  local name=$1 record=$2 slot base expected
  slot=$(slot_dir "$name")
  accredited_slot "$name" && [[ "$record" == "$slot"/version-* ]] || return 1
  [[ -f "$record" && ! -L "$record" ]] || return 1
  base=${record##*/}
  expected=${base#version-}
  [[ "$base" == "version-$expected" && "$expected" =~ ^[0-9a-f]{64}$ ]] || return 1
  [[ "$(hash_file "$record")" == "$expected" ]]
}

# Cada slot admite una sola ruta relativa. Su entrada v1 se prepara antes del
# rename del binario: solo está publicada si el destino coincide con el enlace
# de la versión. Un corte antes del rename conserva la versión anterior como
# prueba y un corte después no deja un binario nuevo sin acreditar.
path_entry() { printf 'omabot-path-v1\t%s\t%s\n' "$1" "$2"; }

path_version() {
  local name=$1 slot entry version path digest
  slot=$(slot_dir "$name")
  entry="$slot/path-v1"
  accredited_slot "$name" && [[ -f "$entry" && ! -L "$entry" ]] || return 1
  IFS=$'\t' read -r version path digest < "$entry" || return 1
  [[ "$version" == omabot-path-v1 && "$path" == "$name" && "$digest" =~ ^[0-9a-f]{64}$ ]] || return 1
  cmp -s -- "$entry" <(path_entry "$name" "$digest") || return 1
  printf '%s/version-%s' "$slot" "$digest"
}

checked_path_version() {
  local name=$1 entry previous
  entry="$(slot_dir "$name")/path-v1"
  if [[ -e "$entry" || -L "$entry" ]]; then
    previous=$(path_version "$name") && valid_version_record "$name" "$previous" || {
      echo "La entrada de ruta de $name no es válida; se conserva sin cambios." >&2
      return 1
    }
    printf '%s' "$previous"
  fi
}

write_path_entry() {
  local name=$1 digest=$2 slot previous
  slot=$(slot_dir "$name")
  previous=$(checked_path_version "$name") || return 1
  [[ "$previous" != "$slot/version-$digest" ]] || return 0
  (umask 077; path_entry "$name" "$digest" > "$operation_dir/path-v1")
  mv -fT -- "$operation_dir/path-v1" "$slot/path-v1"
}

clear_path_entry() {
  local name=$1 record
  record=$(path_version "$name") && valid_version_record "$name" "$record" || return 0
  rm -- "$(slot_dir "$name")/path-v1"
}

cleanup_owned_slot() {
  local name=$1 slot marker token
  slot=$(slot_dir "$name")
  marker="$slot/.created-by-install-v1"
  [[ -d "$slot" && ! -L "$slot" && -f "$marker" && ! -L "$marker" ]] || return 0
  token=$(cat -- "$marker")
  [[ "$token" =~ ^[0-9a-f]{32}$ ]] || return 0
  shopt -s nullglob dotglob
  local entries=("$slot"/*)
  shopt -u nullglob dotglob
  if ((${#entries[@]} == 1)) && [[ "${entries[0]}" == "$marker" ]]; then
    rm -- "$marker"
    rmdir -- "$slot" 2>/dev/null || true
  fi
}

owned_by_record() {
  local name=$1 target=$2 slot record base expected
  slot=$(slot_dir "$name")
  accredited_slot "$name" && [[ -f "$target" && ! -L "$target" ]] || return 1
  if record=$(path_version "$name") && [[ "$target" -ef "$record" ]] && valid_version_record "$name" "$record"; then
    return 0
  fi
  for record in "$slot"/version-*; do
    [[ -e "$record" ]] || continue
    valid_version_record "$name" "$record" && [[ "$target" -ef "$record" ]] || continue
    base=${record##*/}
    expected=${base#version-}
    [[ "$expected" =~ ^[0-9a-f]{64}$ ]] || continue
    [[ "$(hash_file "$target")" == "$expected" ]] && return 0
  done
  return 1
}

version_record() { printf '%s/%s/version-%s' "$registry" "$1" "$2"; }

recover_pending() {
  local name=$1 target="$bin_dir/$1" slot record
  slot=$(slot_dir "$name")
  if [[ -L "$slot" ]]; then
    echo "El registro de $name es un enlace; no se modifica." >&2
    return 1
  fi
  [[ -e "$slot" ]] || return 0
  if ! accredited_slot "$name"; then
    echo "El registro de $name no está acreditado; no se modifica." >&2
    return 1
  fi
  for record in "$slot"/version-*; do
    [[ -e "$record" || -L "$record" ]] || continue
    valid_version_record "$name" "$record" || {
      echo "Registro inválido para $name; no se modifica." >&2
      return 1
    }
    if [[ -e "$target" || -L "$target" ]] && ! owned_by_record "$name" "$target"; then
      echo "$target cambió desde la última operación; se conserva junto con el registro." >&2
      return 1
    fi
  done
}

cleanup_old_records() {
  local name=$1 target="$bin_dir/$1" record slot
  [[ "${retain_records:-0}" == 0 ]] || return 0
  slot=$(slot_dir "$name")
  accredited_slot "$name" || return 0
  for record in "$slot"/version-*; do
    [[ -e "$record" ]] || continue
    valid_version_record "$name" "$record" || continue
    if [[ ! -f "$target" || ! "$target" -ef "$record" ]]; then rm -- "$record"; fi
  done
}

publish_binary() {
  local name=$1 source=$2 target="$bin_dir/$1" record digest
  if ((complete)); then profile_guard_held || return 1; fi
  ensure_slot "$name"
  digest=$(hash_file "$source")
  record=$(version_record "$name" "$digest")
  if [[ -e "$target" || -L "$target" ]]; then
    owned_by_record "$name" "$target" || {
      echo "$target ya existe y no pertenece a esta instalación; no se modifica." >&2
      return 1
    }
    if [[ -f "$record" && "$target" -ef "$record" && "$(hash_file "$target")" == "$digest" ]]; then
      if ((complete)); then profile_guard_held || return 1; fi
      write_path_entry "$name" "$digest"
      cleanup_old_records "$name"
      return 0
    fi
  fi
  if [[ -e "$record" || -L "$record" ]]; then
    [[ -f "$record" && ! -L "$record" && "$(hash_file "$record")" == "$digest" ]] || {
      echo "El registro de $name no coincide con su contenido; no se modifica." >&2
      return 1
    }
    ln -- "$record" "$operation_dir/$name"
  else
    cp -- "$source" "$operation_dir/$name"
    chmod 755 "$operation_dir/$name"
    if ((complete)); then profile_guard_held || return 1; fi
    ln -- "$operation_dir/$name" "$record"
  fi
  if ((complete)); then profile_guard_held || return 1; fi
  write_path_entry "$name" "$digest"
  if ((complete)); then
    published[$name]=$(publication_identity "$record")
    ln -- "$record" "$operation_dir/new-$name"
    printf 'publicación prevista %q %q\n' "$target" "${published[$name]}" >> "$operation_dir/recovery"
  fi
  if ((complete)); then profile_guard_held || return 1; fi
  mv -fT -- "$operation_dir/$name" "$target"
  owned_by_record "$name" "$target" || {
    echo "No se pudo verificar la publicación de $name; se conserva el registro." >&2
    return 1
  }
  cleanup_old_records "$name"
}

remove_binary() {
  local name=$1 target="$bin_dir/$1" slot record
  slot=$(slot_dir "$name")
  if ! recover_pending "$name"; then return 1; fi
  if [[ ! -e "$target" && ! -L "$target" ]]; then
    clear_path_entry "$name"
    cleanup_old_records "$name"
    return 0
  fi
  owned_by_record "$name" "$target" || {
    echo "Se conserva $target: no coincide en identidad y contenido con el registro." >&2
    return 1
  }
  rm -- "$target"
  clear_path_entry "$name"
  for record in "$slot"/version-*; do
    [[ -e "$record" ]] || continue
    valid_version_record "$name" "$record" && rm -- "$record"
  done
}

cleanup_registry() {
  local name slot marker_value
  [[ "$registry_owned" == 1 && -n "$registry_token" && -f "$registry_owner" && ! -L "$registry_owner" ]] || return 0
  marker_value=$(cat -- "$registry_owner")
  [[ "$marker_value" == "$registry_token" ]] || return 0
  for name in omabotd omabot omabot-desktop; do
    cleanup_owned_slot "$name"
  done
  shopt -s nullglob dotglob
  local entries=("$registry"/*)
  shopt -u nullglob dotglob
  if ((${#entries[@]} == 1)) && [[ "${entries[0]}" == "$registry_owner" ]]; then
    rm -- "$registry_owner"
    rmdir -- "$registry" 2>/dev/null || true
  fi
}

operation_dir=
operation_identity=
cleanup_operation() {
  [[ -n "$operation_dir" && -d "$operation_dir" && ! -L "$operation_dir" ]] || return 0
  [[ "$(stat -c '%d:%i' -- "$operation_dir")" == "$operation_identity" ]] || return 0
  rm -rf -- "$operation_dir"
}
trap 'cleanup_build; cleanup_operation; cleanup_web' EXIT

if [[ -d "$bin_dir" && ! -L "$bin_dir" ]]; then
  exec 9<"$bin_dir"
  flock -x 9
fi

for pending in "$bin_dir"/.omabot-install.*/recovery; do
  [[ ! -f "$pending" ]] ||
    fail_install "Hay una instalación interrumpida. Revisa el registro $pending antes de instalar o retirar omaBOT."
done

if [[ "$uninstall" == 1 ]]; then
  declare -a remove_plan=() keep_plan=() launcher_expected=() binary_expected=() binary_observed=()
  service_owned=0
  service_blocked=0
  launcher_blocked=0
  service_status=''
  service_properties=''
  service_missing_manager=0
  service_query_ok=0
  service_query_status=0
  bin_dir_identity=$(dir_identity "$bin_dir") || { echo "No se pudo identificar la carpeta de binarios." >&2; exit 1; }
  if [[ -d "$web_target" && ! -L "$web_target" ]]; then
    remove_plan+=("Interfaz web local: $web_target")
  elif [[ -e "$web_target" || -L "$web_target" ]]; then
    keep_plan+=("Interfaz web local ajena o no normal: $web_target")
  fi
  omabot_bin="$bin_dir/omabot"
  config_root=${XDG_CONFIG_HOME:-"$HOME/.config"}
  if [[ "$config_root" != /* ]]; then
    if [[ -x "$omabot_bin" ]] && owned_by_record omabot "$omabot_bin" &&
       service_status=$(timeout --kill-after=1s 3s "$omabot_bin" service status 2>&1); then
      cli_unit=${service_status%%$'\n'*}
      cli_unit=${cli_unit#Unidad:   }
      cli_unit=${cli_unit% (*}
      if [[ "$cli_unit" == /*/systemd/user/omabotd.service ]]; then
        unit="$cli_unit"
        config_root=${unit%/systemd/user/omabotd.service}
      else
        keep_plan+=("Unidad de servicio: la CLI no puede resolver XDG_CONFIG_HOME relativo")
        service_blocked=1
      fi
    else
      keep_plan+=("Unidad de servicio: no se pudo resolver XDG_CONFIG_HOME relativo con la CLI")
      service_blocked=1
    fi
  else
    unit="$config_root/systemd/user/omabotd.service"
  fi
  if [[ "$config_root" != /* ]]; then
    config_root="$HOME/.config"
  fi
  unit=${unit:-"$config_root/systemd/user/omabotd.service"}
  config_root_identity=missing
  if [[ -d "$config_root" ]]; then config_root_identity=$(dir_identity "$config_root") || exit 1; fi
  unit_path_info=
  if [[ -f "$unit" && ! -L "$unit" ]]; then
    unit_path_info=$(python3 - "$unit" <<'PY'
import shlex
import sys

values = {}
uncertain = False
try:
    with open(sys.argv[1], encoding="utf-8") as unit:
        for line in unit:
            if not line.startswith("Environment="):
                continue
            try:
                entries = shlex.split(line.split("=", 1)[1], posix=True)
            except ValueError:
                uncertain = True
                continue
            for entry in entries:
                key, separator, value = entry.partition("=")
                if separator and key in {"OMABOT_DATA_DIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME"}:
                    values[key] = value
except OSError:
    uncertain = True
for key in ("OMABOT_DATA_DIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME"):
    if key in values:
        print(f"{key}={values[key].encode('unicode_escape').decode('ascii')}")
if uncertain:
    print("__NO_DETERMINABLE_UNIT_PATHS__")
PY
    )
  fi
  unit_identity=
  cli_identity=
  if ((service_blocked)); then
    : # Ya hay un error de resolución de XDG_CONFIG_HOME relativo.
  elif service_properties=$(systemctl_properties); then
    service_query_ok=1
    properties=$(awk '
      index($0, "=") == 0 { bad=1; next }
      {
        split_at = index($0, "=")
        key = substr($0, 1, split_at - 1)
        value = substr($0, split_at + 1)
        if (key in values) bad=1
        values[key] = value
      }
      END {
        for (key in values) print key "=" values[key]
        if (bad) exit 1
      }' <<< "$service_properties") || properties=
    load_state=$(sed -n 's/^LoadState=//p' <<< "$properties")
    active_state=$(sed -n 's/^ActiveState=//p' <<< "$properties")
    main_pid=$(sed -n 's/^MainPID=//p' <<< "$properties")
    fragment=$(sed -n 's/^FragmentPath=//p' <<< "$properties")
    reload=$(sed -n 's/^NeedDaemonReload=//p' <<< "$properties")
    if [[ "$load_state" == not-found && "$active_state" == inactive && "$main_pid" == 0 &&
          -z "$fragment" && ! -e "$unit" && ! -L "$unit" ]]; then
      : # No hay unidad cargada ni fichero que retirar.
    elif [[ -x "$omabot_bin" ]] && owned_by_record omabot "$omabot_bin"; then
      if service_status=$("$omabot_bin" service status 2>&1) &&
         [[ "$(head -n 1 <<< "$service_status")" == "Unidad:   $unit (la de omaBOT)" &&
            "$load_state" == loaded && ( "$active_state" == inactive || "$active_state" == failed ) &&
            "$main_pid" == 0 && ( "$fragment" == "$unit" || "$fragment" -ef "$unit" ) &&
            "$reload" == no && -f "$unit" && ! -L "$unit" ]]; then
        service_owned=1
        unit_identity=$(file_identity "$unit") || service_owned=0
        cli_identity=$(file_identity "$omabot_bin") || service_owned=0
        [[ -n "$unit_identity" ]] || service_owned=0
        [[ -n "$cli_identity" ]] || service_owned=0
      else
        if [[ "$load_state" == loaded && ( "$active_state" != inactive && "$active_state" != failed || "$main_pid" != 0 ) ]]; then
          printf 'Puede haber bots trabajando. Espera a que terminen. Si es tu unidad de omaBOT, ejecuta `systemctl --user stop omabotd.service` y después `%q --uninstall`.\n' "$0" >&2
        fi
        keep_plan+=("Unidad de servicio: no se acredita parada ni titularidad propia")
        service_blocked=1
      fi
    else
      keep_plan+=("Unidad de servicio: no se puede comprobar sin el omabot instalado y acreditado")
      service_blocked=1
    fi
    if ((service_owned)); then remove_plan+=("Unidad de servicio: $unit"); fi
  else
    service_query_status=$?
    if ((service_query_status == 124 || service_query_status == 125 ||
         service_query_status == 126 || service_query_status >= 128)); then
      keep_plan+=("Unidad de servicio: el sondeo de systemd agotó el plazo o terminó por señal")
      service_blocked=1
    elif systemctl_reports_no_user_manager "$service_properties" &&
       [[ ! -e "$unit" && ! -L "$unit" ]] && [[ -x "$omabot_bin" ]] &&
       owned_by_record omabot "$omabot_bin" &&
       cli_probe_confirms_no_installed_unit; then
      service_missing_manager=1
      keep_plan+=("Servicio: gestor de usuario no accesible y no consta una unidad instalada")
    else
      keep_plan+=("Unidad de servicio: systemd no respondió con un estado verificable")
      service_blocked=1
    fi
  fi

  if launcher_plan=$(bash "$repo_root/packaging/desktop/install-links.sh" --list-owned); then
    launcher_root_path=
    launcher_root_id=
    while IFS=$'\t' read -r disposition path identity; do
      if [[ "$disposition" == raiz ]]; then
        launcher_root_path=$path
        launcher_root_id=$identity
        continue
      fi
      [[ -n "$path" ]] || continue
      launcher_expected+=("$path=$identity")
      if [[ "$disposition" == retirar ]]; then
        remove_plan+=("Lanzador: $path")
      elif [[ "$disposition" == conservar ]]; then
        keep_plan+=("Lanzador modificado o ajeno: $path")
      fi
    done <<< "$launcher_plan"
  else
    keep_plan+=("Lanzador: no se pudo comprobar el registro de propiedad")
    launcher_blocked=1
  fi

  for name in omabotd omabot omabot-desktop; do
    target="$bin_dir/$name"
    identity=$(candidate_identity "$target") || { keep_plan+=("Binario modificado o ajeno: no se pudo identificar $target"); continue; }
    binary_observed+=("$name=$identity")
    slot=$(slot_dir "$name")
    if [[ -L "$slot" || ( -e "$slot" && ! -d "$slot" ) ]]; then
      keep_plan+=("Binario modificado o ajeno: el registro de $name no es un directorio normal")
      continue
    fi
    [[ -e "$target" || -L "$target" ]] || continue
    if owned_by_record "$name" "$target"; then
      identity=$(file_identity "$target") || { keep_plan+=("Binario modificado o ajeno: $target"); continue; }
      binary_expected+=("$name=$identity")
      remove_plan+=("Binario: $target")
    else
      keep_plan+=("Binario modificado o ajeno: $target")
    fi
  done

  echo "Archivos de omaBOT que se retirarían:"
  if ((${#remove_plan[@]})); then
    printf '  - %s\n' "${remove_plan[@]}"
  else
    echo "  (ninguno)"
  fi
  if ((${#keep_plan[@]})); then
    echo "Se conservarán por no estar acreditados o haber cambiado:"
    printf '  - %s\n' "${keep_plan[@]}"
  fi

  data_dir=${OMABOT_DATA_DIR:-${XDG_DATA_HOME:-"$HOME/.local/share"}/omabot}
  config_dir="$config_root/omabot"
  report_preserved_data() {
    echo "Rutas del entorno actual: datos en $data_dir; configuración en $config_dir."
    echo "El servicio puede usar otras rutas; se conservan también las credenciales del llavero."
    if [[ -n "$unit_path_info" ]]; then
        unit_paths_heading=0
        while IFS= read -r entry; do
          if [[ "$entry" == __NO_DETERMINABLE_UNIT_PATHS__ ]]; then
            echo "No se pudieron determinar todas las rutas indicadas por la unidad."
          else
            if ((unit_paths_heading == 0)); then
              echo "Rutas indicadas por la unidad:"
              unit_paths_heading=1
            fi
            printf '  - %s\n' "$entry"
          fi
        done <<< "$unit_path_info"
    fi
  }

  if ((service_blocked || launcher_blocked)); then
    echo "No se puede retirar el servicio o verificar el lanzador con seguridad; no se ha quitado nada. Corrige el estado y vuelve a iniciar la retirada." >&2
    report_preserved_data
    exit 1
  fi
  if ((${#remove_plan[@]} == 0)); then
    echo "No hay nada acreditado que quitar."
    report_preserved_data
    exit 0
  fi
  if ((service_owned)); then
    echo "El instalador no puede determinar cuántos bots están trabajando. El servicio debe estar parado para retirarlo; pararlo puede interrumpir lo que estén haciendo los bots."
  elif ((service_missing_manager)); then
    echo "No hay gestor systemd de usuario accesible y no consta una unidad instalada."
  fi

  if [[ "$yes" != 1 ]]; then
    if [[ ! -t 0 ]]; then
      echo "No hay terminal interactiva; no se ha quitado nada. Usa --uninstall --yes para confirmar explícitamente." >&2
      report_preserved_data
      exit 2
    fi
    read -r -p "¿Retirar lo anterior? [s/N] " answer || answer=
    [[ "$answer" == [sS] || "$answer" == [sS][iI] ]] || {
      echo "Desinstalación cancelada; no se ha quitado nada."
      report_preserved_data
      exit 0
    }
  fi

  # El consentimiento cubre solo las mismas raíces y archivos que se mostraron en el plan.
  [[ "$(dir_identity "$bin_dir")" == "$bin_dir_identity" ]] || {
    echo "La carpeta de binarios cambió desde la confirmación; no se ha quitado nada." >&2
    report_preserved_data; exit 1;
  }
  current_config_root_identity=missing
  if [[ -d "$config_root" ]]; then current_config_root_identity=$(dir_identity "$config_root") || exit 1; fi
  [[ "$current_config_root_identity" == "$config_root_identity" ]] || {
    echo "La raíz de configuración cambió desde la confirmación; no se ha quitado nada." >&2
    report_preserved_data; exit 1;
  }
  for item in "${binary_expected[@]}"; do
    name=${item%%=*}; expected=${item#*=}; target="$bin_dir/$name"
    if ! owned_by_record "$name" "$target" || [[ "$(file_identity "$target")" != "$expected" ]]; then
      echo "El binario $target cambió desde la confirmación; no se ha quitado nada. Vuelve a iniciar la retirada." >&2
      report_preserved_data; exit 1
    fi
  done
  for item in "${binary_observed[@]}"; do
    name=${item%%=*}; expected=${item#*=}; target="$bin_dir/$name"
    if [[ "$(candidate_identity "$target")" != "$expected" ]]; then
      echo "El destino $target cambió desde el plan; no se ha quitado nada. Vuelve a iniciar la retirada." >&2
      report_preserved_data; exit 1
    fi
  done
  for name in omabotd omabot omabot-desktop; do
    target="$bin_dir/$name"
    if [[ -e "$target" || -L "$target" ]] && owned_by_record "$name" "$target"; then
      expected=
      for item in "${binary_expected[@]}"; do [[ "${item%%=*}" == "$name" ]] && expected=${item#*=}; done
      if [[ -z "$expected" || "$(file_identity "$target")" != "$expected" ]]; then
        echo "Apareció o cambió el binario acreditado $target desde la confirmación; no se ha quitado nada." >&2
        report_preserved_data; exit 1
      fi
    fi
  done
  for name in omabotd omabot omabot-desktop; do
    slot=$(slot_dir "$name")
    [[ -d "$slot" && ! -L "$slot" ]] || continue
    for record in "$slot"/version-*; do
      [[ -e "$record" || -L "$record" ]] || continue
      if ! valid_version_record "$name" "$record"; then
        echo "El registro de $name cambió desde el plan; no se ha quitado nada." >&2
        report_preserved_data; exit 1
      fi
    done
  done
  if [[ -n "$launcher_root_path" ]]; then
    launcher_args=(--expect-root-path "$launcher_root_path" --expect-root-id "$launcher_root_id")
    for item in "${launcher_expected[@]}"; do launcher_args+=(--expect-item "$item"); done
    if ! bash "$repo_root/packaging/desktop/install-links.sh" --verify-plan "${launcher_args[@]}"; then
      echo "El lanzador o su raíz cambió desde el plan; no se ha quitado nada. Vuelve a iniciar la retirada." >&2
      report_preserved_data; exit 1
    fi
  fi
  if ((service_query_ok)); then
    if ! current_properties=$(systemctl_properties) || [[ "$current_properties" != "$service_properties" ]] ||
       { ((service_owned)) && [[ "$(file_identity "$unit")" != "$unit_identity" ]]; } ||
       { ((!service_owned)) && [[ -e "$unit" || -L "$unit" ]]; }; then
      echo "La unidad o su estado cargado cambió desde la confirmación; no se ha quitado nada. Vuelve a iniciar la retirada." >&2
      report_preserved_data; exit 1
    fi
  elif ((service_missing_manager)); then
    state_changed=0
    if [[ -e "$unit" || -L "$unit" ]]; then
      state_changed=1
    elif current_properties=$(systemctl_properties); then
      state_changed=1
    else
      current_query_status=$?
      if ((current_query_status == 124 || current_query_status == 125 ||
           current_query_status == 126 || current_query_status >= 128)) ||
         ! systemctl_reports_no_user_manager "$current_properties" ||
         ! cli_probe_confirms_no_installed_unit; then
        state_changed=1
      fi
    fi
    if ((state_changed)); then
      echo "Cambió el estado del servicio desde la confirmación; no se ha quitado nada." >&2
      report_preserved_data; exit 1
    fi
  fi

  if ((service_owned)); then
    if [[ ! -x "$omabot_bin" ]] || ! owned_by_record omabot "$omabot_bin" ||
       [[ "$(file_identity "$omabot_bin")" != "$cli_identity" ]]; then
      echo "El binario omabot cambió desde la confirmación; no se ha quitado nada." >&2
      report_preserved_data; exit 1
    fi
    if ! "$omabot_bin" uninstall; then
      echo "Falló la retirada del servicio; se conservan el lanzador y los binarios." >&2
      report_preserved_data
      exit 1
    fi
    if [[ ! -x "$omabot_bin" ]] || ! owned_by_record omabot "$omabot_bin" ||
       [[ "$(file_identity "$omabot_bin")" != "$cli_identity" ]] ||
       ! after_status=$("$omabot_bin" service status 2>&1) ||
       ! after_properties=$(systemctl_properties); then
      echo "No se pudo acreditar la parada tras retirar la unidad; se conservan el lanzador y los binarios." >&2
      report_preserved_data; exit 1
    fi
    after_state=$(sed -n 's/^ActiveState=//p' <<< "$after_properties")
    after_pid=$(sed -n 's/^MainPID=//p' <<< "$after_properties")
    after_load=$(sed -n 's/^LoadState=//p' <<< "$after_properties")
    after_fragment=$(sed -n 's/^FragmentPath=//p' <<< "$after_properties")
    if [[ ( "$after_state" != inactive && "$after_state" != failed ) || "$after_pid" != 0 ||
          "$after_load" != not-found || -n "$after_fragment" || "$after_status" != *"no instalada"* ]]; then
      echo "El servicio sigue cargado o no se acredita su parada; se conservan el lanzador y los binarios." >&2
      report_preserved_data; exit 1
    fi
  fi

  if [[ -n "$launcher_root_path" ]]; then
    if ! bash "$repo_root/packaging/desktop/install-links.sh" --uninstall "${launcher_args[@]}"; then
      echo "El lanzador cambió desde el plan; se conservan los binarios. Vuelve a iniciar la retirada." >&2
      report_preserved_data
      exit 1
    fi
  fi

  if [[ -n "$web_target" && -d "$web_target" && ! -L "$web_target" ]]; then
    rm -rf -- "$web_target"
  fi

  failed=0
  for item in "${keep_plan[@]}"; do
    [[ "$item" == "Binario modificado o ajeno:"* ]] && failed=1
  done
  if [[ -d "$registry" && ! -L "$registry" ]]; then
    if [[ ! -d "$bin_dir" || -L "$bin_dir" ]]; then
      echo "No se puede abrir el destino resuelto; se conserva el registro." >&2
      report_preserved_data
      exit 1
    fi
    for item in "${binary_expected[@]}"; do
      name=${item%%=*}
      expected=${item#*=}
      target="$bin_dir/$name"
      if [[ "$(candidate_identity "$target")" != "file:$expected" ]]; then
        echo "El binario $target cambió desde la confirmación; se detiene la retirada. Vuelve a empezar." >&2
        report_preserved_data; exit 1
      fi
      if ! remove_binary "$name"; then
        failed=1
      else
        cleanup_owned_slot "$name"
      fi
    done
    cleanup_registry
  fi
  report_preserved_data
  exit "$failed"
fi

if [[ -e "$bin_dir" || -L "$bin_dir" ]]; then
  [[ -d "$bin_dir" && ! -L "$bin_dir" ]] || { echo "El destino resuelto no es un directorio normal." >&2; exit 1; }
fi

# Validar también el inventario del escritorio cuando no venga en esta actualización.
for name in omabotd omabot omabot-desktop; do
  checked_path_version "$name" >/dev/null
  recover_pending "$name"
done

# Comprobar colisiones solo en los destinos que se van a publicar.
for name in "${names[@]}"; do
  target="$bin_dir/$name"
  [[ -e "$target" || -L "$target" ]] || continue
  if ! owned_by_record "$name" "$target"; then
    echo "$target ya existe y no pertenece a esta instalación; no se modifica nada." >&2
    exit 1
  fi
  if ((!complete)) && [[ $(hash_file "$target") != "$(hash_file "$source_dir/$name")" ]]; then
    fail_install "$target ya está instalado y su contenido cambiaría. Prepara la versión con --sin-servicio en un destino separado."
  fi
done

package_version() {
  local reported suffix=
  # Bash descarta los NUL al capturar la salida. Márcalos antes con un carácter inválido.
  reported=$(timeout --kill-after=1s 5s "$1" --version | LC_ALL=C tr '\000' '?') || return 1
  # Mismo SemVer que scripts/release.py. Solo los metadatos y los identificadores
  # no numéricos de la versión preliminar admiten ceros iniciales.
  local number='(0|[1-9][0-9]*)' metadata='[0-9A-Za-z-]+'
  local prerelease="($number|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
  local version="$number\.$number\.$number(-$prerelease(\.$prerelease)*)?(\+$metadata(\.$metadata)*)?"
  # Solo la CLI añade la revisión. Para distinguir compilaciones se compara el contenido.
  if [[ $2 == omabot ]]; then
    suffix='( \(([0-9a-fA-F]{40}|[0-9a-fA-F]{64}|revisión desconocida)\))?'
  fi
  [[ "$reported" =~ ^"$2 "(${version}${suffix})$ ]] || return 1
  printf '%s' "${BASH_REMATCH[1]}"
}

old_version=
was_active=0
expected_installation=
expected_unit=
wait_for_idle() {
  local count announced=0
  while :; do
    snapshot=$(read_service) &&
      [[ "$snapshot" == "$service_before" ]] &&
      check_process "$snapshot" "$bin_dir/omabotd" ||
      fail_install "El proceso de omaBOT cambió mientras se comprobaba. Vuelve a ejecutar el instalador."
    count=$(timeout --kill-after=1s 5s python3 -B "$repo_root/packaging/systemd/restore-install-backup.py" turnos "$service_socket" "$(property MainPID "$snapshot")") ||
      fail_install "No se pudo saber si hay bots trabajando. No se parará omaBOT."
    [[ "$count" =~ ^[0-9]+$ ]] || return 1
    ((count)) || return 0
    if ((!announced)); then
      echo "Hay bots trabajando ($count). Esperando a que terminen. Pulsa Ctrl+C para cancelar."
      announced=1
    fi
    sleep 2
  done
}

if ((complete)); then
  new_cli_identity=$(package_version "$source_dir/omabot" omabot) ||
    fail_install "No se pudo comprobar la versión del programa nuevo. Usa un paquete completo de omaBOT."
  new_version=${new_cli_identity%% *}
  if [[ -x "$bin_dir/omabot" ]]; then
    old_cli_identity=$(package_version "$bin_dir/omabot" omabot) ||
      fail_install "No se pudo comprobar la versión instalada de omaBOT."
    old_version=${old_cli_identity%% *}
  fi
  # Dos compilaciones pueden llevar el mismo número de versión: decide el contenido.
  other_build=0
  if [[ "$old_version" == "$new_version" ]]; then
    for name in "${names[@]}"; do
      if [[ ! -f "$bin_dir/$name" ]]; then other_build=1; break; fi
      installed_hash=$(hash_file "$bin_dir/$name") && package_hash=$(hash_file "$source_dir/$name") ||
        fail_install "No se pudo comparar $name con la copia instalada. No se ha cambiado nada."
      if [[ "$installed_hash" != "$package_hash" ]]; then other_build=1; break; fi
    done
    if ((web_available)) && { [[ ! -d "$web_target" ]] || ! diff -qr -- "$build_dir/web" "$web_target" >/dev/null; }; then
      other_build=1
    fi
  fi
  if ((installed_service)); then
    for name in omabot omabotd; do
      [[ -x "$bin_dir/$name" ]] ||
        fail_install "El servicio de omaBOT está instalado, pero $bin_dir/$name falta o no se puede ejecutar. Sin él no se puede comprobar la instalación, así que no se cambiará nada."
    done
    [[ -n "$old_version" ]] && owned_by_record omabotd "$bin_dir/omabotd" &&
      service_status=$(timeout --kill-after=1s 5s "$bin_dir/omabot" service status) &&
      [[ "${service_status%%$'\n'*}" == "Unidad:   $unit (la de omaBOT)" ]] &&
      check_loaded_unit "$service_before" "$bin_dir/omabotd" &&
      [[ $(property Environment) =~ (^|[[:space:]])OMABOT_INSTALLATION_ID=([0-9a-f]{32})($|[[:space:]]) ]] || {
      explain_rejected_dropin
      # La CLI nueva sabe qué lleva la unidad de ahora. Con --simular no toca nada.
      if [[ "${service_status:-}" == *"(con cambios tuyos)"* ]]; then
        timeout --kill-after=1s 5s "$source_dir/omabot" service renovar --simular >&2 || true
      fi
      fail_install "Ya está instalado omaBOT, pero su configuración de arranque no coincide con la original. No se cambiará."
    }
    expected_installation=${BASH_REMATCH[2]}
    expected_unit=$(publication_identity "$unit")
    case "$(property ActiveState):$(property MainPID)" in
      active:[1-9]*) was_active=1 ;;
      inactive:0|failed:0) ;;
      *) fail_install "omaBOT está cambiando de estado. Espera un momento y vuelve a intentarlo." ;;
    esac
    if [[ "$old_version" == "$new_version" ]] && ((!other_build)); then
      echo "omaBOT $new_version ya está al día."
      exit 0
    fi
  fi
  ((!cli_package || was_active)) || fail_install "El servicio ya no está activo. Se cancela la actualización."
  bash "$repo_root/packaging/desktop/install-links.sh" --check-install --desktop-bin "$bin_dir/omabot-desktop"
  if [[ -n "$old_version" ]]; then
    if ((other_build)); then
      printf 'Tienes instalada otra compilación de la misma versión (%s). Se sustituirá por la nueva y se conservarán tus bots y conversaciones.\n' "$new_version"
    else
      printf 'Se actualizará omaBOT de %s a %s y se conservarán tus bots y conversaciones.\n' "$old_version" "$new_version"
    fi
    if ((was_active)); then
      echo "La actualización parará omaBOT y puede interrumpir turnos que empiecen justo antes de la parada."
    fi
    confirm_install "¿Actualizar omaBOT?"
  else
    echo "Se instalarán omaBOT y su lanzador en tu cuenta y se comprobará que responde."
    confirm_install "¿Instalar omaBOT?"
  fi
fi

if [[ ! -d "$registry" ]]; then
  if mkdir -m 700 -- "$registry"; then
    registry_token=$(new_token)
    (umask 077; printf '%s\n' "$registry_token" > "$registry_owner")
    registry_owned=1
  else
    [[ -d "$registry" && ! -L "$registry" ]] || { echo "No se pudo crear el registro de instalación." >&2; exit 1; }
  fi
fi
[[ ! -L "$registry" ]] || { echo "El registro de instalación es un enlace; no se modifica." >&2; exit 1; }
operation_dir=$(mktemp -d "$bin_dir/.omabot-install.XXXXXXXX")
operation_identity=$(stat -c '%d:%i' -- "$operation_dir")

if ((complete)); then
  retain_records=1
  unit_written=0
  start_attempted=0
  start_authorized=0
  stop_attempted=0
  restarting_previous=0
  migration_backup=
  backup_schema=
  original_schema=
  start_block="$unit.d/omabot-update-incomplete.conf"
  block_identity=
  guard_pid=
  guard_in=
  guard_uncertain=0
  old_unit=
  new_unit=
  unit_before=${expected_unit:-missing}
  unit_after=$unit_before
  installation_id=$(new_token)
  declare -A previous=() published=() attempted=()
  phase="preparar la instalación"
  (
    umask 077
    printf 'datos=%q\nsocket=%q\nunidad=%q\n' \
      "$data_dir" "$service_socket" "$unit" > "$operation_dir/recovery"
  )
  for name in "${names[@]}"; do
    target="$bin_dir/$name"
    previous[$name]=$(publication_identity "$target")
    if [[ -f "$target" ]]; then
      cp -p -- "$target" "$operation_dir/old-$name"
      ln -- "$target" "$operation_dir/old-link-$name"
      entry="$(slot_dir "$name")/path-v1"
      [[ ! -f "$entry" ]] || cp -- "$entry" "$operation_dir/old-path-$name"
    fi
    printf 'anterior %q %q\n' "$target" "${previous[$name]}" >> "$operation_dir/recovery"
    install -m 755 -- "$source_dir/$name" "$operation_dir/staged-$name"
    [[ -s "$operation_dir/staged-$name" ]]
  done
  [[ $(package_version "$operation_dir/staged-omabot" omabot) == "$new_cli_identity" &&
     $(package_version "$operation_dir/staged-omabotd" omabotd) == "$new_version" ]] ||
    fail_install "Los programas del paquete no coinciden con la versión $new_version. No se ha parado omaBOT."
  start_profile_guard() {
    local daemon=$1 expected_schema=${2:-} found_backup found_schema
    guard_uncertain=1
    coproc PROFILE_GUARD {
      exec 9<&-
      exec python3 -B "$repo_root/packaging/systemd/restore-install-backup.py" \
        proteger "$data_dir" "$service_socket" "$daemon" "$expected_installation" "$expected_schema"
    }
    guard_pid=${PROFILE_GUARD_PID:-}
    [[ -n "$guard_pid" ]] || return 1
    exec {guard_in}>&"${PROFILE_GUARD[1]}"
    local state identity
    if ! read -r -t 120 -u "${PROFILE_GUARD[0]}" state identity; then
      echo "No se acreditó el estado del perfil dentro del plazo. Se conserva el registro." >&2
      return 1
    fi
    if [[ "$state" == rechazado ]]; then
      exec {guard_in}>&-
      guard_in=
      wait "$guard_pid" || true
      guard_pid=
      guard_uncertain=0
      return 1
    fi
    [[ "$state" == listo && "$identity" =~ ^(nuevo|[0-9a-f]{32})$ ]] || return 1
    IFS= read -r -d '' -t 5 -u "${PROFILE_GUARD[0]}" found_backup || return 1
    IFS= read -r -d '' -t 5 -u "${PROFILE_GUARD[0]}" found_schema || return 1
    [[ -z "$found_schema" || "$found_schema" =~ ^[0-9]+$ ]] || return 1
    if [[ -z "$expected_schema" ]]; then
      original_schema=$found_schema
      migration_backup=$found_backup
      backup_schema=$found_schema
      if [[ -n "$migration_backup" ]]; then
        [[ "$migration_backup" == /* && -n "$backup_schema" ]] || return 1
        printf 'copia_pre_migracion=%q esquema=%s\n' "$migration_backup" "$backup_schema" >> "$operation_dir/recovery"
      fi
    fi
    if [[ "$identity" != nuevo ]]; then
      installation_id=$identity
    fi
    guard_uncertain=0
    printf 'instalacion=%q\n' "$installation_id" >> "$operation_dir/recovery"
  }
  profile_guard_held() {
    ((!service)) || { [[ -n "$guard_pid" ]] && kill -0 "$guard_pid" 2>/dev/null; }
  }
  stop_profile_guard() {
    [[ -n "$guard_pid" ]] || return 0
    if [[ -n "$guard_in" ]]; then exec {guard_in}>&-; guard_in=; fi
    kill -TERM "$guard_pid" 2>/dev/null || true
    wait "$guard_pid" || true
    guard_pid=
  }
  release_profile_guard() {
    local result=0
    (trap '' PIPE; printf '%s\n' "$1" >&"$guard_in") || result=1
    exec {guard_in}>&-
    guard_in=
    wait "$guard_pid" || result=1
    guard_pid=
    ((result == 0)) || guard_uncertain=1
    return "$result"
  }
  check_service_stopped() {
    local snapshot=$1
    [[ $(property MainPID "$snapshot") == 0 &&
       $(property ActiveState "$snapshot") =~ ^(inactive|failed)$ ]]
  }
  block_start() {
    local snapshot staged
    [[ $(publication_identity "$unit") == "$unit_after" ]] || return 1
    if [[ -z "$block_identity" ]]; then
      [[ ! -e "$start_block" && ! -L "$start_block" ]] || return 1
      mkdir -m 700 -p -- "${start_block%/*}" &&
        [[ ! -L "${start_block%/*}" ]] || return 1
      staged=$(mktemp "${start_block%/*}/.omabot-update.XXXXXXXX") || return 1
      printf '[Unit]\nConditionPathExists=!/dev/null\n' > "$staged" &&
        block_identity=$(publication_identity "$staged") &&
        printf 'bloqueo_de_arranque=%q\n' "$start_block" >> "$operation_dir/recovery" &&
        ln -T -- "$staged" "$start_block" || { rm -f -- "$staged"; return 1; }
      rm -- "$staged" || return 1
    fi
    [[ $(publication_identity "$start_block") == "$block_identity" ]] &&
      sync -- "$start_block" "${start_block%/*}" "${unit%/*}" &&
      systemd 15s daemon-reload &&
      snapshot=$(read_service) &&
      check_loaded_unit "$snapshot" "$bin_dir/omabotd" "$start_block"
  }
  unblock_start() {
    [[ -n "$block_identity" ]] || return 0
    local snapshot name
    for name in "${names[@]}"; do
      [[ -z ${attempted[$name]:-} || ! -e "$bin_dir/$name" ]] ||
        sync -- "$bin_dir/$name" || return 1
    done
    [[ $(publication_identity "$start_block") == "$block_identity" ]] &&
      sync -- "$bin_dir" &&
      rm -- "$start_block" || return 1
    block_identity=
    systemd 15s daemon-reload &&
      snapshot=$(read_service) &&
      check_loaded_unit "$snapshot" "$bin_dir/omabotd"
  }
  stop_service() {
    local snapshot
    [[ $(systemd 3s show-environment) == "$manager_env" ]] &&
      [[ $(publication_identity "$unit") == "$unit_after" ]] &&
      snapshot=$(read_service) &&
      check_loaded_unit "$snapshot" "$bin_dir/omabotd" "${block_identity:+$start_block}" || return 1
    if [[ ${1:-} != recovery ]]; then
      authorize_update_stop || return 1
      stop_attempted=1
    fi
    systemd 75s stop omabotd.service &&
      snapshot=$(read_service) && check_service_stopped "$snapshot"
  }
  # La unidad anterior se guarda junto a la nueva, con un nombre que systemd no carga: así
  # volver atrás es un cambio de nombre que repone el mismo fichero.
  forget_old_unit() {
    local file failed=
    for file in "$old_unit" "$new_unit"; do
      [[ -z "$file" || ! -e "$file" ]] || { rm -- "$file" || { failed=$file; break; }; }
    done
    [[ -z "$failed" ]] || { echo "No se pudo borrar la copia de la configuración de arranque: $failed" >&2; return 1; }
    old_unit=
    new_unit=
  }
  restart_previous() {
    ((was_active && stop_attempted)) || return 0
    local snapshot
    [[ $(systemd 3s show-environment) == "$manager_env" ]] &&
      [[ $(publication_identity "$unit") == "$unit_before" ]] &&
      [[ $(publication_identity "$bin_dir/omabotd") == "${previous[omabotd]}" ]] &&
      [[ $(publication_identity "$bin_dir/omabot") == "${previous[omabot]}" ]] &&
      snapshot=$(read_service) &&
      check_loaded_unit "$snapshot" "$bin_dir/omabotd" || return 1
    if check_service_stopped "$snapshot"; then
      if [[ $(property ActiveState "$snapshot") == failed ]]; then
        systemd 15s reset-failed omabotd.service || return 1
      fi
      systemd 15s start omabotd.service || return 1
    fi
    wait_for_service "$bin_dir/omabotd" "$bin_dir/omabot" || return 1
    echo "La versión anterior de omaBOT vuelve a estar en marcha." >&2
  }
  rollback_install() {
    local failed=0 name target record current
    echo "No se pudo $phase." >&2
    printf 'reversión desde %q\n' "$phase" >> "$operation_dir/recovery" || return 1
    ((!guard_uncertain)) || return 1
    if ((start_attempted)); then
      [[ -n "$old_version" ]] || return 1
      ((start_authorized)) || return 1
      if ((installed_service)); then block_start || return 1; fi
      stop_service recovery || return 1
      # No se baja de esquema. Solo se vuelve atrás con el perfil parado
      # y el mismo esquema, comprobado bajo los mismos cerrojos.
      [[ -n "$original_schema" ]] || return 1
      expected_installation=$installation_id
      start_profile_guard "$operation_dir/old-link-omabotd" "$original_schema" || return 1
      restarting_previous=1
    fi
    if ((service)) && [[ -z "$guard_pid" ]]; then
      unblock_start || return 1
      restart_previous || return 1
      retain_records=0
      return 0
    fi
    profile_guard_held || return 1
    # Verifica todos los destinos antes de restaurar ninguno.
    for name in "${names[@]}"; do
      [[ -n ${attempted[$name]:-} ]] || continue
      target="$bin_dir/$name"
      current=$(publication_identity "$target") || return 1
      if [[ "$current" != "${previous[$name]}" && "$current" != "${published[$name]:-}" ]]; then
        echo "Se conserva $target porque cambió durante la instalación." >&2
        return 1
      fi
      if [[ ${previous[$name]} != missing ]]; then
        [[ $(publication_identity "$operation_dir/old-link-$name") == "${previous[$name]}" ]] || return 1
      fi
    done
    if ((unit_written)); then
      current=$(publication_identity "$unit") || return 1
      if [[ "$current" != "$unit_before" && "$current" != "$unit_after" ]]; then
        echo "Se conserva $unit porque cambió durante la instalación." >&2
        return 1
      fi
    fi
    for name in "${names[@]}"; do
      [[ -n ${attempted[$name]:-} ]] || continue
      profile_guard_held || return 1
      target="$bin_dir/$name"
      current=$(publication_identity "$target") || return 1
      [[ "$current" == "${previous[$name]}" || "$current" == "${published[$name]:-}" ]] || return 1
      if [[ -f "$operation_dir/old-$name" ]]; then
        record=$(hash_file "$operation_dir/old-$name")
        if [[ "$current" != "${previous[$name]}" ]]; then
          ln -- "$operation_dir/old-link-$name" "$operation_dir/revert-$name" &&
            profile_guard_held &&
            mv -fT -- "$operation_dir/revert-$name" "$target" || return 1
        fi
        profile_guard_held || return 1
        write_path_entry "$name" "$record" || return 1
      elif [[ -e "$target" ]]; then
        remove_binary "$name" || failed=1
      fi
    done
    if ((unit_written)); then
      profile_guard_held || return 1
      current=$(publication_identity "$unit") || return 1
      [[ "$current" == "$unit_before" || "$current" == "$unit_after" ]] || return 1
      if [[ "$current" != "$unit_before" ]]; then
        if [[ "$unit_before" == missing ]]; then
          rm -- "$unit" || failed=1
        else
          [[ $(publication_identity "$old_unit") == "$unit_before" ]] &&
            mv -fT -- "$old_unit" "$unit" || return 1
        fi
      fi
      unit_after=$unit_before
      systemd 15s daemon-reload || failed=1
    fi
    # También si el corte llegó antes de publicar la nueva o no hacía falta renovarla.
    # Una copia que no se pueda borrar no impide volver a la versión anterior: systemd no la carga.
    forget_old_unit || true
    if [[ -n "$guard_pid" ]]; then
      if ((restarting_previous && was_active)); then
        release_profile_guard "arrancar $installation_id" || return 1
      else
        release_profile_guard fin || return 1
      fi
    fi
    if ((failed)); then
      echo "La recuperación no terminó. Revisa journalctl --user -u omabotd y conserva el registro." >&2
    else
      unblock_start || return 1
      restart_previous || return 1
      retain_records=0
      for name in "${names[@]}"; do cleanup_old_records "$name"; done
      if [[ -n "$old_version" ]]; then
        echo "Se ha restaurado la instalación anterior. Revisa el error y vuelve a intentarlo." >&2
      else
        echo "Se han revertido los cambios. Revisa el error y vuelve a intentarlo." >&2
      fi
    fi
    return "$failed"
  }
  finish_install() {
    local result=$?
    trap - EXIT INT TERM
    if ((result)); then
      set +e
      if ! rollback_install; then
        stop_profile_guard
        if [[ -n "$old_version" && -f "$operation_dir/old-omabot" ]]; then
          printf 'No se pudo completar la recuperación. Registro y programas anteriores: %s\n' "$operation_dir" >&2
        else
          printf 'No se pudo completar la recuperación. Registro: %s\n' "$operation_dir" >&2
        fi
        if [[ -n "$block_identity" ]]; then
          echo "El arranque seguirá bloqueado hasta que recuperes una instalación coherente. Consulta la guía de recuperación." >&2
        fi
        if ((service && !start_authorized)); then
          echo "No arranques omaBOT manualmente: no se pudo comprobar el perfil." >&2
        elif ((build && service && start_authorized)) && [[ -z "$old_version" ]]; then
          echo "La primera instalación quedó incompleta. Conserva los datos y el registro. No repitas la instalación ni habilites el servicio todavía." >&2
          echo "Consulta el error con journalctl --user -u omabotd.service -n 50 --no-pager" >&2
          echo "Tras corregirlo, sigue «Si se interrumpe la instalación» en docs/servicio.md para reintentar y verificar la conexión con --verificar-servicio." >&2
        elif ((start_attempted)) && [[ -n "$migration_backup" ]]; then
          printf 'Copia previa verificada (esquema %s): %s\n' "$backup_schema" "$migration_backup" >&2
          echo "Si vuelves a la versión anterior, espera a que terminen los bots y detén el servicio:" >&2
          echo '  systemctl --user stop omabotd.service' >&2
          printf 'Recupera la copia con esta orden (pide confirmación):\n  python3 %q recuperar --datos %q --socket %q --copia %q\n' \
            "$repo_root/scripts/base-datos.py" "$data_dir" "$service_socket" "$migration_backup" >&2
          printf 'Antes de volver a arrancar, recupera los programas compatibles con el esquema %s y sigue la guía de recuperación. No arranques con los programas nuevos después de recuperar la copia.\n' "$backup_schema" >&2
        fi
        explain_rejected_dropin
        cleanup_build
        exit "$result"
      fi
      explain_rejected_dropin
    fi
    cleanup_build
    cleanup_operation
    exit "$result"
  }
  trap finish_install EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  if ((service)); then
    phase="verificar que el servicio no ha cambiado desde el plan"
    [[ $(systemd 3s show-environment) == "$manager_env" ]]
    [[ $(read_service) == "$service_before" ]]
    if ((installed_service)); then
      [[ $(publication_identity "$unit") == "$unit_before" ]]
      if ((was_active)); then
        phase="esperar a que terminen los bots"
        installation_id=$expected_installation
        wait_for_idle
        [[ $(systemd 3s show-environment) == "$manager_env" && $(read_service) == "$service_before" ]]
      fi
      phase="bloquear temporalmente el arranque de omaBOT"
      block_start
      if ((was_active)); then
        phase="parar omaBOT"
        printf 'intentando parar servicio anterior\n' >> "$operation_dir/recovery"
        stop_service
      fi
    elif [[ $(property ActiveState) == failed ]]; then
      phase="limpiar un fallo de arranque anterior"
      [[ ! -e "$unit" && ! -L "$unit" ]]
      systemd 15s reset-failed omabotd.service
    fi
    phase="comprobar y proteger la carpeta de datos"
    if [[ -z $(manager_value OMABOT_SOCKET) ]]; then
      mkdir -m 700 -p -- "${service_socket%/*}"
    fi
    start_profile_guard "$operation_dir/staged-omabotd"
  fi
  phase="instalar los programas"
fi

for name in "${names[@]}"; do
  source="$source_dir/$name"
  if ((complete)); then
    source="$operation_dir/staged-$name"
    [[ $(publication_identity "$bin_dir/$name") == "${previous[$name]}" ]]
    attempted[$name]=1
    printf 'intentando publicar %q\n' "$bin_dir/$name" >> "$operation_dir/recovery"
  fi
  publish_binary "$name" "$source"
done

if ((complete)); then
  if ((service && !installed_service)); then
    phase="preparar el inicio automático de omaBOT"
    profile_guard_held
    [[ $(publication_identity "$unit") == "$unit_before" ]]
    unit_written=1
    printf 'intentando publicar unidad\n' >> "$operation_dir/recovery"
    "$bin_dir/omabot" service install --bin "$bin_dir/omabotd" --perfil-nuevo "$installation_id" >/dev/null
    unit_after=$(publication_identity "$unit")
    [[ "$unit_after" == file:* ]]
    cp -p -- "$unit" "$operation_dir/new-unit"
    printf 'unidad_publicada %q\n' "$unit_after" >> "$operation_dir/recovery"
    phase="cargar la configuración de arranque"
    profile_guard_held
    systemd 15s daemon-reload
  elif ((service)); then
    phase="renovar la configuración de arranque de omaBOT"
    profile_guard_held
    [[ $(publication_identity "$unit") == "$unit_before" ]]
    old_unit="${unit%/*}/.omabotd.service.${operation_dir##*.}.anterior"
    printf 'unidad_anterior=%q\n' "$old_unit" >> "$operation_dir/recovery"
    ln -T -- "$unit" "$old_unit"
    new_unit="${unit%/*}/.omabotd.service.${operation_dir##*.}.nueva"
    "$bin_dir/omabot" service renovar --salida "$new_unit" >/dev/null
    if [[ -e "$new_unit" ]]; then
      # Como los programas: la identidad prevista se anota antes de publicar, para que un corte
      # justo después sepa reconocerla. El cambio de nombre la conserva.
      unit_after=$(publication_identity "$new_unit")
      [[ "$unit_after" == file:* ]]
      printf 'unidad_prevista %q\n' "$unit_after" >> "$operation_dir/recovery"
      profile_guard_held
      [[ $(publication_identity "$unit") == "$unit_before" ]]
      unit_written=1
      mv -fT -- "$new_unit" "$unit"
      [[ $(publication_identity "$unit") == "$unit_after" &&
         $(publication_identity "$old_unit") == "$unit_before" ]]
      printf 'unidad_publicada %q\n' "$unit_after" >> "$operation_dir/recovery"
      profile_guard_held
      systemd 15s daemon-reload
      echo "Se ha renovado la configuración de arranque de omaBOT."
    fi
  fi
  if ((service)); then
    phase="arrancar omaBOT"
    [[ $(systemd 3s show-environment) == "$manager_env" ]]
    snapshot=$(read_service)
    check_loaded_unit "$snapshot" "$bin_dir/omabotd" "${block_identity:+$start_block}"
    [[ $(property Environment "$snapshot") =~ (^|[[:space:]])OMABOT_INSTALLATION_ID=$installation_id($|[[:space:]]) ]]
    [[ $(publication_identity "$unit") == "$unit_after" ]]
    for name in "${names[@]}"; do
      [[ $(publication_identity "$bin_dir/$name") == "${published[$name]:-${previous[$name]}}" ]]
    done
    check_service_stopped "$snapshot"
    if ((installed_service)) && [[ $(property ActiveState "$snapshot") == failed ]]; then
      systemd 15s reset-failed omabotd.service
    fi
    start_attempted=1
    # Antes de soltar los cerrojos, la guarda deja el perfil reservado para esta identidad.
    release_profile_guard "arrancar $installation_id"
    printf 'arranque_autorizado\n' >> "$operation_dir/recovery"
    start_authorized=1
    unblock_start
    printf 'intentando arrancar servicio nuevo\n' >> "$operation_dir/recovery"
    systemd 15s start omabotd.service
    echo "Esperando a que omaBOT responda…"
    phase="obtener respuesta de omaBOT en 30 segundos (consulta los registros de omaBOT)"
    wait_for_service "$bin_dir/omabotd" "$bin_dir/omabot"
  fi
  phase="instalar el lanzador"
  PATH="$bin_dir:$PATH" bash "$repo_root/packaging/desktop/install-links.sh" --desktop-bin "$bin_dir/omabot-desktop"
  if ((service && !installed_service)); then
    phase="activar el arranque automático del servicio verificado"
    systemd 15s enable omabotd.service
  fi
  if ((web_available)); then
    [[ -d "$web_data_home" ]] || mkdir -p -- "$web_data_home"
    [[ -d "$web_data_home" ]] ||
      fail_install "No se puede usar la carpeta de datos para instalar la interfaz web: $web_data_home"
    resolve_dir web_data_home "$web_data_home"
    web_target="$web_data_home/omabot-web"
    [[ ! -e "$web_target" && ! -L "$web_target" || ( -d "$web_target" && ! -L "$web_target" ) ]] ||
      fail_install "La ruta de la interfaz web no es una carpeta normal; no se ha modificado: $web_target"
    web_stage=$(mktemp -d "$web_data_home/.omabot-web.XXXXXXXX")
    cp -a -- "$build_dir/web/." "$web_stage/"
    if [[ -e "$web_target" ]]; then
      if ! python3 -B - "$web_stage" "$web_target" <<'PY'
import ctypes
import os
import sys

libc = ctypes.CDLL(None, use_errno=True)
renameat2 = libc.renameat2
renameat2.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
renameat2.restype = ctypes.c_int
if renameat2(-100, os.fsencode(sys.argv[1]), -100, os.fsencode(sys.argv[2]), 2) != 0:
    error = ctypes.get_errno()
    raise OSError(error, os.strerror(error))
PY
      then
        fail_install "No se pudo sustituir la interfaz web de forma atómica; la instalación anterior sigue disponible."
      fi
      rm -rf -- "$web_stage"
      web_stage=
    else
      mv -T -- "$web_stage" "$web_target"
      web_stage=
    fi
  fi
  # A partir de aquí programas, unidad y lanzador ya son utilizables.
  forget_old_unit || true
  trap 'cleanup_build; cleanup_operation' EXIT
  retain_records=0
  for name in "${names[@]}"; do cleanup_old_records "$name" || true; done
  if ((service)); then
    echo "El servicio de omaBOT está activo y responde."
  else
    echo "Instalación sin servicio. Si no tienes un daemon en marcha, abre otra terminal y ejecútalo antes de abrir la aplicación:"
    printf '  %q\n' "$bin_dir/omabotd"
  fi
  printf 'Abre «omaBOT» desde el lanzador de aplicaciones, o ejecuta %q.\n' "$bin_dir/omabot-desktop"
  exit 0
fi

printf 'Binarios instalados en %s\n' "$bin_dir"
printf 'El servicio no se ha modificado. Si ya estaba instalado o activo, puede seguir usando otra copia; compruébalo con %q service status\n' "$bin_dir/omabot"
# Reconoce letras como ñ incluso en LC_ALL=C sin cambiar el escape de las órdenes.
if ( export LC_ALL=C.UTF-8; [[ "$bin_dir" == *[![:alnum:]/._+@-]* ]] ); then
  echo 'Aviso: la ruta actual de omabotd puede impedir la instalación de la unidad.'
  echo 'Añade --bin RUTA a la orden de instalación. Usa una copia ejecutable de omabotd en una ruta absoluta con solo letras, números y /._-+@.'
  echo 'Activa el servicio solo si la instalación termina correctamente.'
fi
printf 'Cuando quieras instalar la unidad: %q service install\n' "$bin_dir/omabot"
printf 'Para activarlo y arrancarlo ahora: %q service enable --ahora\n' "$bin_dir/omabot"
if [[ "${desktop_available:-0}" == 1 ]]; then
  printf 'Para abrir la aplicación, ejecuta %q\n' "$bin_dir/omabot-desktop"
  printf 'Para instalar el lanzador opcional: bash %q --desktop-bin %q\n' \
    "$repo_root/packaging/desktop/install-links.sh" "$bin_dir/omabot-desktop"
  echo "Después de instalar el lanzador, busca «omaBOT» en el menú de aplicaciones."
fi
