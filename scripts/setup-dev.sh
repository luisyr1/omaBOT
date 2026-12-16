#!/usr/bin/env bash
# Instala herramientas de desarrollo de omaBOT. No arranca servicios.
set -euo pipefail

uso() {
  printf '%s\n' 'Uso: scripts/setup-dev.sh [--solo-sistema | --sin-sistema]' \
    'Por defecto: bibliotecas del sistema y herramientas bajo el prefijo del usuario.' \
    '--solo-sistema: solo paquetes del sistema, para preparar una imagen.' \
    '--sin-sistema: no ejecuta apt ni pacman, para una imagen ya preparada.'
}

error() { printf '%s\n' "$*" >&2; exit 1; }

modo=todo
case "$#" in
  0) ;;
  1)
    case "$1" in
      --solo-sistema) modo=sistema ;;
      --sin-sistema) modo=usuario ;;
      -h|--help) uso; exit 0 ;;
      *) uso >&2; exit 1 ;;
    esac ;;
  *) uso >&2; exit 1 ;;
esac
if (( EUID == 0 )) && [[ "$modo" != sistema ]]; then
  error 'Ejecuta la instalación de herramientas como usuario normal. Root solo admite --solo-sistema.'
fi

privilegiado() {
  if (( EUID == 0 )); then "$@"; else sudo -- "$@"; fi
}

paquetes() {
  if command -v apt-get >/dev/null 2>&1; then
    privilegiado apt-get update
    privilegiado apt-get install -y --no-install-recommends \
      bash build-essential ca-certificates curl \
      file git libayatana-appindicator3-dev libdbus-1-dev libgtk-3-dev \
      librsvg2-dev libsoup-3.0-dev libssl-dev libwebkit2gtk-4.1-dev libxdo-dev \
      patchelf pkg-config python3 tar xz-utils
  elif command -v pacman >/dev/null 2>&1; then
    # Usar una instalación al día. No hacer actualizaciones parciales con -Sy.
    privilegiado pacman -S --needed --noconfirm \
      appmenu-gtk-module base-devel bash ca-certificates curl dbus file git gtk3 \
      libayatana-appindicator librsvg libsoup3 openssl patchelf pkgconf python tar \
      webkit2gtk-4.1 xdotool xz
  else
    error 'Gestor no reconocido. Usa Debian/Ubuntu o una instalación Arch al día.'
  fi
}

[[ "$modo" == usuario ]] || paquetes
[[ "$modo" != sistema ]] || exit 0

for programa in curl find sed sha256sum install tar xz; do
  command -v "$programa" >/dev/null || error "No se encuentra $programa. Prepara los paquetes del sistema."
done

rust=1.100.1
rustup_version=1.29.3
node_version=26.12.0
gitleaks_version=8.30.1
deny_version=0.19.6
raiz=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
if [[ -f "$raiz/rust-toolchain.toml" ]]; then
  declarado=$(sed -nE 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([^"]+)".*$/\1/p' \
    "$raiz/rust-toolchain.toml")
  [[ "$declarado" == "$rust" ]] ||
    error "El toolchain del repositorio no coincide con Rust $rust. Alinea la versión con la CI antes de continuar."
fi

case "$(uname -m)" in
  x86_64)
    rust_arch=x86_64
    node_arch=x64
    gitleaks_arch=x64
    rustup_sha=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
    node_sha=fd47865ecd6391ebb431fc815e01b9135bf83ded5cf373247e9331e196b7aded
    gitleaks_sha=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
    deny_sha=0021d321c781f0159a150ca308859ad93ccce64a887b22ad2e129f096a8a2c07 ;;
  aarch64)
    rust_arch=aarch64
    node_arch=arm64
    gitleaks_arch=arm64
    rustup_sha=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
    node_sha=fd6cc729fa4448c2ac27c3fca5606019ced63c65a15c152c8df03e0cbce7f4c5
    gitleaks_sha=e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080
    deny_sha=d27bdcc361099068db61652761633e338372d4fa318d38944f09af3b1639d52a ;;
  *) error 'El instalador de omaBOT admite Linux x86-64 y AArch64.' ;;
esac

prefijo="${XDG_DATA_HOME:-$HOME/.local/share}/omabot-dev"
export CARGO_HOME="${CARGO_HOME:-$prefijo/cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$prefijo/rustup}"
export PATH="$prefijo/node/bin:$prefijo/bin:$CARGO_HOME/bin:$PATH"
mkdir -p "$prefijo/bin"
temporal=$(mktemp -d "$prefijo/.instalacion.XXXXXX")
trap 'rm -rf -- "$temporal"' EXIT
trap 'exit 1' HUP INT TERM

descarga() {
  curl --proto '=https' --proto-redir '=https' --fail --silent --show-error \
    --location --retry 3 --output "$2" "$1"
}

verifica() {
  [[ "$1" =~ ^[[:xdigit:]]{64}$ ]] || error 'La suma publicada no tiene formato SHA-256.'
  printf '%s  %s\n' "$1" "$2" | sha256sum --check --status ||
    error 'La descarga no coincide con la suma SHA-256 publicada.'
}

if [[ ! -x "$CARGO_HOME/bin/rustup" ]]; then
  url="https://static.rust-lang.org/rustup/archive/$rustup_version/$rust_arch-unknown-linux-gnu/rustup-init"
  descarga "$url" "$temporal/rustup-init"
  # Suma fijada aquí (no la publicada junto al binario) para no confiar en la descarga.
  verifica "$rustup_sha" "$temporal/rustup-init"
  chmod 0700 "$temporal/rustup-init"
  "$temporal/rustup-init" -y --no-modify-path --default-toolchain none
fi

if ! {
  "$CARGO_HOME/bin/rustup" run "$rust" cargo --version &&
    "$CARGO_HOME/bin/rustup" run "$rust" cargo fmt --version &&
    "$CARGO_HOME/bin/rustup" run "$rust" cargo clippy --version
} >/dev/null 2>&1; then
  "$CARGO_HOME/bin/rustup" toolchain install "$rust" --profile minimal \
    --component rustfmt --component clippy
fi

if [[ $("$prefijo/node/bin/node" --version 2>/dev/null || true) != "v$node_version" ]]; then
  paquete="node-v$node_version-linux-$node_arch.tar.xz"
  descarga "https://nodejs.org/dist/v$node_version/$paquete" "$temporal/$paquete"
  verifica "$node_sha" "$temporal/$paquete"
  mkdir "$temporal/node"
  tar -xJf "$temporal/$paquete" --strip-components=1 -C "$temporal/node"
  destino="$prefijo/node-$node_version"
  if [[ ! -d "$destino" ]]; then mv -- "$temporal/node" "$destino"; fi
  [[ $("$destino/bin/node" --version 2>/dev/null || true) == "v$node_version" ]] ||
    error 'El Node instalado en el prefijo no coincide. Revisa esa carpeta antes de reemplazarla.'
  [[ ! -e "$prefijo/node" || -L "$prefijo/node" ]] ||
    error 'El prefijo de Node no es un enlace gestionado. No se ha reemplazado.'
  ln -sfn -- "node-$node_version" "$prefijo/node"
fi

gitleaks_actual=$("$prefijo/bin/gitleaks" version 2>/dev/null || true)
if [[ "${gitleaks_actual#v}" != "$gitleaks_version" ]]; then
  paquete="gitleaks_${gitleaks_version}_linux_$gitleaks_arch.tar.gz"
  descarga "https://github.com/gitleaks/gitleaks/releases/download/v$gitleaks_version/$paquete" \
    "$temporal/$paquete"
  verifica "$gitleaks_sha" "$temporal/$paquete"
  tar -xzf "$temporal/$paquete" -C "$temporal" gitleaks
  install -m 0755 "$temporal/gitleaks" "$prefijo/bin/gitleaks"
fi

if [[ $("$prefijo/bin/cargo-deny" --version 2>/dev/null || true) != "cargo-deny $deny_version" ]]; then
  paquete="cargo-deny-$deny_version-$rust_arch-unknown-linux-musl.tar.gz"
  descarga "https://github.com/EmbarkStudios/cargo-deny/releases/download/$deny_version/$paquete" \
    "$temporal/$paquete"
  verifica "$deny_sha" "$temporal/$paquete"
  mkdir "$temporal/deny"
  tar -xzf "$temporal/$paquete" -C "$temporal/deny"
  binario=$(find "$temporal/deny" -type f -name cargo-deny -print -quit)
  [[ -n "$binario" ]] || error 'El paquete de Cargo Deny no contiene el binario.'
  install -m 0755 "$binario" "$prefijo/bin/cargo-deny"
fi

"$CARGO_HOME/bin/rustup" run "$rust" cargo --version
node --version
npm --version
gitleaks version
cargo "+$rust" deny --version
printf '%s\n' 'Instalación lista. Ejecuta scripts/check.sh desde el repositorio.'
