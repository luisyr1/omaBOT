#!/usr/bin/env bash
# Ensayo sin red ni gestor de sesión. Ejecutar como usuario normal.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/codigo"
mkdir -p "$repo/scripts" "$repo/apps/desktop" "$tmp/tools" "$tmp/home"
cp "$(dirname "$0")/install.sh" "$repo/scripts/"
touch "$repo/Cargo.toml" "$repo/scripts/entorno-linux.sh"

cat > "$tmp/tools/fake" <<'SH'
#!/usr/bin/env bash
set -eu
case "${0##*/} $1" in
  'df '*) echo 'fs 0 0 9000000 0% /' ;;
  'rustc --version'|'cargo --version') exit 0 ;;
  'systemctl --user')
    case "$2" in
      show-environment) env | grep -E '^(HOME|XDG_)' ;;
      show)
        if [[ -f "$XDG_CONFIG_HOME/systemd/user/omabotd.service" ]]; then
          printf 'LoadState=loaded\nActiveState=active\nMainPID=4321\n'
        else
          printf 'LoadState=not-found\nActiveState=inactive\nMainPID=0\n'
        fi ;;
      *) touch "$TMPDIR/service"; exit 90 ;;
    esac ;;
  'npm ci')
    if [[ $CASE == dns ]]; then
      echo 'npm error code EAI_AGAIN' >&2
      echo 'Authorization: Bearer oculto'
      echo 'npm error request to https://oculto@registry.invalid/pkg?dato=oculto failed' >&2
      exit 17
    elif [[ $CASE == timeout ]]; then
      echo 'npm error code ETIMEDOUT' >&2
      echo 'Set-Cookie: id=oculto' >&2
      echo 'Cookie: id=oculto' >&2
      exit 17
    elif [[ $CASE == mixed ]]; then
      echo 'npm error code ETIMEDOUT'
      echo 'npm error EACCES: permission denied, open cache' >&2
      exit 17
    elif [[ $CASE == headers ]]; then
      echo 'npm error code EAI_AGAIN' >&2
      printf '%s\n' '{"Set-Cookie": [' '  "id=oculto"' ']}'
      echo '{"name":"Set-Cookie","value":"id=oculto"}' >&2
      exit 17
    fi ;;
  'npm run') exit 0 ;;
  'cargo build')
    [[ $5 == "$TMPDIR"/omabot-release.*/target ]]
    case "$CASE" in
      download)
        echo 'error: failed to download from https://example.invalid/pkg?dato=oculto' >&2
        echo '  [18] Transferred a partial file (transfer closed)' >&2
        exit 101 ;;
      compile)
        echo 'warning: spurious network error: failed to download from cache' >&2
        echo 'error[E0308]: mismatched types' >&2
        echo '{"token":"oculto"}' >&2
        printf '%s\n' '{"token":' '  "oculto"}' >&2
        exit 101 ;;
      auth|localized|operation|unknown|slow)
        echo 'error: failed to fetch' >&2
        if [[ $CASE != unknown && $CASE != slow ]]; then echo '  Connection reset' >&2; fi
        case "$CASE" in
          auth) echo '  failed to authenticate when downloading repository via ssh-agent' ;;
          localized) echo '  failed to download: Permiso denegado (os error 13)' ;;
          operation) echo '  failed to download: Operation not permitted (os error 1)' ;;
          unknown) echo '  unknown cause' ;;
          slow) echo '  [28] Timeout was reached' ;;
        esac
        exit 101 ;;
      ssh)
        echo 'error: failed to fetch' >&2
        echo '  Permission denied (publickey)' >&2
        exit 101 ;;
      filesystem)
        echo 'error: failed to download' >&2
        echo '  Permission denied (os error 13)' >&2
        exit 101 ;;
      denied)
        echo 'error: failed to download from https://example.invalid/pkg' >&2
        echo '  failed to get successful HTTP response from https://example.invalid/pkg, got 403' >&2
        exit 101 ;;
      ok)
        mkdir -p "$5/release"
        for name in omabot omabotd omabot-desktop; do
          printf '#!/bin/sh\necho simulado\n' > "$5/release/$name"
          chmod +x "$5/release/$name"
        done ;;
    esac ;;
  *) exit 91 ;;
esac
SH
chmod +x "$tmp/tools/fake"
for tool in systemctl df npm cargo rustc; do ln -s fake "$tmp/tools/$tool"; done

fail() { echo "FALLO en $scenario: $*" >&2; exit 1; }
run_case() {
  local status=0 output
  local scenario=$1 expected=$2 diagnostic=$3
  shift 3
  output=$(env -i HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/home/config" XDG_DATA_HOME="$tmp/home/data" \
    XDG_RUNTIME_DIR="$tmp/home/run" XDG_STATE_HOME="$tmp/home/state" XDG_CACHE_HOME="$tmp/home/cache" \
    TMPDIR="$tmp" PATH="$tmp/tools:/usr/bin:/bin" CASE="$scenario" \
    bash "$repo/scripts/install.sh" --build --yes "$@" 2>&1) || status=$?
  [[ $status == "$expected" ]] || fail "salida $status, se esperaba $expected"
  [[ $output == *"$diagnostic"* ]] || fail "falta $diagnostic"
  [[ $output != *oculto* && $output != *https://* ]] || fail "datos sin sanear"
  [[ ! -e "$tmp/service" ]] || fail "se intentó modificar el servicio"
  if ((status)); then
    diff -r "$tmp/before" "$tmp/home" || fail "cambió la instalación"
    [[ $output != *"Programas preparados"* && $output != *"Binarios instalados"* &&
       $output != *"está activo y responde"* && $output != *"Abre «omaBOT»"* ]] || fail "falso éxito"
  fi
  case "$scenario" in
    dns|timeout|headers|download|slow)
      [[ $output == *"Falló la descarga"* && $output == *"reintenta"* &&
         $output == *"scripts/install.sh --build"* && $output != *"No se pudo compilar"* ]] || fail "guía de descarga"
      if [[ $scenario != download && $scenario != slow ]]; then
        [[ $output == *"con npm"* ]] || fail "falta npm"
      else
        [[ $output == *"con Cargo"* ]] || fail "falta Cargo"
      fi
      if (($#)); then [[ $output == *"--build --sin-servicio"* ]] || fail "cambió el modo"; fi ;;
    *)
      [[ $output != *"reintenta"* && $output != *"Falló la descarga"* ]] || fail "consejo de red indebido" ;;
  esac
  if [[ $scenario == compile ]]; then
    [[ $output == *"No se pudo compilar omaBOT con Cargo."* ]] || fail "falta el diagnóstico de compilación"
  fi
  printf 'OK %s (%s) %s\n' "$scenario" "$status" "$diagnostic"
}

cp -a "$tmp/home" "$tmp/before"
run_case dns 17 EAI_AGAIN
run_case download 101 'Transferred a partial file'
run_case compile 101 'error[E0308]'
run_case denied 101 403

# Repetir con unidad, programas y datos previos, sin arrancar ningún proceso.
mkdir -p "$tmp/home/"{.local/bin,config/systemd/user,data/omabot}
for name in omabot omabotd omabot-desktop; do
  printf '#!/bin/sh\nexit 90\n' > "$tmp/home/.local/bin/$name"
  chmod 755 "$tmp/home/.local/bin/$name"
done
echo anterior > "$tmp/home/config/systemd/user/omabotd.service"
echo ficticio > "$tmp/home/data/omabot/datos"
chmod 600 "$tmp/home/data/omabot/datos"
cp -a "$tmp/home/." "$tmp/before/"
run_case timeout 17 ETIMEDOUT
run_case mixed 17 EACCES
run_case headers 17 EAI_AGAIN
run_case auth 101 'failed to authenticate'
run_case localized 101 'os error 13'
run_case operation 101 'os error 1'
run_case unknown 101 'failed to fetch'
run_case slow 101 'Timeout was reached'
run_case ssh 101 'Permission denied (publickey)'
run_case filesystem 101 'Permission denied (os error 13)'
run_case dns 17 EAI_AGAIN
run_case download 101 'Transferred a partial file'
run_case compile 101 'error[E0308]'
run_case dns 17 EAI_AGAIN --sin-servicio
run_case ok 0 'Programas preparados' --sin-servicio
for name in omabot omabotd omabot-desktop; do
  [[ $("$tmp/home/.local"/omabot-preparado.*/"$name") == simulado ]]
done
[[ $(stat -c %a "$tmp/home/data/omabot/datos") == 600 ]]
