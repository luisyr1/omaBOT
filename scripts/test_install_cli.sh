#!/usr/bin/env bash
# Prueba la CLI real en rutas temporales con systemctl simulado.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
cli=${1:-"$repo_root/target/debug/omabot"}
[[ -x "$cli" ]] || { echo "No hay CLI compilada en $cli" >&2; exit 2; }
tmp=$(mktemp -d "${TMPDIR:-/tmp}/omabot-cli-install-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/data"
export OMABOT_DATA_DIR="$tmp/data/omabot" OMABOT_TEST_STATE="$tmp/state"
export OMABOT_TEST_UNIT="$XDG_CONFIG_HOME/systemd/user/omabotd.service"
mkdir -p "$HOME" "$tmp/bin"
printf 'active\n' > "$OMABOT_TEST_STATE"
printf '#!/bin/sh\nexit 0\n' > "$tmp/bin/omabotd"
chmod 755 "$tmp/bin/omabotd"
cat > "$tmp/bin/systemctl" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == *" show "* ]]; then
  state=$(cat "$OMABOT_TEST_STATE")
  case "$state" in
    active) active=active; sub=running; pid=4321 ;;
    *) active=inactive; sub=dead; pid=0 ;;
  esac
  if [[ -e "$OMABOT_TEST_UNIT" ]]; then load=loaded; fragment=$OMABOT_TEST_UNIT
  else load=not-found; fragment=; fi
  printf 'LoadState=%s\nActiveState=%s\nSubState=%s\nUnitFileState=enabled\nFragmentPath=%s\nMainPID=%s\nNRestarts=0\nResult=success\nNeedDaemonReload=no\n' \
    "$load" "$active" "$sub" "$fragment" "$pid"
elif [[ "$*" == *"disable --now"* || "$*" == *"disable omabotd.service"* ]]; then
  printf 'inactive\n' > "$OMABOT_TEST_STATE"
elif [[ "$*" == *"daemon-reload"* ]]; then
  exit 0
else
  echo "systemctl falso recibió una orden inesperada: $*" >&2
  exit 1
fi
SH
chmod 755 "$tmp/bin/systemctl"
export PATH="$tmp/bin:$PATH"

# Una unidad anterior gestionada, con el ExecStart que usaba el paquete previo.
mkdir -p "${OMABOT_TEST_UNIT%/*}"
python3 - "$OMABOT_TEST_UNIT" "$repo_root/packaging/systemd/omabotd.service" <<'PY'
from pathlib import Path
import sys

unit, template = map(Path, sys.argv[1:])
body = template.read_bytes().replace(b"ExecStart=%h/.local/bin/omabotd", b"ExecStart=%h/.cargo/bin/omabotd")
checksum = 0xcbf29ce484222325
for byte in body:
    checksum = ((checksum ^ byte) * 0x100000001b3) & ((1 << 64) - 1)
unit.write_bytes(f"# omabot-service: v1 {checksum:016x}\n".encode() + body)
PY
status=$("$cli" service status)
[[ "$status" == *"(la de omaBOT)"* ]]
"$cli" service install --bin "$tmp/bin/omabotd" >/dev/null
grep -Fxq "ExecStart=$tmp/bin/omabotd" "$OMABOT_TEST_UNIT"
status=$("$cli" service status)
[[ "$status" == *"(la de omaBOT)"* && "$status" == *"Estado:   active (running)"* ]] || {
  echo "La CLI real no identificó la unidad simulada" >&2
  exit 1
}
# Con cambios de la persona, la orden que se sugiere deja otra vez una unidad que se puede
# actualizar: la de omaBOT, con el programa instalado y la misma identidad.
id=abababababababababababababababab
mkdir -p "$HOME/.local/bin"
cp -- "$cli" "$HOME/.local/bin/omabot"
cp -- "$tmp/bin/omabotd" "$HOME/.local/bin/omabotd"
rm -- "$OMABOT_TEST_UNIT"
"$cli" service install --bin "$HOME/.local/bin/omabotd" --perfil-nuevo "$id" >/dev/null
echo 'Nice=5' >> "$OMABOT_TEST_UNIT"
edited=$(cat "$OMABOT_TEST_UNIT")
# Una copia de otra vez no se pisa ni deja la orden sin efecto.
echo 'copia anterior' > "$OMABOT_TEST_UNIT.mia"
if "$cli" service renovar --simular 2>"$tmp/editada"; then exit 1; fi
suggested=$(tail -n 1 "$tmp/editada")
[[ "$suggested" == "ln -T -- "* ]]
# Si la instalación falla, la unidad de la persona vuelve a su sitio.
mv -- "$HOME/.local/bin/omabot" "$tmp/omabot-real"
printf '#!/bin/sh\nexit 1\n' > "$HOME/.local/bin/omabot"
chmod 755 "$HOME/.local/bin/omabot"
if bash -c "$suggested" >/dev/null 2>&1; then exit 1; fi
[[ "$(cat "$OMABOT_TEST_UNIT")" == "$edited" && ! -e "$OMABOT_TEST_UNIT.mia.2" ]] || {
  echo "La orden sugerida no repuso la unidad editada tras fallar la instalación" >&2
  exit 1
}
mv -f -- "$tmp/omabot-real" "$HOME/.local/bin/omabot"
bash -c "$suggested" >/dev/null
status=$("$cli" service status)
[[ "${status%%$'\n'*}" == "Unidad:   $OMABOT_TEST_UNIT (la de omaBOT)" ]]
grep -Fxq "ExecStart=$HOME/.local/bin/omabotd" "$OMABOT_TEST_UNIT"
grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$id" "$OMABOT_TEST_UNIT"
grep -Fxq 'copia anterior' "$OMABOT_TEST_UNIT.mia"
grep -Fxq 'Nice=5' "$OMABOT_TEST_UNIT.mia.2"
"$cli" service renovar | grep -q 'al día'
rm -- "$OMABOT_TEST_UNIT.mia" "$OMABOT_TEST_UNIT.mia.2" "$HOME/.local/bin/"{omabot,omabotd}

"$cli" uninstall >/dev/null
[[ ! -e "$OMABOT_TEST_UNIT" && "$(cat "$OMABOT_TEST_STATE")" == inactive ]] || {
  echo "La CLI real no paró y retiró la unidad simulada" >&2
  exit 1
}

# La retirada consulta a la CLI para resolver un XDG_CONFIG_HOME relativo.
mkdir -p "$tmp/source"
cp -- "$cli" "$tmp/source/omabot"
cp -- "$tmp/bin/omabotd" "$tmp/source/omabotd"
"$repo_root/scripts/install.sh" "$tmp/source" >/dev/null
"$HOME/.local/bin/omabot" service install --bin "$tmp/bin/omabotd" >/dev/null
XDG_CONFIG_HOME=relativo "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/relative-remove.out"
[[ ! -e "$OMABOT_TEST_UNIT" && ! -e "$HOME/.local/bin/omabot" && ! -e "$HOME/.local/bin/omabotd" ]] || {
  echo "La retirada no resolvió XDG_CONFIG_HOME relativo mediante la CLI" >&2
  exit 1
}
grep -q 'Rutas del entorno actual' "$tmp/relative-remove.out" || {
  echo "La retirada no informó las rutas actuales" >&2
  exit 1
}
echo "CLI real y systemctl falso en rutas temporales: OK"
