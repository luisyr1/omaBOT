#!/usr/bin/env bash
# Copia las tres órdenes de DIRECTORIO en una sesión sin ~/.local/bin.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
tmp=$(mktemp -d /tmp/omabot-hints.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/casa con espacios y \$literal"
export PATH="$tmp/bin:/usr/bin:/bin"
if command -v omabot >/dev/null; then
  echo 'La prueba requiere un PATH sin omabot.' >&2
  exit 1
fi
mkdir -p "$HOME" "$tmp/bin" "$tmp/origen"

cat > "$tmp/bin/systemctl" <<'SH'
#!/bin/sh
case "$*" in
  "--user show "*)
    printf 'LoadState=not-found\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\nFragmentPath=\nMainPID=0\nNeedDaemonReload=no\n' ;;
  *) exit 1 ;;
esac
SH
cat > "$tmp/origen/omabot" <<'SH'
#!/bin/sh
[ "$0" = "$HOME/.local/bin/omabot" ] || exit 1
[ "$1" = service ] || exit 1
case "$2" in
  status|install) [ "$#" -eq 2 ] || exit 1 ;;
  enable) [ "$#" -eq 3 ] && [ "$3" = --ahora ] || exit 1 ;;
  *) exit 1 ;;
esac
printf '%s\n' "$*"
SH
printf '#!/bin/sh\nexit 1\n' > "$tmp/origen/omabotd"
chmod +x "$tmp/bin/systemctl" "$tmp/origen/"*

output=$(env -i HOME="$HOME" PATH="$PATH" bash "$root/scripts/install.sh" "$tmp/origen")
[[ "$output" == *'Aviso: la ruta actual de omabotd'*'--bin RUTA'*'Cuando quieras instalar la unidad:'* ]] || {
  echo 'Falta el aviso de ruta incompatible antes de instalar la unidad.' >&2
  exit 1
}
failed=0
check_hint() {
  local command result
  command=$(sed -n "s/^$1//p" <<< "$output")
  if result=$(env -i HOME="$HOME" PATH="$PATH" bash -c "$command") && [[ "$result" == "$2" ]]; then
    printf 'OK  %s\n' "$command"
  else
    printf 'FALLO (%s)  %s\n' "$?" "$command" >&2
    failed=1
  fi
}
check_hints() {
  check_hint '.*compruébalo con ' 'service status'
  check_hint 'Cuando quieras instalar la unidad: ' 'service install'
  check_hint 'Para activarlo y arrancarlo ahora: ' 'service enable --ahora'
}
check_hints

export HOME="$tmp/niño"
mkdir -p "$HOME"
for locale in C C.UTF-8; do
  output=$(env -i HOME="$HOME" PATH="$PATH" LC_ALL="$locale" bash "$root/scripts/install.sh" "$tmp/origen")
  if [[ "$output" == *'Aviso: la ruta actual de omabotd'* || "$output" == *'--bin RUTA'* ]]; then
    echo "Aviso innecesario para una ruta con ñ en $locale." >&2
    failed=1
  fi
  check_hints
done
exit "$failed"
