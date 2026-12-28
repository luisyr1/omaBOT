#!/usr/bin/env bash
# Pruebas aisladas del instalador: no usan la sesión, el servicio ni los datos reales.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/omabot-install-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
original_path=$PATH

fail() { echo "FALLO: $*" >&2; exit 1; }
assert_eq() { [[ "$1" == "$2" ]] || fail "$3 (esperado '$2', obtenido '$1')"; }
make_binary() {
  local path=$1 content=$2
  if [[ "${path##*/}" == omabot ]]; then
    printf '#!/bin/sh\nif [ "$*" = "service status" ]; then\n  if ! systemctl --user show omabotd --property=LoadState >/dev/null 2>&1; then\n    printf "Unidad:   no instalada (omabot service install)\\nSystemd:  no disponible (simulación)\\n"\n  else\n    printf "Unidad:   no instalada (omabot service install)\\nEstado: inactive (dead)\\nAl inicio: disabled\\n"\n  fi\nelse\n  printf "%%s\\n" %q\nfi\n' "$content" > "$path"
  else
    printf '#!/bin/sh\nprintf "%%s\\n" %q\n' "$content" > "$path"
  fi
  chmod 755 "$path"
}
new_case() {
  local name=$1
  case_root="$tmp/$name con espacios"
  mkdir -p "$case_root/home" "$case_root/origen binarios" "$case_root/data xdg" "$case_root/state xdg"
  mkdir -p "$case_root/config xdg"
  export HOME="$case_root/home"
  export XDG_CONFIG_HOME="$case_root/config xdg"
  export XDG_DATA_HOME="$case_root/data xdg"
  export XDG_STATE_HOME="$case_root/state xdg"
  mkdir -p "$case_root/systemctl-bin"
  cat > "$case_root/systemctl-bin/systemctl" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == *" show "* ]]; then
  printf 'LoadState=not-found\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\nFragmentPath=\nMainPID=0\nNeedDaemonReload=no\n'
else
  exit 1
fi
SH
  chmod 755 "$case_root/systemctl-bin/systemctl"
  export PATH="$case_root/systemctl-bin:$original_path"
  registry="$HOME/.local/bin/.omabot-install-v1"
  make_binary "$case_root/origen binarios/omabotd" fake-daemon
  make_binary "$case_root/origen binarios/omabot" fake-cli
}

make_service_fakes() {
  local fake_bin="$tmp/fake-systemd-bin"
  mkdir -p "$fake_bin"
  cat > "$fake_bin/systemctl" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == *" show "* ]]; then
  state=$(cat "$OMABOT_TEST_SYSTEMCTL_STATE")
  if [[ ! -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" ]]; then
    if [[ "$state" == active || "$state" == stay-active ]]; then
      printf 'LoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nFragmentPath=%s\nMainPID=4321\nNeedDaemonReload=no\n' \
        "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
    else
      printf 'LoadState=not-found\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\nFragmentPath=\nMainPID=0\nNeedDaemonReload=no\n'
    fi
    exit 0
  fi
  case "$state" in
    active|stay-active) active=active; sub=running; pid=4321 ;;
    *) active=inactive; sub=dead; pid=0 ;;
  esac
  printf 'LoadState=loaded\nActiveState=%s\nSubState=%s\nUnitFileState=enabled\nFragmentPath=%s\nMainPID=%s\nNRestarts=0\nResult=success\nNeedDaemonReload=no\n' \
    "$active" "$sub" "$XDG_CONFIG_HOME/systemd/user/omabotd.service" "$pid"
elif [[ "$*" == *" disable --now "* ]]; then
  printf 'disable --now\n' >> "$OMABOT_TEST_SYSTEMCTL_LOG"
  state=$(cat "$OMABOT_TEST_SYSTEMCTL_STATE")
  [[ "$state" != fail-disable ]] || exit 1
  [[ "$state" == stay-active ]] || printf 'inactive\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
else
  printf 'comando inesperado: %s\n' "$*" >&2
  exit 1
fi
SH
  chmod 755 "$fake_bin/systemctl"
  export PATH="$fake_bin:$original_path"
  export OMABOT_TEST_SYSTEMCTL_STATE="$case_root/systemctl-state"
  export OMABOT_TEST_SYSTEMCTL_LOG="$case_root/systemctl.log"
  printf 'active\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
  cat > "$case_root/origen binarios/omabot" <<'SH'
#!/usr/bin/env bash
unit="$XDG_CONFIG_HOME/systemd/user/omabotd.service"
case "$*" in
  "service status")
    systemctl --user show omabotd --property=LoadState >/dev/null || true
    if [[ ! -e "$unit" ]]; then
      printf 'Unidad: no instalada (omabot service install)\nEstado: inactive (dead)\n'
    elif grep -q '^# omaBOT-test-owned$' "$unit"; then
      printf 'Unidad:   %s (la de omaBOT)\nEstado:   active (running)\n' "$unit"
    else
      printf 'Unidad:   %s (con cambios tuyos)\nEstado:   active (running)\n' "$unit"
    fi
    ;;
  uninstall)
    [[ -x "$HOME/.local/bin/omabotd" ]] || { echo 'se quitaron antes los binarios' >&2; exit 1; }
    if [[ -f "$XDG_DATA_HOME/applications/omabot.desktop" ]]; then
      printf 'lanzador-presente\n' > "$OMABOT_TEST_SYSTEMCTL_STATE.order"
    else
      printf 'lanzador-ausente\n' > "$OMABOT_TEST_SYSTEMCTL_STATE.order"
    fi
    systemctl --user show omabotd --property=LoadState >/dev/null || exit 1
    systemctl --user disable --now omabotd || exit 1
    state=$(cat "$OMABOT_TEST_SYSTEMCTL_STATE")
    [[ "$state" != active && "$state" != stay-active ]] || {
      echo 'omabotd sigue en marcha; no se retira la unidad.' >&2
      exit 1
    }
    rm -- "$unit"
    echo 'Servicio quitado; se conservan los datos.'
    ;;
  *) exit 2 ;;
esac
SH
  chmod 755 "$case_root/origen binarios/omabot"
  make_binary "$fake_bin/omabot-desktop" fake-desktop
}

assert_path_entry() {
  local name=$1 file=$2 digest entry="$registry/$1/path-v1"
  read -r digest _ < <(sha256sum -- "$file")
  cmp -s -- "$entry" <(printf 'omabot-path-v1\t%s\t%s\n' "$name" "$digest") ||
    fail "entrada de ruta incorrecta para $name"
  assert_eq "$(stat -c '%a' "$entry")" 600 "permisos del registro de $name"
}

# Dos instalaciones conservan el contenido y no fallan, incluso con espacios en las rutas.
new_case idempotente
echo "Probando instalación repetida..."
mkdir -p "$XDG_DATA_HOME/omabot-web"
printf 'contenido ajeno\n' > "$XDG_DATA_HOME/omabot-web/index.html"
output=$("$repo_root/scripts/install.sh" "$case_root/origen binarios" 2>&1)
[[ "$output" != *omabot-desktop* && "$output" != *install-links.sh* ]] ||
  fail "se anunció el escritorio sin instalarlo"
[[ "$output" == *'ya no se usa y se conserva'* ]] || fail "no avisó de la carpeta anterior"
[[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == 'contenido ajeno' ]] || fail "cambió la web ajena"
[[ "$output" == *'no se podrá actualizar después'*'Binarios instalados en'* ]] ||
  fail "no avisó, antes de copiar, de que esta instalación no se puede actualizar"
echo "Primera instalación completada."
first=$(sha256sum "$HOME/.local/bin/omabotd" "$HOME/.local/bin/omabot")
assert_path_entry omabotd "$HOME/.local/bin/omabotd"
assert_path_entry omabot "$HOME/.local/bin/omabot"
first_entry=$(stat -c '%i' "$registry/omabot/path-v1")
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
[[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == 'contenido ajeno' ]] || fail "cambió la web ajena al actualizar"
echo "Segunda instalación completada."
second=$(sha256sum "$HOME/.local/bin/omabotd" "$HOME/.local/bin/omabot")
assert_eq "$second" "$first" "la segunda instalación debe dejar los mismos binarios"
assert_eq "$(stat -c '%i' "$registry/omabot/path-v1")" "$first_entry" "no se reescribe una entrada idéntica"
[[ ! -e "$registry/omabot-desktop" ]] || fail "se registró un binario opcional ausente"
[[ ! -e "$HOME/.local/bin/omabot-desktop" ]] || fail "se inventó el binario de escritorio opcional"
[[ -z "$(find "$HOME/.local/bin" -maxdepth 1 -type d -name '.omabot-install.*' -print -quit)" ]] || fail "no limpió el directorio privado de la operación"
echo "OK instalación repetida y rutas con espacios"

# Una colisión ajena aborta antes de copiar omabotd y no reemplaza ni borra el archivo ajeno.
new_case colision
echo "Probando colisión..."
mkdir -p "$HOME/.local/bin"
make_binary "$HOME/.local/bin/omabot" ajeno
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/collision.out" 2>&1; then
  fail "la colisión ajena debía devolver error"
fi
assert_eq "$("$HOME/.local/bin/omabot")" "ajeno" "no se debe pisar el binario ajeno"
[[ ! -e "$HOME/.local/bin/omabotd" ]] || fail "la colisión dejó una instalación parcial"
[[ ! -e "$registry" ]] || fail "la colisión registró un destino ajeno"
[[ ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "la colisión instaló el lanzador"
grep -q "no pertenece" "$tmp/collision.out" || fail "la colisión debe avisar"
echo "OK colisión ajena sin cambios parciales"

# Una versión dañada del segundo slot bloquea la actualización de ambos binarios.
new_case version-danada
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
foreign_record="$registry/omabot/version-ajena"
printf 'contenido ajeno\n' > "$foreign_record"
make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
make_binary "$case_root/origen binarios/omabot" fake-cli-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/bad-version-install.out" 2>&1; then
  fail "una versión inválida debía impedir la actualización"
fi
grep -q 'Registro inválido para omabot' "$tmp/bad-version-install.out" || fail "no avisó del registro inválido"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "se actualizó el daemon antes de detectar la versión inválida"
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "se actualizó la CLI pese a la versión inválida"
assert_path_entry omabotd "$HOME/.local/bin/omabotd"
assert_path_entry omabot "$HOME/.local/bin/omabot"
assert_eq "$(cat -- "$foreign_record")" "contenido ajeno" "se modificó la versión inválida"

# El inventario del escritorio se comprueba incluso si el origen no trae ese binario.
new_case version-opcional-danada
make_binary "$case_root/origen binarios/omabot-desktop" fake-desktop
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
rm -- "$case_root/origen binarios/omabot-desktop"
foreign_record="$registry/omabot-desktop/version-ajena"
ln -s -- "$case_root/ausente" "$foreign_record"
make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
make_binary "$case_root/origen binarios/omabot" fake-cli-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/bad-optional-version.out" 2>&1; then
  fail "un registro inválido del escritorio debía impedir la actualización sin binario opcional"
fi
grep -q 'Registro inválido para omabot-desktop' "$tmp/bad-optional-version.out" || fail "no avisó del registro de escritorio inválido"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "se actualizó el daemon pese al conflicto del escritorio"
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "se actualizó la CLI pese al conflicto del escritorio"
assert_eq "$("$HOME/.local/bin/omabot-desktop")" "fake-desktop" "se modificó el escritorio instalado"
for name in omabotd omabot omabot-desktop; do
  assert_path_entry "$name" "$HOME/.local/bin/$name"
done
assert_eq "$(readlink -- "$foreign_record")" "$case_root/ausente" "se modificó el registro enlazado"

new_case marcador-raiz-enlazado
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
marker="$registry/.created-by-install-v1"
mv -- "$marker" "$case_root/marcador externo"
ln -s -- "$case_root/marcador externo" "$marker"
make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/linked-root-marker.out" 2>&1; then
  fail "un marcador raíz enlazado debía impedir la actualización"
fi
grep -q 'identificador del registro no es un fichero normal' "$tmp/linked-root-marker.out" ||
  fail "no avisó del marcador raíz enlazado"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "se actualizó el daemon pese al marcador raíz enlazado"
assert_eq "$(readlink -- "$marker")" "$case_root/marcador externo" "se sustituyó el marcador raíz enlazado"

# La ruta física del origen y la del repositorio pueden terminar en salto de línea.
new_case origen-salto-final
actual_source="$case_root/origen binarios"$'\n'
mkdir -- "$actual_source"
make_binary "$actual_source/omabotd" daemon-exacto
make_binary "$actual_source/omabot" cli-exacta
make_binary "$actual_source/omabot-desktop" escritorio-exacto
linked_source="$case_root/origen elegido"
ln -s -- "$actual_source" "$linked_source"
actual_repo="$case_root/repositorio"$'\n'
mkdir -p -- "$actual_repo/scripts" "$case_root/repositorio/scripts"
cp -- "$repo_root/scripts/install.sh" "$actual_repo/scripts/install.sh"
"$actual_repo/scripts/install.sh" "$linked_source" >"$tmp/newline-source.out"
assert_eq "$("$HOME/.local/bin/omabotd")" "daemon-exacto" "se instaló el daemon del origen hermano"
assert_eq "$("$HOME/.local/bin/omabot")" "cli-exacta" "se instaló la CLI del origen hermano"
assert_path_entry omabot "$HOME/.local/bin/omabot"
expected_launcher=$(printf 'bash %q' "$actual_repo/packaging/desktop/install-links.sh")
grep -Fq "Para instalar el lanzador opcional: $expected_launcher" "$tmp/newline-source.out" ||
  fail "se anunció el lanzador del repositorio hermano"

# La desinstalación elimina los binarios/enlaces propios y conserva datos de usuario.
new_case desinstalacion
echo "Probando desinstalación..."
mkdir -p "$XDG_STATE_HOME/omabot"
mkdir -p "$XDG_DATA_HOME/omabot-web"
printf 'contenido ajeno\n' > "$XDG_DATA_HOME/omabot-web/index.html"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
mkdir -p "$HOME/.local/share/omabot" "$HOME/.config/omabot"
printf 'dato ficticio\n' > "$HOME/.local/share/omabot/dato"
printf 'configuración ficticia\n' > "$HOME/.config/omabot/config.toml"
mkdir -p "$XDG_DATA_HOME/applications"
printf 'lanzador ajeno\n' > "$XDG_DATA_HOME/applications/omabot.desktop"
if "$repo_root/scripts/install.sh" --uninstall </dev/null >"$tmp/noninteractive.out" 2>&1; then
  fail "la desinstalación sin terminal ni --yes debía rechazarse"
fi
[[ -f "$HOME/.local/bin/omabotd" ]] || fail "el rechazo no interactivo retiró el binario"
"$repo_root/scripts/install.sh" --uninstall --yes >/dev/null
[[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == 'contenido ajeno' ]] || fail "cambió la web ajena al desinstalar"
for name in omabotd omabot; do
  [[ ! -e "$HOME/.local/bin/$name" ]] || fail "no se retiró $name"
done
assert_eq "$(cat "$XDG_DATA_HOME/applications/omabot.desktop")" "lanzador ajeno" "se retiró un lanzador sin titularidad de esta instalación"
assert_eq "$(cat "$HOME/.local/share/omabot/dato")" "dato ficticio" "se borraron datos ficticios"
assert_eq "$(cat "$HOME/.config/omabot/config.toml")" "configuración ficticia" "se borró la configuración"
[[ -d "$XDG_STATE_HOME/omabot" ]] || fail "se retiró un directorio de estado que existía antes"
[[ ! -e "$HOME/.local/bin/.omabot-install-v1" ]] || fail "no se retiró el registro creado por el instalador"
echo "OK desinstalación conserva datos y configuración"

# Una entrada ausente o dañada no añade destinos ni sustituye la acreditación previa.
new_case inventario-manipulado
make_binary "$case_root/origen binarios/omabot-desktop" fake-desktop
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
rm -- "$registry/omabotd/path-v1"
outside="$case_root/ajeno"
neighbor="$HOME/.local/ajeno"
make_binary "$outside" fake-cli
make_binary "$neighbor" fake-desktop
read -r digest _ < <(sha256sum -- "$outside")
printf 'omabot-path-v1\t%s\t%s\n' "$outside" "$digest" > "$registry/omabot/path-v1"
read -r digest _ < <(sha256sum -- "$neighbor")
printf 'omabot-path-v1\t../ajeno\t%s\n' "$digest" > "$registry/omabot-desktop/path-v1"
"$repo_root/scripts/install.sh" --uninstall --yes >/dev/null
for name in omabotd omabot omabot-desktop; do
  [[ ! -e "$HOME/.local/bin/$name" ]] || fail "la entrada inválida bloqueó la retirada acreditada de $name"
done
[[ -f "$outside" && -f "$neighbor" ]] || fail "el registro permitió tocar rutas ajenas"
[[ -f "$registry/omabot/path-v1" && -f "$registry/omabot-desktop/path-v1" ]] ||
  fail "se alteraron entradas manipuladas"

new_case inventario-enlazado
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
entry="$registry/omabot/path-v1"
original_entry=$(cat -- "$entry")
mv -- "$entry" "$case_root/entrada externa"
ln -s -- "$case_root/entrada externa" "$entry"
make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
make_binary "$case_root/origen binarios/omabot" fake-cli-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/linked-entry-install.out" 2>&1; then
  fail "una entrada enlazada debía impedir la actualización"
fi
grep -q 'entrada de ruta de omabot no es válida' "$tmp/linked-entry-install.out" || fail "no avisó del conflicto en el inventario"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "se actualizó el daemon antes de detectar el conflicto"
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "se actualizó la CLI pese al conflicto"
assert_eq "$(readlink -- "$entry")" "$case_root/entrada externa" "se sustituyó la entrada enlazada"
assert_eq "$(cat -- "$case_root/entrada externa")" "$original_entry" "se modificó el destino de la entrada enlazada"
rm -- "$HOME/.local/bin/omabot"
ln -s -- "$case_root/origen binarios/omabot" "$HOME/.local/bin/omabot"
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/linked-entry.out" 2>&1; then
  fail "una entrada enlazada no debía autorizar retirar un destino enlazado"
fi
[[ -L "$entry" && -L "$HOME/.local/bin/omabot" && -f "$case_root/entrada externa" ]] ||
  fail "la retirada tocó un enlace o su destino"
if [[ -e "$HOME/.local/bin/omabotd" ]]; then cat "$tmp/linked-entry.out"; fail "no se retiró el binario acreditado"; fi
echo "OK entradas ausentes, rutas manipuladas y enlaces"

# La falta de un binario obligatorio se detecta antes de crear destinos o copiar nada.
new_case falta
echo "Probando binario ausente..."
rm -- "$case_root/origen binarios/omabot"
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/missing.out" 2>&1; then
  fail "la falta de un binario obligatorio debía devolver error"
fi
[[ ! -e "$HOME/.local/bin" ]] || fail "la comprobación tardía creó el directorio destino"
[[ ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "la comprobación tardía instaló el lanzador"
grep -q "binario obligatorio" "$tmp/missing.out" || fail "debe indicar qué binario falta"
echo "OK binario obligatorio comprobado antes de copiar"

# Un directorio elegido mediante enlace y con espacios se resuelve una vez; solo se retiran
# los binarios propios y queda intacta una entrada ajena del mismo directorio.
new_case enlace
actual_bin="$case_root/destino real con espacios/bin"
mkdir -p "$actual_bin"
mkdir -p "$HOME/.local"
printf 'ajeno\n' > "$actual_bin/herramienta-ajena"
ln -s "$actual_bin" "$HOME/.local/bin"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
"$repo_root/scripts/install.sh" --uninstall --yes >/dev/null
[[ -f "$actual_bin/herramienta-ajena" ]] || fail "el enlace elegido tocó el archivo ajeno"
[[ ! -e "$actual_bin/omabotd" && ! -e "$actual_bin/omabot" ]] || fail "no se retiraron los archivos propios del destino enlazado"
assert_eq "$(cat "$actual_bin/herramienta-ajena")" "ajeno" "se alteró el archivo ajeno del destino enlazado"
echo "OK destino enlazado con espacios"

# El nombre físico terminado en salto de línea no debe confundirse con su hermano.
new_case enlace-salto-final
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
sibling="$case_root/destino real"
actual_bin="$sibling"$'\n'
mv -- "$HOME/.local/bin" "$sibling"
mkdir -- "$actual_bin"
ln -s -- "$actual_bin" "$HOME/.local/bin"
make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/newline-install.out" 2>&1; then
  fail "la instalación debía rechazar el salto de línea final"
fi
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/newline-uninstall.out" 2>&1; then
  fail "la retirada debía rechazar el salto de línea final"
fi
for operation in install uninstall; do
  grep -q 'caracteres no admitidos' "$tmp/newline-$operation.out" || fail "no avisó de la ruta no admitida"
done
assert_eq "$("$sibling/omabotd")" "fake-daemon" "se modificó el daemon del directorio hermano"
assert_eq "$("$sibling/omabot")" "fake-cli" "se modificó la CLI del directorio hermano"
[[ -z "$(find "$actual_bin" -mindepth 1 -print -quit)" ]] || fail "se modificó el destino con salto de línea"
echo "OK destino con salto de línea final rechazado sin alterar el directorio hermano"

# Una copia idéntica en otro inode no acredita titularidad.
new_case identidad
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
cp -- "$HOME/.local/bin/omabot" "$case_root/copia idéntica"
mv -fT -- "$case_root/copia idéntica" "$HOME/.local/bin/omabot"
make_binary "$case_root/origen binarios/omabot" fake-cli-v2
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/identity-install.out" 2>&1; then
  fail "una copia con otro inode no debía aceptarse al actualizar"
fi
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/identity-remove.out" 2>&1; then
  fail "una copia con otro inode no debía borrarse"
fi
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "la copia idéntica fue alterada"
echo "OK identidad del inode y el contenido"

# Una edición del binario también debe conservarse.
new_case binario-editado
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
printf '\n# edición de prueba\n' >> "$HOME/.local/bin/omabot"
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/edited-binary.out" 2>&1; then
  fail "un binario editado no debía borrarse"
fi
grep -q 'edición de prueba' "$HOME/.local/bin/omabot" || fail "el binario editado fue alterado"
echo "OK binario editado conservado"

# El binario opcional y el lanzador se instalan y retiran desde el mismo sitio.
new_case lanzador-aparte
printf '%s\n' '#!/bin/sh' 'echo "$0"' > "$case_root/origen binarios/omabot-desktop"
chmod 755 "$case_root/origen binarios/omabot-desktop"
make_service_fakes
(
  export PATH="$case_root/systemctl-bin:/usr/bin:/bin"
  desktop="$XDG_DATA_HOME/applications/omabot.desktop"
  output=$("$repo_root/scripts/install.sh" "$case_root/origen binarios")
  binary=$(realpath -- "$HOME/.local/bin/omabot-desktop")
  cmp -s "$binary" "$case_root/origen binarios/omabot-desktop" || fail "no se copió el escritorio"
  [[ ! -e "$desktop" ]] || fail "se instaló el lanzador sin pedirlo"
  launcher=$(sed -n 's/^Para instalar el lanzador opcional: //p' <<< "$output")
  expected_launcher=$(printf 'bash %q --desktop-bin %q' "$repo_root/packaging/desktop/install-links.sh" "$binary")
  assert_eq "$launcher" "$expected_launcher" "orden de lanzador incorrecta"
  bash -c "$launcher" || fail "falló la orden anunciada sin la carpeta de binarios en PATH"
  direct=$(sed -n 's/^Para abrir la aplicación, ejecuta //p' <<< "$output")
  assert_eq "$direct" "$(printf %q "$binary")" "orden de apertura incorrecta"
  assert_eq "$(bash -c "$direct")" "$binary" "la apertura directa no ejecutó el destino instalado"
  [[ -f "$desktop" ]] || fail "falta el acceso de escritorio"
  if gio=$(command -v gio); then
    opened=$(env -i HOME="$HOME" XDG_DATA_HOME="$XDG_DATA_HOME" XDG_RUNTIME_DIR="$HOME" \
      PATH="$case_root/vacio" LC_ALL=C.UTF-8 "$gio" launch "$desktop")
    assert_eq "$opened" "$binary" "el lanzador abrió otro ejecutable"
  else
    echo "Se omite la apertura del acceso porque falta gio"
  fi
)
printf 'inactive\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
"$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/desktop-remove.out"
[[ ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "no retiró el lanzador propio"
[[ ! -e "$HOME/.local/bin/omabot-desktop" ]] || fail "no retiró el binario de escritorio"
grep -q "Rutas del entorno actual: datos en" "$tmp/desktop-remove.out" || fail "no informó que los datos se conservan"
grep -q "El servicio puede usar otras rutas" "$tmp/desktop-remove.out" || fail "no avisó de rutas distintas en el servicio"
echo "OK retirada conjunta del lanzador y el binario opcional"

# Un registro preexistente queda, aunque el instalador vacíe los slots que creó.
new_case registro-preexistente
mkdir -p "$HOME/.local/bin/.omabot-install-v1"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
"$repo_root/scripts/install.sh" --uninstall --yes >/dev/null
[[ -d "$HOME/.local/bin/.omabot-install-v1" ]] || fail "se retiró un registro preexistente"
[[ -z "$(find "$HOME/.local/bin/.omabot-install-v1" -mindepth 1 -print -quit)" ]] || fail "no limpió los slots propios del registro preexistente"
echo "OK directorio de registro preexistente conservado vacío"

# Un slot vacío preexistente no se acredita ni se elimina como si lo hubiera creado el instalador.
new_case slot-vacio-preexistente
mkdir -p "$HOME/.local/bin/.omabot-install-v1/omabotd"
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/preexisting-slot.out" 2>&1; then
  fail "un slot vacío preexistente debía rechazarse sin acreditarlo"
fi
[[ -d "$HOME/.local/bin/.omabot-install-v1/omabotd" ]] || fail "se retiró el slot preexistente"
[[ ! -e "$HOME/.local/bin/.omabot-install-v1/omabotd/.created-by-install-v1" ]] || fail "se marcó como propio el slot preexistente"
[[ ! -e "$HOME/.local/bin/omabotd" && ! -e "$HOME/.local/bin/omabot" ]] || fail "se publicó un binario tras rechazar el slot"
grep -q 'no está acreditado' "$tmp/preexisting-slot.out" || fail "debe indicar que el slot no está acreditado"
echo "OK slot vacío preexistente conservado sin marca de propiedad"

# Una unidad sin marca de propiedad se conserva y se informa.
new_case aviso-servicio
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf 'unidad ficticia\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/service-warning.out" 2>&1; then
  fail "una unidad no verificable debía detener la retirada"
fi
grep -q 'Unidad de servicio:' "$tmp/service-warning.out" || fail "no avisó de la unidad ficticia"
[[ -f "$XDG_CONFIG_HOME/systemd/user/omabotd.service" ]] || fail "tocó la unidad ficticia"
[[ -e "$HOME/.local/bin/omabot" ]] || fail "quitó los binarios con una unidad no verificable"
echo "OK unidad no verificable conservada sin retirada parcial"

# Sin systemctl accesible ni respuesta no se modifica nada; la consulta tiene plazo.
new_case systemctl-sin-respuesta
systemctl_bin="$case_root/systemctl-bin/systemctl"
cat > "$systemctl_bin" <<'SH'
#!/usr/bin/env bash
sleep 20
SH
chmod 755 "$systemctl_bin"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
start=$(date +%s)
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/systemctl-timeout.out" 2>&1; then
  fail "systemctl sin respuesta debía detener la retirada"
fi
elapsed=$(($(date +%s) - start))
((elapsed < 9)) || fail "la consulta a systemctl no tuvo plazo"
[[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd" ]] || fail "quitó binarios sin respuesta de systemd"
echo "OK systemctl sin respuesta y límite de espera"

# Una ruta XDG relativa solo se acepta si la CLI puede resolver una ruta absoluta.
new_case xdg-relativo
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
XDG_CONFIG_HOME=relativo-config "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/relative-xdg.out" 2>&1 &&
  fail "XDG_CONFIG_HOME relativo no resuelto debía detener la retirada"
grep -q 'XDG_CONFIG_HOME relativo' "$tmp/relative-xdg.out" || { cat "$tmp/relative-xdg.out"; fail "no explicó el error de XDG_CONFIG_HOME relativo"; }
[[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd" ]] || fail "quitó binarios con XDG_CONFIG_HOME relativo"
echo "OK XDG_CONFIG_HOME relativo no resuelto"

# Sin gestor accesible se sigue solo si la CLI confirma que no hay unidad instalada.
new_case sin-systemd-unidad
cat > "$case_root/systemctl-bin/systemctl" <<'SH'
#!/usr/bin/env bash
echo 'Failed to connect to bus: No medium found' >&2
exit 1
SH
chmod 755 "$case_root/systemctl-bin/systemctl"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
"$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/no-systemd.out"
grep -q 'No hay gestor systemd de usuario accesible y no consta una unidad instalada' "$tmp/no-systemd.out" ||
  fail "no explicó que siguió sin gestor y sin unidad registrada"
[[ ! -e "$HOME/.local/bin/omabot" && ! -e "$HOME/.local/bin/omabotd" ]] || fail "no retiró la instalación sin servicio"
echo "OK sin gestor accesible y sin unidad instalada"

# Una respuesta exitosa de la CLI con un error genérico no acredita que falte la unidad.
new_case sin-systemd-cli-error
cat > "$case_root/systemctl-bin/systemctl" <<'SH'
#!/usr/bin/env bash
echo 'Failed to connect to bus: No medium found' >&2
exit 1
SH
cat > "$case_root/origen binarios/omabot" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == "service status" ]]; then
  echo 'Error genérico de prueba; no acredita unidad ausente'
  exit 0
fi
exit 0
SH
chmod 755 "$case_root/systemctl-bin/systemctl" "$case_root/origen binarios/omabot"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/no-systemd-cli-error.out" 2>&1; then
  fail "un error genérico de la CLI no debía permitir la retirada"
fi
[[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd" ]] || fail "quitó binarios ante un error genérico de la CLI"
! grep -q 'Error genérico de prueba' "$tmp/no-systemd-cli-error.out" || fail "imprimió la salida inesperada de la CLI"
echo "OK error genérico de la CLI detiene la retirada"

# La CLI no puede acreditar la ausencia de unidad si imprime el texto y luego se cuelga.
new_case sin-systemd-cli-timeout
cat > "$case_root/systemctl-bin/systemctl" <<'SH'
#!/usr/bin/env bash
echo 'Failed to connect to bus: No medium found' >&2
exit 1
SH
cat > "$case_root/origen binarios/omabot" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == "service status" ]]; then
  printf 'Unidad:   no instalada (omabot service install)\nSystemd:  no disponible (simulación)\n'
  sleep 10
fi
exit 0
SH
chmod 755 "$case_root/systemctl-bin/systemctl" "$case_root/origen binarios/omabot"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
start=$(date +%s)
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/no-systemd-cli-timeout.out" 2>&1; then
  fail "la salida afirmativa de la CLI con timeout debía detener la retirada"
fi
elapsed=$(($(date +%s) - start))
((elapsed < 9)) || fail "el sondeo de la CLI no tuvo plazo"
[[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd" ]] || fail "quitó binarios tras agotar el sondeo de la CLI"
echo "OK timeout de la CLI invalida su salida afirmativa"

# Un diagnóstico de bus admitido no basta si systemctl acaba por plazo agotado.
for timeout_call in 1 2; do
  if ((timeout_call == 1)); then new_case systemctl-timeout-al-preparar; else new_case systemctl-timeout-al-revalidar; fi
  cat > "$case_root/systemctl-bin/systemctl" <<'SH'
#!/usr/bin/env bash
count=0
[[ ! -f "$OMABOT_TEST_STATUS_CALLS" ]] || read -r count < "$OMABOT_TEST_STATUS_CALLS"
count=$((count + 1))
printf '%s\n' "$count" > "$OMABOT_TEST_STATUS_CALLS"
echo 'Failed to connect to bus: No medium found' >&2
if ((count == OMABOT_TEST_TIMEOUT_CALL)); then sleep 10; fi
exit 1
SH
  cat > "$case_root/origen binarios/omabot" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == "service status" ]]; then
  printf 'Unidad:   no instalada (omabot service install)\nSystemd:  no disponible (simulación)\n'
fi
exit 0
SH
  chmod 755 "$case_root/systemctl-bin/systemctl" "$case_root/origen binarios/omabot"
  "$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
  export OMABOT_TEST_STATUS_CALLS="$case_root/cli-status-calls"
  export OMABOT_TEST_TIMEOUT_CALL=$timeout_call
  start=$(date +%s)
  if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/systemctl-timeout-$timeout_call.out" 2>&1; then
    fail "el diagnóstico de bus con timeout debía detener la retirada"
  fi
  elapsed=$(($(date +%s) - start))
  ((elapsed < 9)) || fail "el sondeo de systemctl no tuvo plazo"
  [[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd" ]] || fail "quitó binarios tras agotar el sondeo de systemctl"
  if ((timeout_call == 1)); then
    grep -q 'No se puede retirar el servicio o verificar el lanzador con seguridad' "$tmp/systemctl-timeout-$timeout_call.out" || fail "aceptó el sondeo agotado al preparar el plan"
  else
    grep -q 'Cambió el estado del servicio desde la confirmación' "$tmp/systemctl-timeout-$timeout_call.out" || fail "aceptó el sondeo agotado al revalidar el plan"
  fi
done
unset OMABOT_TEST_STATUS_CALLS OMABOT_TEST_TIMEOUT_CALL
echo "OK timeout de systemctl bloquea la retirada al preparar y revalidar"

# Cualquier cambio entre el plan y el sí detiene la retirada completa.
cat > "$tmp/mutate-before-prompt.bash" <<'SH'
if [[ "${OMABOT_TEST_HOOK_DONE:-0}" != 1 ]]; then
  trap '
    case "$BASH_COMMAND" in
      read*Retirar*)
        trap - DEBUG
        OMABOT_TEST_HOOK_DONE=1
        if [[ "$OMABOT_TEST_HOOK" == change-binary ]]; then
          mv -- "$OMABOT_TEST_TARGET" "$OMABOT_TEST_TARGET.original"
        else
          bash "$OMABOT_TEST_REPO/packaging/desktop/install-links.sh"
        fi
        ;;
    esac
  ' DEBUG
fi
SH
if ! command -v script >/dev/null; then fail "falta script(1) para probar cambios entre plan y confirmación"; fi
new_case binario-cambia-antes-del-si
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
if env BASH_ENV="$tmp/mutate-before-prompt.bash" OMABOT_TEST_HOOK=change-binary \
  OMABOT_TEST_TARGET="$HOME/.local/bin/omabotd" \
  script -qec "\"$repo_root/scripts/install.sh\" --uninstall" /dev/null <<< 's' >"$tmp/change-before-yes.out"; then
  fail "un binario cambiado después del plan debía detener la retirada"
fi
grep -q 'cambió desde la confirmación' "$tmp/change-before-yes.out" || fail "no detectó el cambio entre el plan y el sí"
[[ -e "$HOME/.local/bin/omabot" && -e "$HOME/.local/bin/omabotd.original" ]] || fail "retiró más elementos tras el cambio"
echo "OK cambio entre plan y sí detiene toda la retirada"

new_case aparece-lanzador-antes-del-si
make_binary "$case_root/origen binarios/omabot-desktop" fake-desktop
make_binary "$case_root/systemctl-bin/omabot-desktop" fake-desktop
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
if env BASH_ENV="$tmp/mutate-before-prompt.bash" OMABOT_TEST_HOOK=new-launcher \
  OMABOT_TEST_REPO="$repo_root" \
  script -qec "\"$repo_root/scripts/install.sh\" --uninstall" /dev/null <<< 's' >"$tmp/new-launcher-before-yes.out"; then
  fail "un lanzador nuevo después del plan debía detener la retirada"
fi
grep -q 'lanzador o su raíz cambió desde el plan' "$tmp/new-launcher-before-yes.out" || fail "no detectó el elemento nuevo entre el plan y el sí"
[[ -e "$HOME/.local/bin/omabot" && -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "retiró más elementos después de aparecer el lanzador"
echo "OK elemento nuevo entre plan y sí detiene toda la retirada"

# Todo lo propio se enumera, se confirma una vez y se retira en orden.
new_case retirada-completa
make_service_fakes
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf '# omaBOT-test-owned\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
printf 'Environment=OMABOT_DATA_DIR=/tmp/fake-daemon-data=SEGMENT XDG_CONFIG_HOME=/tmp/fake-daemon-config FAKE_SECRET_DO_NOT_PRINT=FAKE_SECRET_VALUE_123\n' >> "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
printf 'Environment="FAKE_SECRET_DO_NOT_PRINT=FAKE_SECRET_VALUE_123\n' >> "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
mkdir -p "$XDG_DATA_HOME/omabot"
printf 'dato ficticio\n' > "$XDG_DATA_HOME/omabot/dato"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
printf 'inactive\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
bash "$repo_root/packaging/desktop/install-links.sh"
if ! command -v script >/dev/null; then fail "falta script(1) para probar la confirmación interactiva"; fi
if ! script -qec "\"$repo_root/scripts/install.sh\" --uninstall" /dev/null <<< $'s\nn' >"$tmp/complete-remove.out"; then
  cat "$tmp/complete-remove.out"
  fail "falló la retirada interactiva"
fi
assert_eq "$(grep -c '¿Retirar lo anterior?' "$tmp/complete-remove.out")" 1 "la retirada debe preguntar una sola vez"
grep -q 'pararlo puede interrumpir lo que estén haciendo los bots' "$tmp/complete-remove.out" || fail "no avisó antes de confirmar que parar omaBOT puede interrumpir turnos"
grep -Fq 'OMABOT_DATA_DIR=/tmp/fake-daemon-data=SEGMENT' "$tmp/complete-remove.out" || fail "no mostró el valor con '=' de OMABOT_DATA_DIR"
grep -Fq 'XDG_CONFIG_HOME=/tmp/fake-daemon-config' "$tmp/complete-remove.out" || fail "no mostró la configuración que indica la unidad"
! grep -Fq 'FAKE_SECRET_VALUE_123' "$tmp/complete-remove.out" || fail "mostró una variable ajena con valor ficticio sensible"
grep -Fq 'No se pudieron determinar todas las rutas indicadas por la unidad' "$tmp/complete-remove.out" || fail "no indicó que omitió una asignación de entorno ilegible"
[[ ! -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" ]] || fail "no retiró la unidad acreditada"
[[ ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "no retiró el lanzador acreditado"
[[ ! -e "$HOME/.local/bin/omabotd" && ! -e "$HOME/.local/bin/omabot" ]] || fail "no retiró los binarios al final"
assert_eq "$(cat "$OMABOT_TEST_SYSTEMCTL_STATE.order")" "lanzador-presente" "el lanzador se retiró antes que el servicio"
assert_eq "$(cat "$XDG_DATA_HOME/omabot/dato")" "dato ficticio" "se borraron los datos"
systemctl_calls=$(wc -l < "$OMABOT_TEST_SYSTEMCTL_LOG")
"$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/second-remove.out"
grep -q 'No hay nada acreditado que quitar' "$tmp/second-remove.out" || fail "la segunda retirada no fue vacía e idempotente"
assert_eq "$(wc -l < "$OMABOT_TEST_SYSTEMCTL_LOG")" "$systemctl_calls" "la segunda retirada actuó sobre systemd"
echo "OK retirada total, confirmación única y segunda ejecución vacía"

# Una unidad borrada no demuestra que systemd haya parado el servicio.
new_case unidad-borrada-activa
make_service_fakes
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf '# omaBOT-test-owned\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
bash "$repo_root/packaging/desktop/install-links.sh"
rm -- "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/missing-active.out" 2>&1; then
  fail "la unidad borrada con servicio activo debía detener la retirada"
fi
grep -q 'no se acredita parada' "$tmp/missing-active.out" || fail "no informó el servicio cargado sin fichero"
[[ -e "$HOME/.local/bin/omabot" && -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] ||
  fail "continuó retirando elementos con el servicio activo"
echo "OK unidad borrada con servicio activo detiene toda la retirada"

# Si solo hay parte de la instalación, se quita lo propio que queda sin inventar componentes.
new_case retirada-parcial
make_service_fakes
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf '# omaBOT-test-owned\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
printf 'inactive\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
"$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/partial-remove.out"
[[ ! -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" && ! -e "$HOME/.local/bin/omabot" ]] ||
  fail "no retiró la parte restante de la instalación"
[[ -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] && fail "inventó un lanzador inexistente"
echo "OK retirada parcial"

# Una unidad modificada por la persona queda intacta y se informa.
new_case unidad-ajena
make_service_fakes
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf 'unidad con cambios de prueba\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/foreign-unit.out" 2>&1; then
  fail "una unidad modificada debía detener la retirada"
fi
grep -q 'no se acredita parada ni titularidad propia' "$tmp/foreign-unit.out" || fail "no informó que la unidad es ajena o cambió"
[[ -f "$XDG_CONFIG_HOME/systemd/user/omabotd.service" ]] || fail "retiró la unidad ajena"
[[ -e "$HOME/.local/bin/omabot" ]] || fail "quitó los binarios junto a una unidad ajena"
echo "OK unidad modificada conservada sin retirada parcial"

# Una respuesta negativa o la falta de terminal deja todo sin cambios.
new_case cancelacion
make_service_fakes
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
printf '# omaBOT-test-owned\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
printf 'inactive\n' > "$OMABOT_TEST_SYSTEMCTL_STATE"
bash "$repo_root/packaging/desktop/install-links.sh"
script -qec "\"$repo_root/scripts/install.sh\" --uninstall" /dev/null <<< 'n' >"$tmp/no-remove.out"
[[ -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" && -e "$HOME/.local/bin/omabotd" &&
   -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "la respuesta no alteró la instalación"
script -qec "\"$repo_root/scripts/install.sh\" --uninstall" /dev/null </dev/null >"$tmp/eof-remove.out"
grep -q 'Desinstalación cancelada' "$tmp/eof-remove.out" || fail "EOF no se interpretó como negativa"
[[ -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" && -e "$HOME/.local/bin/omabotd" &&
   -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "EOF alteró la instalación"
if "$repo_root/scripts/install.sh" --uninstall </dev/null >"$tmp/no-terminal.out" 2>&1; then
  fail "la retirada no interactiva debía pedir confirmación explícita"
fi
[[ -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" && -e "$HOME/.local/bin/omabotd" &&
   -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "la falta de terminal alteró la instalación"
echo "OK cancelación y ausencia de terminal sin cambios"

# Si falla parar el servicio o sigue activo, no se toca el lanzador ni los binarios.
for state in fail-disable stay-active; do
  new_case "servicio-$state"
  make_service_fakes
  mkdir -p "$XDG_CONFIG_HOME/systemd/user"
  printf '# omaBOT-test-owned\n' > "$XDG_CONFIG_HOME/systemd/user/omabotd.service"
  "$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
  bash "$repo_root/packaging/desktop/install-links.sh"
  printf '%s\n' "$state" > "$OMABOT_TEST_SYSTEMCTL_STATE"
  if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/$state.out" 2>&1; then
    fail "la retirada debía fallar con systemctl en estado $state"
  fi
  [[ -e "$XDG_CONFIG_HOME/systemd/user/omabotd.service" && -e "$HOME/.local/bin/omabotd" &&
     -e "$XDG_DATA_HOME/applications/omabot.desktop" ]] || fail "continuó después del fallo del servicio ($state)"
done
echo "OK fallo del servicio y proceso aún activo detienen la retirada"

# Una interrupción al publicar el segundo binario deja registro verificable; el reintento
# completa la instalación inicial y también una actualización sin confundirla con un archivo ajeno.
new_case recuperacion
wrapper="$tmp/mv-wrapper"
mkdir -p "$wrapper"
real_mv=$(command -v mv)
cat > "$wrapper/mv" <<'SH'
#!/usr/bin/env bash
dest=${!#}
if [[ "${dest##*/}" == "${OMABOT_TEST_FAIL_NAME:-}" && -n "${OMABOT_TEST_FAIL_NAME:-}" && ! -e "$OMABOT_TEST_FAIL_MARK" ]]; then
  : > "$OMABOT_TEST_FAIL_MARK"
  if [[ "${OMABOT_TEST_AFTER_MOVE:-0}" == 1 ]]; then
    "$OMABOT_REAL_MV" "$@"
    kill -9 "$PPID"
    exit 91
  fi
  if [[ "${OMABOT_TEST_KILL_PARENT:-0}" == 1 ]]; then
    kill -9 "$PPID"
  fi
  exit 91
fi
exec "$OMABOT_REAL_MV" "$@"
SH
chmod +x "$wrapper/mv"
fail_mark="$tmp/publicacion-interrumpida"
if (PATH="$wrapper:$PATH" OMABOT_REAL_MV="$real_mv" OMABOT_TEST_FAIL_NAME=omabot OMABOT_TEST_FAIL_MARK="$fail_mark" OMABOT_TEST_KILL_PARENT=1 \
  "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/interrupted-first.out" 2>&1) 2>/dev/null; then
  fail "la interrupción simulada de la instalación inicial no ocurrió"
fi
[[ -f "$HOME/.local/bin/omabotd" && ! -e "$HOME/.local/bin/omabot" ]] || fail "el primer binario no quedó en el estado esperado tras la interrupción"
assert_path_entry omabotd "$HOME/.local/bin/omabotd"
stale_operation=$(find "$HOME/.local/bin" -maxdepth 1 -type d -name '.omabot-install.*' -print -quit)
[[ -n "$stale_operation" && -d "$stale_operation" ]] || fail "el corte forzado no dejó el temporal privado"
assert_eq "$(stat -c '%d' "$stale_operation")" "$(stat -c '%d' "$HOME/.local/bin")" "el temporal no comparte sistema de ficheros con el destino"
printf 'fichero ajeno\n' > "$HOME/.local/bin/.omabot.stale"
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
[[ -d "$stale_operation" ]] || fail "la operación nueva limpió un temporal privado ajeno"
assert_eq "$(cat "$HOME/.local/bin/.omabot.stale")" "fichero ajeno" "se borró un temporal ajeno con ese nombre"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "no se recuperó la instalación inicial"
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "no se completó el segundo binario"

make_binary "$case_root/origen binarios/omabotd" fake-daemon-v2
make_binary "$case_root/origen binarios/omabot" fake-cli-v2
rm -f -- "$fail_mark"
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/interrupted-update.out" 2>&1; then
  fail "el directorio de binarios reemplazó una versión instalada"
fi
grep -q -- '--sin-servicio' "$tmp/interrupted-update.out"
assert_eq "$("$HOME/.local/bin/omabotd")" "fake-daemon" "el daemon instalado cambió"
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli" "el segundo binario cambió pese a la interrupción"
"$repo_root/scripts/install.sh" --sin-servicio "$case_root/origen binarios" >/dev/null
staged=("$HOME"/.local/omabot-preparado.*/)
assert_eq "$("${staged[0]}omabotd")" "fake-daemon-v2" "no se preparó el daemon nuevo"
assert_eq "$("${staged[0]}omabot")" "fake-cli-v2" "no se preparó la CLI nueva"
assert_path_entry omabotd "$HOME/.local/bin/omabotd"
assert_path_entry omabot "$HOME/.local/bin/omabot"
echo "OK recuperación tras interrupción y preparación aislada de la actualización"

# Un destino pendiente con los mismos bytes, pero otro inode, no se acepta al recuperar ni retirar.
new_case identidad-pendiente
make_binary "$case_root/origen binarios/omabot" fake-cli-pendiente
rm -f -- "$fail_mark"
if (PATH="$wrapper:$PATH" OMABOT_REAL_MV="$real_mv" OMABOT_TEST_FAIL_NAME=omabot OMABOT_TEST_FAIL_MARK="$fail_mark" OMABOT_TEST_AFTER_MOVE=1 \
  "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/pending-published.out" 2>&1) 2>/dev/null; then
  fail "debía ocurrir el corte después de publicar el binario pendiente"
fi
assert_path_entry omabot "$HOME/.local/bin/omabot"
cp -- "$HOME/.local/bin/omabot" "$case_root/copia pendiente idéntica"
mv -fT -- "$case_root/copia pendiente idéntica" "$HOME/.local/bin/omabot"
make_binary "$case_root/origen binarios/omabot" fake-cli-v3
if "$repo_root/scripts/install.sh" "$case_root/origen binarios" >"$tmp/pending-copy-install.out" 2>&1; then
  fail "la copia de otro inode no debía aceptarse como binario pendiente"
fi
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/pending-copy-remove.out" 2>&1; then
  fail "la copia de otro inode no debía borrarse como binario pendiente"
fi
assert_eq "$("$HOME/.local/bin/omabot")" "fake-cli-pendiente" "la copia pendiente fue alterada"
echo "OK identidad del inode y el contenido pendiente"

# Un slot de registro enlazado no autoriza a borrar registros en su destino.
new_case slot-enlazado
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
rm -- "$HOME/.local/bin/omabotd"
external_slot="$case_root/slot externo"
mv -- "$HOME/.local/bin/.omabot-install-v1/omabotd" "$external_slot"
ln -s -- "$external_slot" "$HOME/.local/bin/.omabot-install-v1/omabotd"
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/linked-slot.out" 2>&1; then
  fail "un slot enlazado debía impedir la desinstalación segura"
fi
external_record=$(find "$external_slot" -maxdepth 1 -type f -name 'version-*' -print -quit)
[[ -n "$external_record" && -f "$external_record" ]] || fail "el slot enlazado permitió borrar un registro externo"
[[ -L "$HOME/.local/bin/.omabot-install-v1/omabotd" ]] || fail "se alteró el slot enlazado"
echo "OK slot enlazado conservado"

# Una entrada ajena que coincide con el patrón version-* no se elimina como registro.
new_case registro-ajeno
"$repo_root/scripts/install.sh" "$case_root/origen binarios" >/dev/null
rm -- "$HOME/.local/bin/omabotd"
foreign_record="$HOME/.local/bin/.omabot-install-v1/omabotd/version-ajena"
printf 'contenido ajeno\n' > "$foreign_record"
if "$repo_root/scripts/install.sh" --uninstall --yes >"$tmp/foreign-record.out" 2>&1; then
  fail "un registro con nombre ajeno debía impedir la desinstalación"
fi
assert_eq "$(cat "$foreign_record")" "contenido ajeno" "se borró una entrada ajena version-*"
echo "OK registro ajeno conservado"

new_case compilacion
checkout="$case_root/checkout"$'\n'
fake_tools="$case_root/herramientas"
mkdir -p "$checkout/scripts" "$checkout/apps/desktop" "$checkout/packaging/desktop" "$fake_tools" "$case_root/builds"
installer="$checkout/scripts/install.sh"
cp -- "$repo_root/scripts/install.sh" "$installer"
cp -- "$repo_root/scripts/entorno-linux.sh" "$checkout/scripts/entorno-linux.sh"
cp -- "$repo_root/packaging/desktop/install-links.sh" "$checkout/packaging/desktop/install-links.sh"
cp -- "$repo_root/packaging/desktop/install-links.py" "$checkout/packaging/desktop/install-links.py"
cp -- "$repo_root/packaging/desktop/omabot.desktop" "$checkout/packaging/desktop/omabot.desktop"
cp -- "$repo_root/Cargo.toml" "$checkout/Cargo.toml"
cp -- "$repo_root/apps/desktop/package.json" "$checkout/apps/desktop/package.json"
mkdir -p "$checkout/apps/desktop/src-tauri"
cp -a -- "$repo_root/apps/desktop/src-tauri/icons" "$checkout/apps/desktop/src-tauri/"

if "$installer" --help >"$tmp/build-help.out" 2>&1; then
  fail "la ayuda debía salir con el estado de uso"
fi
grep -q 'No se permite como root' "$tmp/build-help.out" || fail "la ayuda no explica el rechazo de root"
grep -q 'cachés habituales de npm y Cargo' "$tmp/build-help.out" || fail "la ayuda no explica las cachés"

# Bash no permite cambiar EUID. Simula el otro UID solo en una copia de prueba.
simulated_installer="$checkout/scripts/install-uid-ficticio.sh"
sed 's/((EUID == 0))/((TEST_EFFECTIVE_UID == 0))/; s/((EUID != 0))/((TEST_EFFECTIVE_UID != 0))/' "$installer" >"$simulated_installer"
chmod +x "$simulated_installer"
root_installer=$installer
if ((EUID != 0)); then root_installer=$simulated_installer; fi
build_installer=$installer
if ((EUID == 0)); then build_installer=$simulated_installer; fi
export TEST_EFFECTIVE_UID=1000

ln -s -- "$(command -v uname)" "$fake_tools/uname"
if PATH="$fake_tools" "$BASH" "$build_installer" --build >"$tmp/no-cargo.out" 2>&1; then
  fail "la compilación sin cargo debía fallar"
fi
grep -q 'Rust, con cargo y rustc' "$tmp/no-cargo.out" || fail "no avisó de que faltaba cargo"
[[ ! -e "$HOME/.local" ]] || fail "se creó el destino sin cargo"

cat >"$fake_tools/cargo" <<'FAKE'
#!/usr/bin/env bash
set -eu
echo cargo >>"$TEST_TOOL_LOG"
[[ "$PWD" == "$TEST_CHECKOUT" && "$RUSTUP_AUTO_INSTALL" == 0 ]]
[[ "$*" != --version ]] || exit 0
touch cargo-invocado
[[ "$#" == 13 && "$1 $2 $3 $4" == 'build --release --locked --target-dir' ]]
target=$5
shift 5
[[ "$*" == '-p omabotd -p omabot-cli -p omabot-desktop --features omabot-desktop/custom-protocol' ]]
[[ "$target" == "$TMPDIR"/omabot-release.*/target && -f apps/desktop/frontend-listo ]]
[[ ${OMABOT_REQUIRE_WEB:-} == 1 && -f apps/desktop/dist-web/index.html ]]
[[ "$CARGO_HOME" == "$HOME/cargo-cache" && "$CARGO_BUILD_BUILD_DIR" == "$target" ]]
[[ "$target" != "$CARGO_TARGET_DIR" && ! -e "$target/release" ]]
[[ "${TEST_BUILD_FAIL:-}" != sin-artefactos ]] || exit 0
mkdir -p "$target/release"
for name in omabotd omabot omabot-desktop; do
  printf '#!/bin/sh\necho compilado-%s\n' "$name" >"$target/release/$name"
  chmod 755 "$target/release/$name"
done
[[ "${TEST_BUILD_FAIL:-0}" == 0 ]]
FAKE
cat >"$fake_tools/npm" <<'FAKE'
#!/usr/bin/env bash
set -eu
echo npm >>"$TEST_TOOL_LOG"
if [[ "$*" == --version ]]; then
  [[ "$npm_config_offline" == true && "$npm_config_update_notifier" == false ]]
  echo 10.9.0
  exit 0
fi
[[ "$PWD" == "$TEST_CHECKOUT/apps/desktop" ]]
[[ "$npm_config_cache" == "$HOME/npm-cache" ]]
mkdir -p "$npm_config_cache"
case "$*" in
  'ci --no-audit --no-fund') [[ "${TEST_BUILD_FAIL:-}" != deps ]] && touch dependencias-listas ;;
  'run build')
    [[ -f dependencias-listas && "${TEST_BUILD_FAIL:-}" != frontend ]]
    if [[ "${TEST_BUILD_FAIL:-}" == signal ]]; then kill -TERM "$TEST_INSTALLER_PID"; fi
    touch frontend-listo
    ;;
  'run build:web')
    [[ -f frontend-listo ]]
    mkdir -p dist-web
    printf '<!doctype html>\n' > dist-web/index.html
    ;;
  *) exit 1 ;;
esac
FAKE
for tool in rustc node cc pkg-config; do
  cat >"$fake_tools/$tool" <<'FAKE'
#!/usr/bin/env bash
echo "${0##*/}" >>"$TEST_TOOL_LOG"
[[ "${0##*/}" != node ]] || echo v22.12.0
FAKE
  chmod +x "$fake_tools/$tool"
done
cat >"$fake_tools/ldconfig" <<'FAKE'
#!/usr/bin/env bash
printf '\tlibayatana-appindicator3.so.1 (libc6,x86-64) => /usr/lib/libayatana-appindicator3.so.1\n'
FAKE
chmod +x "$fake_tools/ldconfig"
chmod +x "$fake_tools/cargo" "$fake_tools/npm"

(
  export PATH="$fake_tools:$PATH" TEST_CHECKOUT="$checkout" TMPDIR="$case_root/builds"
  export TEST_TOOL_LOG="$case_root/herramientas.log"
  export CARGO_HOME="$HOME/cargo-cache" npm_config_cache="$HOME/npm-cache"
  export CARGO_TARGET_DIR="$case_root/target configurado"
  mkdir -p -- "$CARGO_TARGET_DIR/release"
  for name in omabotd omabot omabot-desktop; do
    make_binary "$CARGO_TARGET_DIR/release/$name" "señuelo-$name"
  done
  if TEST_EFFECTIVE_UID=0 "$root_installer" --build >"$tmp/root-build.out" 2>&1; then
    fail "se permitió compilar como root"
  fi
  grep -q 'No se permite --build como root' "$tmp/root-build.out" || fail "sin diagnóstico del rechazo de root"
  [[ ! -e "$TEST_TOOL_LOG" && ! -e "$HOME/.local" ]] || fail "el rechazo ejecutó herramientas o creó el destino"
  TEST_EFFECTIVE_UID=0 "$root_installer" "$case_root/origen binarios" >/dev/null
  [[ ! -e "$TEST_TOOL_LOG" ]] || fail "se ejecutaron herramientas sin --build"
  cp -a -- "$HOME/.local/bin" "$case_root/anterior"
  for stage in deps frontend cargo signal sin-artefactos; do
    status=0
    rm -f -- "$checkout/cargo-invocado"
    TEST_BUILD_FAIL="$stage" "$BASH" -c 'export TEST_INSTALLER_PID=$$; exec "$1" --build --yes --sin-servicio' _ "$build_installer" >"$tmp/build-failed.out" 2>&1 || status=$?
    case "$stage" in
      deps) grep -q 'No se pudieron preparar las dependencias' "$tmp/build-failed.out" || fail "sin diagnóstico de npm ci" ;;
      frontend) grep -q 'No se pudo compilar el frontend' "$tmp/build-failed.out" || fail "sin diagnóstico del frontend" ;;
      cargo) grep -q 'No se pudo compilar omaBOT con Cargo' "$tmp/build-failed.out" || fail "sin diagnóstico de Cargo" ;;
      signal) assert_eq "$status" 143 "la compilación no terminó por SIGTERM" ;;
      sin-artefactos) grep -q 'Cargo no produjo la salida release esperada' "$tmp/build-failed.out" || fail "sin diagnóstico de salida ausente" ;;
    esac
    [[ "$status" != 0 ]] || fail "la compilación fallida o interrumpida debía detenerse"
    if [[ "$stage" != cargo && "$stage" != sin-artefactos && -e "$checkout/cargo-invocado" ]]; then
      fail "Cargo arrancó tras fallar o interrumpirse el frontend"
    fi
    diff -r -- "$case_root/anterior" "$HOME/.local/bin" || fail "el fallo cambió la instalación"
    [[ -z "$(ls -A -- "$TMPDIR")" ]] || fail "el fallo dejó archivos temporales"
  done
  assert_eq "$(stat -c '%i' "$HOME/.local/bin/omabot")" "$(stat -c '%i' "$registry"/omabot/version-*)" "el fallo rompió el registro previo"
  for args in --uninstall; do
    if "$build_installer" --build "$args" >/dev/null 2>&1; then fail "opciones incompatibles aceptadas"; fi
  done
  if "$build_installer" --build "$case_root/origen binarios" >/dev/null 2>&1; then
    fail "se aceptó un origen junto a --build"
  fi

  entry_inode=$(stat -c '%i' "$registry/omabot/path-v1")
  "$build_installer" --build --yes --sin-servicio >/dev/null
  "$build_installer" --build --yes --sin-servicio >/dev/null
  assert_eq "$(stat -c '%i' "$registry/omabot/path-v1")" "$entry_inode" "la preparación alteró el registro activo"
  diff -r -- "$case_root/anterior" "$HOME/.local/bin" || fail "la preparación cambió la instalación"
  staged=("$HOME"/.local/omabot-preparado.*/)
  assert_eq "${#staged[@]}" 2 "cada preparación debe quedar separada"
  for name in omabotd omabot omabot-desktop; do
    for version in "${staged[@]}"; do
      assert_eq "$("$version$name")" "compilado-$name" "no se preparó $name compilado"
    done
    assert_eq "$("$CARGO_TARGET_DIR/release/$name")" "señuelo-$name" "se sobrescribió el target configurado"
  done
  for version in "${staged[@]}"; do
    [[ ! -e "$version/web" ]] || fail "se preparó una carpeta web separada"
  done
  [[ ! -e "$XDG_DATA_HOME/omabot-web" ]] || fail "la preparación publicó la interfaz fuera del staging"
  "$installer" --uninstall --yes >/dev/null
  [[ -z "$(ls -A -- "$HOME/.local/bin")" ]] || fail "quedaron binarios o registros de la compilación"
  [[ -z "$(ls -A -- "$TMPDIR")" ]] || fail "quedaron artefactos temporales de compilación"
)
echo "OK compilación release aislada y fallo sin cambios"

cli_binary=${OMABOT_TEST_CLI:-"$repo_root/target/debug/omabot"}
if [[ -x "$cli_binary" ]]; then
  bash "$repo_root/scripts/test_install_cli.sh" "$cli_binary"
else
  echo "CLI real no probada: no hay binario omabot compilado en $cli_binary"
fi

echo "Todas las pruebas de instalación han pasado."
