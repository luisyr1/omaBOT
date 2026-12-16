#!/usr/bin/env bash
# Comprueba si este Linux puede instalar omaBOT y explica qué hacer si falta algo.
# Solo lee: no instala paquetes, no usa sudo y no arranca servicios.
# Las fuentes de cada nombre de paquete están en docs/requisitos-linux.md.
set -euo pipefail

usage() {
  cat <<'EOF'
Uso: scripts/entorno-linux.sh [--build] [--sin-servicio]
     scripts/entorno-linux.sh --mensaje-sesion
  Sin opciones comprueba lo que necesita el paquete ya compilado.
  --build           Comprueba lo que hace falta para compilar omaBOT desde el código.
  --sin-servicio    No comprueba el servicio de tu usuario.
  --mensaje-sesion  Solo dice desde dónde hay que abrir la terminal en este sistema.
  --raiz DIRECTORIO Lee de ahí los ficheros del sistema (para pruebas).
Termina con 0 si no falta nada, 1 si falta algo y 2 si la orden no es válida.
EOF
}

# glibc más antigua con la que arranca el paquete publicado.
readonly MIN_GLIBC_MINOR=34

build=0
service=1
session_only=0
root=
while (($#)); do
  case "$1" in
    --build) build=1 ;;
    --sin-servicio) service=0 ;;
    --mensaje-sesion) session_only=1 ;;
    --raiz) (($# >= 2)) || { usage >&2; exit 2; }; root=$2; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done

have() { command -v "$1" >/dev/null 2>&1; }

os_id='' os_like='' os_name=''
# El formato es el de un guion de shell, pero se lee como texto: nunca se ejecuta.
read_os_release() {
  local file line key value
  for file in "$root/etc/os-release" "$root/usr/lib/os-release"; do
    [[ -f "$file" && -r "$file" ]] || continue
    while IFS= read -r line || [[ -n "$line" ]]; do
      [[ "$line" == *=* ]] || continue
      key=${line%%=*}
      value=${line#*=}
      value=${value//[[:cntrl:]]/}
      if [[ "$value" == \"*\" || "$value" == \'*\' ]]; then value=${value:1:-1}; fi
      case "$key" in
        ID) os_id=$value ;;
        ID_LIKE) os_like=$value ;;
        PRETTY_NAME) os_name=$value ;;
      esac
    done < "$file"
    return 0
  done
}

# family: de dónde salen los paquetes. Vacía si no se puede saber con seguridad.
family='' similar=0 immutable=0
detect_family() {
  local word
  case "$os_id" in
    omarchy) family=omarchy ;;
    arch)
      # Las primeras versiones de Omarchy se identificaban como Arch.
      if [[ -d "${HOME:-}/.local/share/omarchy/bin" ]]; then family=omarchy; else family=arch; fi ;;
    debian|ubuntu) family=debian ;;
    fedora) family=fedora ;;
    opensuse-tumbleweed|opensuse-leap|opensuse-slowroll) family=opensuse ;;
    # Se parecen a otra, pero su sistema base no se cambia con el gestor habitual.
    steamos|*microos*|*aeon*|*kalpa*) immutable=1 ;;
    *)
      # ID_LIKE es solo una pista. RHEL y sus derivadas no comparten paquetes con Fedora.
      if [[ " $os_like " != *" rhel "* && " $os_like " != *" centos "* ]]; then
        for word in $os_like; do
          case "$word" in
            debian|ubuntu) family=debian ;;
            arch) family=arch ;;
            fedora) family=fedora ;;
            opensuse) family=opensuse ;;
            *) continue ;;
          esac
          similar=1
          break
        done
      fi ;;
  esac
  if [[ -e "$root/run/ostree-booted" ]]; then family='' similar=0 immutable=1; fi
}

install_command=''
detect_manager() {
  local manager='' path
  case "$family" in
    omarchy|arch) manager=pacman install_command='sudo pacman -S --needed' ;;
    debian) manager=apt install_command='sudo apt install' ;;
    fedora) manager=dnf install_command='sudo dnf install' ;;
    opensuse) manager=zypper install_command='sudo zypper install' ;;
  esac
  # Bash puede encontrar una FIFO con permiso de ejecución en PATH.
  if [[ -z "$manager" ]] || ! path=$(type -P "$manager") || [[ ! -f "$path" || ! -x "$path" ]]; then
    install_command=''
  fi
}

# Paquete de cada necesidad. Los de ejecución y los de compilación no se mezclan.
package_for() {
  local arch='' debian='' fedora='' opensuse=''
  case "$1" in
    dbus)     arch=dbus debian=libdbus-1-3 fedora=dbus-libs opensuse=libdbus-1-3 ;;
    webkit)   arch=webkit2gtk-4.1 debian=libwebkit2gtk-4.1-0 fedora=webkit2gtk4.1 opensuse=libwebkit2gtk-4_1-0 ;;
    gtk)      arch=gtk3 debian=libgtk-3-0 fedora=gtk3 opensuse=libgtk-3-0 ;;
    soup)     arch=libsoup3 debian=libsoup-3.0-0 fedora=libsoup3 opensuse=libsoup-3_0-0 ;;
    tray)     arch=libayatana-appindicator debian=libayatana-appindicator3-1
              fedora=libayatana-appindicator-gtk3 opensuse=libayatana-appindicator3-1 ;;
    python3)  arch=python debian=python3 fedora=python3 opensuse=python3 ;;
    ldconfig) arch=glibc debian=libc-bin fedora=glibc opensuse=glibc ;;
    flock)    arch=util-linux debian=util-linux fedora=util-linux opensuse=util-linux ;;
    timeout)  arch=coreutils debian=coreutils fedora=coreutils opensuse=coreutils ;;
    cc)       arch=base-devel debian=build-essential fedora='gcc gcc-c++ make' opensuse='gcc gcc-c++ make' ;;
    pkg-config) arch=base-devel debian=pkg-config fedora=pkgconf-pkg-config opensuse=pkg-config ;;
    # En openSUSE el nombre del paquete cambia entre Leap y Tumbleweed; la capacidad, no.
    webkit2gtk-4.1) arch=webkit2gtk-4.1 debian=libwebkit2gtk-4.1-dev fedora=webkit2gtk4.1-devel
              opensuse="'pkgconfig(webkit2gtk-4.1)'" ;;
    gtk+-3.0) arch=gtk3 debian=libgtk-3-dev fedora=gtk3-devel opensuse="'pkgconfig(gtk+-3.0)'" ;;
    libsoup-3.0) arch=libsoup3 debian=libsoup-3.0-dev fedora=libsoup3-devel opensuse="'pkgconfig(libsoup-3.0)'" ;;
    dbus-1)   arch=dbus debian=libdbus-1-dev fedora=dbus-devel opensuse="'pkgconfig(dbus-1)'" ;;
    # Debian y Ubuntu no figuran: varias de sus versiones traen un Node demasiado antiguo.
    node)     arch='nodejs npm' fedora='nodejs nodejs-npm' opensuse='nodejs-default npm-default' ;;
    rust)     arch=rustup ;;
  esac
  case "$family" in
    omarchy|arch) printf '%s' "$arch" ;;
    debian) printf '%s' "$debian" ;;
    fedora) printf '%s' "$fedora" ;;
    opensuse) printf '%s' "$opensuse" ;;
  esac
}

missing=() packages=() advice=()
# need NECESIDAD DESCRIPCIÓN: apunta lo que falta y el paquete que lo trae.
need() {
  local package word
  missing+=("$2")
  package=$(package_for "$1")
  for word in $package; do
    [[ " ${packages[*]-} " == *" $word "* ]] || packages+=("$word")
  done
}

session_message() {
  if [[ "$family" == omarchy ]]; then
    echo "Abre una terminal dentro de tu sesión de Omarchy, con tu usuario y sin sudo ni su, y repite la orden."
  else
    echo "Abre una terminal dentro de tu sesión gráfica, con tu usuario y sin sudo ni su, y repite la orden."
  fi
}

# Deja en `libc` «glibc», «musl» o vacío, y en `glibc_version` la versión X.Y.
libc='' glibc_version=''
detect_libc() {
  local text
  if text=$(getconf GNU_LIBC_VERSION 2>/dev/null) && [[ "$text" =~ ^glibc\ ([0-9]+\.[0-9]+) ]]; then
    libc=glibc glibc_version=${BASH_REMATCH[1]}
    return 0
  fi
  # El ldd de musl termina con error aunque diga su versión.
  text=$(ldd --version 2>&1) || true
  if [[ "$text" == *musl* || -e "$root/lib/ld-musl-x86_64.so.1" ]]; then libc=musl; fi
}

check_libc() {
  detect_libc
  if [[ "$libc" == musl ]]; then
    echo "Este sistema usa musl en lugar de glibc, la biblioteca base de C."
    if ((build)); then
      echo "Compilar omaBOT sobre musl no está probado."
      return 0
    fi
    echo "El paquete de omaBOT está compilado para glibc y no puede arrancar aquí. No es un paquete que falte: instalar bibliotecas no lo arregla."
    echo "Usa una distribución con glibc 2.$MIN_GLIBC_MINOR o posterior."
    return 1
  fi
  if [[ "$libc" != glibc ]]; then
    advice+=("No se ha podido saber qué biblioteca base de C usa este sistema. El paquete ya compilado necesita glibc 2.$MIN_GLIBC_MINOR o posterior.")
    return 0
  fi
  # Al compilar, el programa se adapta a la glibc del equipo.
  ((!build)) || return 0
  if ((${glibc_version%%.*} < 2 || (${glibc_version%%.*} == 2 && ${glibc_version#*.} < MIN_GLIBC_MINOR))); then
    echo "Este sistema tiene glibc $glibc_version y el paquete de omaBOT necesita glibc 2.$MIN_GLIBC_MINOR o posterior. No puede arrancar aquí."
    echo "No cambies glibc por tu cuenta: el resto del sistema depende de ella. Actualiza la distribución a una versión más reciente; por ejemplo, Debian 12 y Ubuntu 22.04 ya cumplen."
    return 1
  fi
}

check_runtime_libraries() {
  local entry soname libraries
  # En Debian, /sbin no está en el PATH de una persona.
  if ! libraries=$(PATH="$PATH:/usr/sbin:/sbin" ldconfig -p 2>/dev/null); then
    need ldconfig "ldconfig (sin él no se pueden comprobar las bibliotecas)"
    return 0
  fi
  for entry in "$@"; do
    soname=${entry#*:}
    soname=${soname%%:*}
    # La copia de 32 bits de una biblioteca no sirve.
    [[ "$libraries" == *"$soname (libc6,x86-64"* ]] ||
      need "${entry%%:*}" "$soname (${entry##*:})"
  done
}

# Node admitido por Vite 7, que construye la ventana: ^20.19 o >=22.12.
supported_node() {
  local major=$1 minor=$2
  ((major > 22 || (major == 22 && minor >= 12) || (major == 20 && minor >= 19)))
}

# Rustup elige la versión según rust-toolchain.toml en la raíz del código.
check_cargo() (
  local script_dir=.
  if [[ ${BASH_SOURCE[0]} == */* ]]; then script_dir=${BASH_SOURCE[0]%/*}; fi
  CDPATH='' cd -- "$script_dir/.." || return 1
  RUSTUP_AUTO_INSTALL=0 CARGO_NET_OFFLINE=true cargo --version
)

check_build_tools() {
  local tool module version
  for tool in cc pkg-config; do
    have "$tool" || need "$tool" "$tool (herramienta de compilación)"
  done
  for module in webkit2gtk-4.1 gtk+-3.0 libsoup-3.0 dbus-1; do
    if ! have pkg-config || ! pkg-config --exists "$module" 2>/dev/null; then
      need "$module" "$module (ficheros de desarrollo)"
    fi
  done
  if ! have node || ! have npm; then
    need node "Node.js 20.19, 22.12 o posterior, con npm"
    if [[ -z "$install_command" || -z "$(package_for node)" ]]; then
      advice+=("Node.js: descárgalo de https://nodejs.org/en/download. El de algunas versiones de Debian y Ubuntu es demasiado antiguo.")
    fi
  elif ! version=$(node --version 2>/dev/null); then
    missing+=("Node.js operativo (falló node --version)")
    advice+=("Ejecuta node --version en esta terminal para ver el error. Comprueba qué versión de Node.js tienes activa.")
  elif [[ ! "$version" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    missing+=("Versión reconocible de Node.js (salida vacía o incorrecta de node --version)")
    advice+=("Ejecuta node --version en esta terminal. Debe mostrar una versión como v22.12.0.")
  elif ! supported_node "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}"; then
    missing+=("Node.js 20.19, 22.12 o posterior (tienes $version)")
    advice+=("Node.js: descarga una versión reciente de https://nodejs.org/en/download.")
  elif ! npm_config_offline=true npm_config_update_notifier=false npm_config_logs_max=0 npm --version >/dev/null 2>&1; then
    missing+=("npm operativo (falló npm --version)")
    advice+=("Ejecuta npm --version en esta terminal para ver el error. Comprueba que npm corresponde a la versión activa de Node.js.")
  fi
  if ! have cargo || ! have rustc; then
    need rust "Rust, con cargo y rustc"
    if [[ -z "$install_command" || -z "$(package_for rust)" ]]; then
      advice+=("Rust: instálalo con rustup, siguiendo https://rustup.rs. El de la distribución puede no coincidir con la versión que fija el código.")
    fi
  elif ! check_cargo >/dev/null 2>&1; then
    missing+=("Cargo operativo (falló cargo --version)")
    advice+=("Ejecuta RUSTUP_AUTO_INSTALL=0 cargo --version desde la raíz del código para ver el error. Comprueba la versión de Rust indicada en rust-toolchain.toml.")
  fi
}

# Deja los avisos en `service_problem`.
service_problem=()
check_service() {
  local systemctl=(systemctl)
  if ! have systemctl; then
    service_problem=("Este sistema no tiene systemd. omaBOT lo usa para arrancar como servicio de tu usuario; no es una biblioteca que falte.")
  elif [[ ! -d "$root/run/systemd/system" ]]; then
    service_problem=("systemd está instalado, pero no es quien ha arrancado este sistema. Pasa en contenedores y en algunos WSL. omaBOT lo necesita para arrancar como servicio de tu usuario.")
  else
    if have timeout; then systemctl=(timeout 3s systemctl); fi
    "${systemctl[@]}" --user show-environment >/dev/null 2>&1 && return 0
    service_problem=("Los servicios de tu usuario no responden.")
    if ((${#missing[@]} == 0)); then
      service_problem+=("No falta ningún paquete.")
    fi
    service_problem+=("Suele pasar al entrar con sudo, con su o sin iniciar sesión." "$(session_message)")
  fi
  service_problem+=("Si solo quieres dejar los programas preparados, sin arrancarlos, instala con --sin-servicio.")
}

read_os_release
detect_family
if ((session_only)); then session_message; exit 0; fi
detect_manager

if ((build)); then mode='compilar desde el código'; else mode='paquete ya compilado'; fi
printf 'Sistema: %s. Se comprueba: %s.\n' "${os_name:-${os_id:-Linux sin identificar}}" "$mode"

if [[ "$(uname -s)" != Linux || "$(uname -m)" != x86_64 ]]; then
  echo "omaBOT necesita Linux en un procesador x86_64 (Intel o AMD de 64 bits). Este equipo es $(uname -s) $(uname -m)."
  exit 1
fi
check_libc || exit 1

for tool in python3 flock timeout; do
  have "$tool" || need "$tool" "$tool (lo usa el instalador)"
done
tray=tray:libayatana-appindicator3.so.1:'icono de la bandeja'
if ((build)); then
  check_build_tools
  check_runtime_libraries "$tray"
else
  check_runtime_libraries \
    webkit:libwebkit2gtk-4.1.so.0:'WebKitGTK 4.1, dibuja la ventana' \
    webkit:libjavascriptcoregtk-4.1.so.0:'parte de WebKitGTK 4.1' \
    gtk:libgtk-3.so.0:'GTK 3' \
    soup:libsoup-3.0.so.0:'libsoup 3' \
    dbus:libdbus-1.so.3:'D-Bus' \
    "$tray"
fi
if ((service)); then check_service; fi

if ((${#missing[@]})); then
  echo
  echo "Falta:"
  printf '  - %s\n' "${missing[@]}"
  if [[ -n "$install_command" ]] && ((${#packages[@]})); then
    echo
    if ((similar)); then
      echo "Tu sistema dice parecerse a otro conocido. Prueba esta orden, aunque algún nombre puede cambiar:"
    else
      echo "Instálalo con:"
    fi
    printf '  %s %s\n' "$install_command" "${packages[*]}"
    case "$family" in
      omarchy) echo "Si un paquete no se puede descargar, actualiza antes el sistema con: omarchy update" ;;
      arch) echo "Si un paquete no se puede descargar, actualiza antes el sistema con: sudo pacman -Syu" ;;
      debian) echo "Si no encuentra un paquete, ejecuta antes: sudo apt update" ;;
    esac
  elif [[ -z "$install_command" ]]; then
    echo
    if ((immutable)); then
      echo "El sistema base de esta distribución no se cambia con un gestor de paquetes corriente. Consulta su documentación para añadir lo de la lista."
    else
      echo "No se reconoce el gestor de paquetes de este sistema. Busca en el tuyo qué paquete contiene cada elemento de la lista."
    fi
    if ((!build)); then
      echo "Son bibliotecas de ejecución: no hacen falta los paquetes de desarrollo (-dev o -devel)."
    fi
  fi
  if [[ "${missing[*]}" == *webkit2gtk-4.1* ]]; then
    echo "WebKitGTK 4.0 y 6.0 no sustituyen a la 4.1. Si tu distribución no ofrece la 4.1, actualízala a una versión más reciente."
  fi
fi
if ((${#advice[@]})); then echo; printf '%s\n' "${advice[@]}"; fi
if ((${#service_problem[@]})); then echo; printf '%s\n' "${service_problem[@]}"; fi

if ((${#missing[@]} || ${#service_problem[@]})); then exit 1; fi
echo "No falta nada de lo comprobado."
