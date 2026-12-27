#!/usr/bin/env bash
# Comprobación manual en Omarchy: pulsa Super, busca omaBOT y comprueba su
# icono; ábrelo y confirma que aparece la ventana principal. Si hay varias
# ventanas, comprueba que se agrupan bajo una sola entrada del lanzador.
# Para validar la instalación por usuario, ejecuta:
#   desktop-file-validate "${XDG_DATA_HOME:-$HOME/.local/share}/applications/omabot.desktop"
# Para la instalación mediante el paquete Arch, ejecuta:
#   desktop-file-validate /usr/share/applications/omabot.desktop
# Una salida vacía y un código de salida cero indican que la entrada es válida.
# Si desktop-file-validate está disponible, las pruebas también validan la
# entrada instalada en el perfil temporal, el lanzador distribuido y la plantilla
# renderizada. Si falta, se omite esa validación formal; siguen las demás
# comprobaciones de instalación, icono y apertura del menú simulado.
# Desde la raíz del repositorio, ejecuta ambas pruebas por separado:
#   python3 -B scripts/test_desktop_launcher.py
#     Comprueba la entrada instalada, el SVG y la apertura del menú simulado.
#   bash packaging/desktop/test-install-links.sh
#     Comprueba la instalación, los PNG, el lanzador y la plantilla renderizada.
# Conserva el mensaje de éxito u omisión de desktop-file-validate de cada una
# junto con su resultado, para saber qué validación formal se ha ejecutado.
set -euo pipefail

origen=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
raiz=$(mktemp -d)
trap 'rm -r -- "$raiz"' EXIT
export HOME="$raiz/home" XDG_DATA_HOME="$raiz/data con espacios" XDG_CONFIG_HOME="$raiz/config"
export XDG_CACHE_HOME="$raiz/cache" XDG_RUNTIME_DIR="$raiz/runtime"
export XDG_DATA_DIRS="$raiz/share" XDG_CONFIG_DIRS="$raiz/etc"
mkdir -p "$HOME" "$raiz/bin" "$XDG_CONFIG_HOME"
ln -s -- "$(type -P true)" "$raiz/bin/omabot-desktop"
export PATH="$raiz/bin:$PATH"

lanzador="$XDG_DATA_HOME/applications/omabot.desktop"
icono="$XDG_DATA_HOME/icons/hicolor/scalable/apps/omabot.svg"
# Una ruta explícita ausente no se sustituye por el ejecutable del PATH.
bash "$origen/install-links.sh" --check-install --desktop-bin "$HOME/omabot-desktop"
if bash "$origen/install-links.sh" --desktop-bin "$HOME/omabot-desktop"; then exit 1; fi
[[ ! -e "$lanzador" ]]
# Una FIFO con permiso de ejecución tampoco sirve como programa.
mkfifo -m 700 "$HOME/omabot-desktop"
if bash "$origen/install-links.sh" --desktop-bin "$HOME/omabot-desktop"; then
  echo "Se aceptó una FIFO como ejecutable de escritorio" >&2
  exit 1
fi
[[ ! -e "$lanzador" && ! -e "$icono" ]]
install -Dm644 -- "$origen/omabot.desktop.hbs" "$lanzador"
if bash "$origen/install-links.sh"; then exit 1; fi
cmp -- "$origen/omabot.desktop.hbs" "$lanzador"
[[ ! -e "$icono" ]]
rm -- "$lanzador"

mkdir -p "$raiz/ajeno"
for padre in applications icons omabot; do
  # El primer rechazo pudo crear directorios vacíos antes de ver la colisión.
  rm -r -- "$XDG_DATA_HOME"
  mkdir -p "$XDG_DATA_HOME"
  ln -s -- "$raiz/ajeno" "$XDG_DATA_HOME/$padre"
  if bash "$origen/install-links.sh"; then exit 1; fi
  [[ -z $(ls -A -- "$raiz/ajeno") ]]
done
rm -- "$XDG_DATA_HOME/omabot"

bash "$origen/install-links.sh"
mapfile -t inventario < <(find "$XDG_DATA_HOME" -type f | sort | xargs -d '\n' stat -c '%n %i %y')
[[ ${#inventario[@]} == 14 ]]
bash "$origen/install-links.sh"
mapfile -t repetido < <(find "$XDG_DATA_HOME" -type f | sort | xargs -d '\n' stat -c '%n %i %y')
[[ ${inventario[*]} == "${repetido[*]}" ]]

cmp -- "$origen/omabot.desktop" "$lanzador"
iconos="$origen/../../apps/desktop/src-tauri/icons"
cmp -- "$iconos/icon.svg" "$icono"
for entrada in 32:32x32 64:64x64 128:128x128 256:128x128@2x 512:icon; do
  size=${entrada%%:*}
  cmp -- "$iconos/${entrada#*:}.png" "$XDG_DATA_HOME/icons/hicolor/${size}x${size}/apps/omabot.png"
done

# Una confirmación ligada a una raíz XDG no puede retirar otra raíz si el enlace cambia.
mv -- "$icono" "$raiz/icono-fuera-del-plan"
plan=$(bash "$origen/install-links.sh" --list-owned)
root_line=$(grep -F $'raiz\t' <<< "$plan")
expected_root=${root_line#*$'\t'}
expected_root_path=${expected_root%%$'\t'*}
expected_root_id=${expected_root#*$'\t'}
declare -a expected_args=(--uninstall --expect-root-path "$expected_root_path" --expect-root-id "$expected_root_id")
while IFS=$'\t' read -r disposition relative identity; do
  [[ "$disposition" == raiz ]] || expected_args+=(--expect-item "$relative=$identity")
done <<< "$plan"
mv -- "$raiz/icono-fuera-del-plan" "$icono"
verify_args=(--verify-plan "${expected_args[@]:1}")
if bash "$origen/install-links.sh" "${verify_args[@]}"; then exit 1; fi
[[ -f "$icono" ]] || fail "el helper retiró un elemento nuevo tras el plan"
mv -- "$XDG_DATA_HOME" "$raiz/data-original"
mkdir -p "$raiz/otro-data"
ln -s -- "$raiz/otro-data" "$XDG_DATA_HOME"
if bash "$origen/install-links.sh" "${expected_args[@]}"; then exit 1; fi
[[ -z $(find "$raiz/otro-data" -mindepth 1 -print -quit) ]]
rm -- "$XDG_DATA_HOME"
mv -- "$raiz/data-original" "$XDG_DATA_HOME"

# Los destinos conservados también forman parte de la confirmación.
mv -- "$lanzador" "$raiz/lanzador-propio"
printf 'lanzador ajeno de prueba\n' > "$lanzador"
plan=$(bash "$origen/install-links.sh" --list-owned)
root_line=$(grep -F $'raiz\t' <<< "$plan")
expected_root=${root_line#*$'\t'}
expected_root_path=${expected_root%%$'\t'*}
expected_root_id=${expected_root#*$'\t'}
declare -a preserved_args=(--expect-root-path "$expected_root_path" --expect-root-id "$expected_root_id")
while IFS=$'\t' read -r disposition relative identity; do
  [[ "$disposition" == raiz ]] || preserved_args+=(--expect-item "$relative=$identity")
done <<< "$plan"
printf 'lanzador ajeno modificado\n' > "$lanzador"
if bash "$origen/install-links.sh" --verify-plan "${preserved_args[@]}"; then exit 1; fi
[[ -f "$lanzador" ]] || fail "la verificación quitó un lanzador conservado"
rm -- "$lanzador"
mv -- "$raiz/lanzador-propio" "$lanzador"

# Un destino ajeno también queda ligado a la identidad que se mostró.
mv -- "$icono" "$raiz/icono-propio"
printf 'icono ajeno de prueba\n' > "$icono"
plan=$(bash "$origen/install-links.sh" --list-owned)
grep -Fq $'conservar\ticons/hicolor/scalable/apps/omabot.svg\tconservar:' <<< "$plan" || fail "no incluyó el icono ajeno en el plan"
root_line=$(grep -F $'raiz\t' <<< "$plan")
expected_root=${root_line#*$'\t'}
expected_root_path=${expected_root%%$'\t'*}
expected_root_id=${expected_root#*$'\t'}
declare -a foreign_args=(--expect-root-path "$expected_root_path" --expect-root-id "$expected_root_id")
while IFS=$'\t' read -r disposition relative identity; do
  [[ "$disposition" == raiz ]] || foreign_args+=(--expect-item "$relative=$identity")
done <<< "$plan"
printf 'icono ajeno de prueba cambiado\n' > "$icono"
if bash "$origen/install-links.sh" --verify-plan "${foreign_args[@]}"; then exit 1; fi
[[ -f "$icono" ]] || fail "la verificación quitó un icono ajeno"
rm -- "$icono"
mv -- "$raiz/icono-propio" "$icono"

install -m644 -- "$origen/omabot.desktop.hbs" "$lanzador"
if bash "$origen/install-links.sh" --uninstall; then exit 1; fi
cmp -- "$origen/omabot.desktop.hbs" "$lanzador"
[[ ! -e "$icono" && -z $(find "$XDG_DATA_HOME/icons" -type f -print) ]]
rm -- "$lanzador"
bash "$origen/install-links.sh" --uninstall
bash "$origen/install-links.sh"
bash "$origen/install-links.sh" --uninstall
[[ -z $(find "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" -type f -print) ]]

# Una interrupción se informa sin cambios; la recuperación explícita restaura y permite un plan nuevo.
bash "$origen/install-links.sh"
plan=$(bash "$origen/install-links.sh" --list-owned)
root_line=$(grep -F $'raiz\t' <<< "$plan")
expected_root=${root_line#*$'\t'}
expected_root_path=${expected_root%%$'\t'*}
expected_root_id=${expected_root#*$'\t'}
declare -a interrupted_args=(--expect-root-path "$expected_root_path" --expect-root-id "$expected_root_id")
while IFS=$'\t' read -r disposition relative identity; do
  [[ "$disposition" == raiz ]] || interrupted_args+=(--expect-item "$relative=$identity")
done <<< "$plan"
capturado="$XDG_DATA_HOME/omabot/desktop-install-v2/0/capturado"
mv -- "$lanzador" "$capturado"
captured_identity=$(stat -c '%d:%i' -- "$capturado")
captured_hash=$(sha256sum -- "$capturado" | cut -d' ' -f1)
if bash "$origen/install-links.sh" --verify-plan "${interrupted_args[@]}" >"$raiz/verify-interrupted.out" 2>&1; then
  fail "el plan debía detenerse ante la operación interrumpida"
fi
grep -Fq 'bash packaging/desktop/install-links.sh --recover' "$raiz/verify-interrupted.out" || fail "no indicó la orden de recuperación"
grep -Fq 'scripts/install.sh --uninstall' "$raiz/verify-interrupted.out" || fail "no indicó que hay que generar un plan nuevo"
[[ ! -e "$lanzador" && "$(stat -c '%d:%i' -- "$capturado")" == "$captured_identity" &&
   "$(sha256sum -- "$capturado" | cut -d' ' -f1)" == "$captured_hash" ]] || fail "la verificación modificó el archivo capturado"
if bash "$origen/install-links.sh" --recover </dev/null >"$raiz/recover-no-tty.out" 2>&1; then
  fail "la recuperación no debe continuar sin confirmación interactiva"
fi
[[ "$(stat -c '%d:%i' -- "$capturado")" == "$captured_identity" ]] || fail "la recuperación sin terminal modificó el registro"
script -qec "bash \"$origen/install-links.sh\" --recover" /dev/null <<< 's' >"$raiz/recover-confirmed.out"
grep -Fq 'Se restaurará' "$raiz/recover-confirmed.out" || fail "no mostró qué iba a restaurar"
[[ -f "$lanzador" && "$(stat -c '%d:%i' -- "$lanzador")" == "$captured_identity" && ! -e "$capturado" ]] ||
  fail "la recuperación no restauró el mismo archivo"
plan=$(bash "$origen/install-links.sh" --list-owned)
root_line=$(grep -F $'raiz\t' <<< "$plan")
expected_root=${root_line#*$'\t'}
expected_root_path=${expected_root%%$'\t'*}
expected_root_id=${expected_root#*$'\t'}
declare -a recovered_args=(--uninstall --expect-root-path "$expected_root_path" --expect-root-id "$expected_root_id")
while IFS=$'\t' read -r disposition relative identity; do
  [[ "$disposition" == raiz ]] || recovered_args+=(--expect-item "$relative=$identity")
done <<< "$plan"
bash "$origen/install-links.sh" "${recovered_args[@]}"
[[ ! -e "$lanzador" && ! -e "$icono" ]] || fail "la retirada con el plan nuevo no limpió los enlaces propios"
printf '%s\n' 'Recuperación explícita, confirmación y retirada con plan nuevo: OK'

printf '%s\n' 'Instalación repetible, colisiones y retirada: OK'
python3 -B "$origen/test-install-links.py"

# Render mínimo de la plantilla con los valores del lanzador distribuido.
sed '/{{#if comment}}/d; /{{\/if}}/d; s/{{name}}/omaBOT/g;
       s/{{comment}}/Tu equipo de bots/g; s/{{exec}}/omabot-desktop/g;
       s/{{icon}}/omabot/g; s/{{categories}}/Utility;/g' \
      "$origen/omabot.desktop.hbs" > "$raiz/plantilla.desktop"
cmp -- "$origen/omabot.desktop" "$raiz/plantilla.desktop"
if command -v desktop-file-validate >/dev/null; then
  if desktop-file-validate "$origen/omabot.desktop" "$raiz/plantilla.desktop" >"$raiz/desktop-file-validate.log" 2>&1; then
    printf '%s\n' 'desktop-file-validate éxito: lanzador y plantilla renderizada OK'
  else
    estado=$?
    printf 'desktop-file-validate error (estado %s): lanzador o plantilla renderizada\n' "$estado" >&2
    cat -- "$raiz/desktop-file-validate.log" >&2
    exit "$estado"
  fi
else
  printf '%s\n' 'desktop-file-validate omitido: no está instalado; lanzador y plantilla sin validar formalmente.'
fi

grep -Fxq 'StartupWMClass=omabot' "$origen/omabot.desktop"
grep -Fq 'glib::set_prgname(Some("omabot"))' "$origen/../../apps/desktop/src-tauri/src/main.rs"
grep -Fq '"title": "omaBOT"' "$origen/../../apps/desktop/src-tauri/tauri.conf.json"
