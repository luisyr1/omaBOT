#!/usr/bin/env bash
# Ensayo con el paquete real de release.py, binarios falsos y systemd simulado.
set -euo pipefail
# Solo etiquetas fijas. El informe de timeout descarta el resto de stderr.
phase() {
  printf '\nOMABOT_PHASE %s %d\n' "$1" "$SECONDS" >&2
}
phase preparacion
repo=$(cd -- "${BASH_SOURCE[0]%/*}/.." && pwd -P)
# sockaddr_un admite rutas cortas, aunque TMPDIR del worktree sea largo.
tmp=$(mktemp -d /tmp/omabot-package.XXXXXXXX)
cleanup() {
  if [[ -s "$tmp/active" ]]; then kill "$(cat "$tmp/active")" 2>/dev/null || true; fi
  if [[ ${OMABOT_TEST_KEEP_TMP:-0} == 1 ]]; then
    printf 'OMABOT_TEST_TMP=%s\n' "$tmp" >&2
  else
    rm -rf -- "$tmp"
  fi
}
trap cleanup EXIT
export HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data"
export XDG_RUNTIME_DIR="$tmp/run" PATH="$tmp/tools:$PATH"
export XDG_STATE_HOME="$tmp/state" XDG_CACHE_HOME="$tmp/cache"
export SIM_DAEMON_LOG="$tmp/daemon.log"
unset OMABOT_SOCKET OMABOT_DATA_DIR
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$tmp/tools" "$tmp/bin" "$tmp/staging" "$tmp/python"
# La copia comprueba /proc. Simula el inventario de procesos para que el ensayo
# no vea otros daemons del mismo usuario, conservando SQLite y los cerrojos reales.
cat > "$tmp/python/sitecustomize.py" <<'EOF'
import os
import signal
import sys
import time

if sys.argv[1:2] == ['proteger'] and os.getenv('SIM_SHORT_GUARD'):
    alarm = signal.alarm
    signal.alarm = lambda seconds: alarm(1 if seconds == 110 else seconds)

scandir = os.scandir

def simulated_scandir(path="."):
    if not isinstance(path, int) and os.fspath(path) == "/proc":
        if os.getenv("SIM_GUARD_TIMEOUT") and sys.argv[1:2] == ["proteger"]:
            time.sleep(30)
        return scandir(os.environ["SIM_EMPTY_PROC"])
    return scandir(path)

os.scandir = simulated_scandir

mkdir = os.mkdir

def simulated_mkdir(path, *args, **kwargs):
    if os.getenv("SIM_BACKUP_FAILURE") and ".provisional-" in os.fspath(path):
        raise PermissionError("copia simulada no escribible")
    return mkdir(path, *args, **kwargs)

os.mkdir = simulated_mkdir

# El sandbox local puede prohibir bind(2); en CI se usa el socket real.
if os.getenv("OMABOT_TEST_SIMULATE_PEER") == "1":
    import socket
    import struct
    import sys

    if sys.argv[0] == "-" or sys.argv[1:2] == ["turnos"]:
        class SimulatedPeer:
            def __init__(self, _family):
                pass

            def __enter__(self):
                return self

            def __exit__(self, *_exc):
                return False

            def settimeout(self, _timeout):
                pass

            def connect(self, _path):
                pass

            def getsockopt(self, *_options):
                with open(os.environ["SIM_STATE"]) as state:
                    return struct.pack("3i", int(state.read()), os.geteuid(), os.getegid())

            def makefile(self, _mode):
                import io
                import json

                class Replies(io.BytesIO):
                    def write(self, data):
                        request = json.loads(data)
                        reply = {"type": request["req"]["type"]}
                        if reply["type"] == "bot_states":
                            from pathlib import Path
                            busy = Path(os.environ["SIM_BUSY"])
                            state = busy.read_text().strip() if busy.exists() else "idle"
                            reply["states"] = [{"state": state}]
                        self.seek(0)
                        self.truncate()
                        super().write(json.dumps({"kind": "reply", "id": request["id"], "reply": reply}).encode() + b"\n")
                        self.seek(0)
                        return len(data)

                return Replies()

        socket.socket = SimulatedPeer
EOF
export SIM_EMPTY_PROC="$tmp/proc" PYTHONPATH="$tmp/python"
mkdir "$SIM_EMPTY_PROC"
cd -- "$repo"
cp -a Cargo.toml LICENSE NOTICE packaging "$tmp/staging/"
mkdir -p "$tmp/staging/scripts"
cp -a scripts/{install.sh,base-datos.py,entorno-linux.sh} "$tmp/staging/scripts/"
mkdir -p "$tmp/staging/apps/desktop/src-tauri"
cp -a apps/desktop/package.json "$tmp/staging/apps/desktop/"
cp -a apps/desktop/src-tauri/{icons,tauri.conf.json} "$tmp/staging/apps/desktop/src-tauri/"
printf '# Cambios de prueba\n' > "$tmp/staging/CHANGELOG.md"
export SIM_UNIT="$XDG_CONFIG_HOME/systemd/user/omabotd.service"
export SIM_STATE="$tmp/active" SIM_ENABLED="$tmp/enabled"
export SIM_FAILED="$tmp/failed" SIM_STARTED="$tmp/started"
export SIM_FAILURE="$tmp/failure" SIM_ROLLBACK="$tmp/rollback-window"
export SIM_BUSY="$tmp/busy" SIM_DROPINS="$tmp/dropins"
cat > "$tmp/tools/ldconfig" <<'EOF'
#!/bin/sh
for name in libwebkit2gtk-4.1.so.0 libjavascriptcoregtk-4.1.so.0 libgtk-3.so.0 libsoup-3.0.so.0 libdbus-1.so.3 libayatana-appindicator3.so.1; do
  [ "$name" = "${SIM_MISSING_LIBRARY:-}" ] || printf '\t%s (libc6,x86-64) => /usr/lib/%s\n' "$name" "$name"
done
EOF
# Como systemd: un ajuste posterior («zz-») puede vaciar la condición del bloqueo, aunque su
# fichero siga en DropInPaths.
cat > "$tmp/tools/sim-bloqueado" <<'EOF'
#!/usr/bin/env bash
grep -Fxq 'ConditionPathExists=!/dev/null' "$SIM_UNIT.d/omabot-update-incomplete.conf" 2>/dev/null &&
  ! grep -q '/zz-' "$SIM_DROPINS" 2>/dev/null
EOF
cat > "$tmp/tools/busctl" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$*" == '--user --json=short get-property org.freedesktop.systemd1 /org/freedesktop/systemd1/unit/omabotd_2eservice org.freedesktop.systemd1.Unit Conditions' ]]
entries=
if sim-bloqueado; then entries='["ConditionPathExists",false,true,"/dev/null",0]'; fi
printf '{"type":"a(sbbsi)","data":[%s]}\n' "$entries"
EOF
cat > "$tmp/tools/systemctl" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$1" == --user ]]
shift
block="$SIM_UNIT.d/omabot-update-incomplete.conf"
case "$1" in
  show-environment)
    [[ ! -e "$SIM_FAILURE" || $(cat "$SIM_FAILURE") != sin-inicio ]]
    printf 'HOME=%s\nXDG_CONFIG_HOME=%s\nXDG_DATA_HOME=%s\nXDG_RUNTIME_DIR=%s\n' "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR"
    ;;
  show)
    enabled=disabled
    [[ ! -e "$SIM_ENABLED" ]] || enabled=enabled
    if [[ -f "$SIM_UNIT" ]]; then
      printf 'LoadState=loaded\nFragmentPath=%s\n' "$SIM_UNIT"
      command=$(sed -n 's/^ExecStart=//p' "$SIM_UNIT")
      printf 'ExecStart={ path=%s ; argv[]=%s ; }\n' "$command" "$command"
      sed -n '/^Environment=/p' "$SIM_UNIT"
    else
      printf 'LoadState=not-found\nFragmentPath=\n'
    fi
    if [[ -e "$SIM_STATE" ]]; then
      printf 'ActiveState=active\nMainPID=%s\n' "${SIM_WRONG_PID:-$(cat "$SIM_STATE")}"
    elif [[ -e "$SIM_FAILED" ]]; then
      printf 'ActiveState=failed\nMainPID=0\n'
    else
      printf 'ActiveState=inactive\nMainPID=0\n'
    fi
    printf 'UnitFileState=%s\nNeedDaemonReload=no\n' "$enabled"
    # Como systemd: solo una unidad cargada tiene ajustes, en una línea y separados por espacios.
    if [[ -f "$SIM_UNIT" ]]; then
      dropins=()
      [[ ! -e "$SIM_DROPINS" ]] || mapfile -t dropins < "$SIM_DROPINS"
      [[ ! -f "$block" ]] || dropins+=("$block")
      printf 'DropInPaths=%s\n' "${dropins[*]}"
      ((${#dropins[@]} < 2)) || printf '%s\n' "${dropins[*]}" >> "$SIM_DROPINS.vistos"
    fi
    ;;
  login)
    if [[ -e "$SIM_ENABLED" ]]; then exec "$0" --user start omabotd.service; fi
    ;;
  enable)
    [[ -s "$SIM_STATE" ]]
    [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) != activar ]]
    touch "$SIM_ENABLED"
    ;;
  disable) rm -f -- "$SIM_ENABLED" ;;
  reset-failed)
    [[ "$2" == omabotd.service && ! -e "$SIM_UNIT" && -e "$SIM_FAILED" ]]
    rm -- "$SIM_FAILED"
    ;;
  daemon-reload)
    if [[ ${SIM_SHORT_GUARD:-} && $(cat "$SIM_FAILURE" 2>/dev/null || true) == publicacion ]]; then
      # Pausa real: tiene que durar más que el plazo de SIM_SHORT_GUARD.
      "$SIM_REAL_SLEEP" 2
      for suffix in .lock .mcp.lock; do
        if flock -n "$XDG_RUNTIME_DIR/omabot/omabotd.sock$suffix" true; then
          echo "Se perdió un cerrojo" >&2
          exit 9
        fi
      done
      if [[ -e "$SIM_UNIT" ]]; then
        printf 'publicación protegida\n' >> "$SIM_ROLLBACK"
        exit 1
      fi
      printf 'reversión protegida\n' >> "$SIM_ROLLBACK"
    fi
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == base-nueva ]]; then
      mkdir -p -- "$XDG_DATA_HOME/omabot"
      python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=7")' "$XDG_DATA_HOME/omabot/omabot.sqlite"
    fi
    ;;
  start)
    if sim-bloqueado; then exit 0; fi
    # Como systemd, iniciar una unidad ya activa conserva su proceso.
    if [[ -s "$SIM_STATE" ]]; then exit 0; fi
    # Traspaso: la guarda ya ha terminado y el daemon del servicio aún no existe.
    if [[ -n ${SIM_RIVAL_DAEMON:-} ]]; then
      rival_status=0
      (
        cd -- "$SIM_RIVAL_DIR"
        OMABOT_DATA_DIR="$XDG_DATA_HOME/omabot" OMABOT_SOCKET="$SIM_RIVAL_DIR/rival.sock" \
          OMABOT_ENGINE=fake OMABOT_LOG_SINK=stderr XDG_CONFIG_HOME="$SIM_RIVAL_DIR/config" \
          XDG_RUNTIME_DIR="$SIM_RIVAL_DIR/run" XDG_STATE_HOME="$SIM_RIVAL_DIR/state" \
          timeout --kill-after=1s 5s "$SIM_RIVAL_DAEMON"
      ) 9<&- </dev/null > "$SIM_RIVAL_DIR/log" 2>&1 || rival_status=$?
      echo "$rival_status" > "$SIM_RIVAL_DIR/status"
      stat -c %n "$XDG_DATA_HOME/omabot/"omabot.sqlite* > "$SIM_RIVAL_DIR/bases" 2>/dev/null || true
    fi
    touch "$SIM_STARTED"
    [[ ! -e "$SIM_FAILED" ]]
    identity=$(sed -n 's/^Environment=OMABOT_INSTALLATION_ID=//p' "$SIM_UNIT")
    [[ "$identity" =~ ^[0-9a-f]{32}$ ]]
    if [[ -d "$XDG_DATA_HOME/omabot" ]]; then
      [[ $(cat "$XDG_DATA_HOME/omabot/.sim-installation" 2>/dev/null) == "$identity" ]]
    else
      mkdir -m 700 -p -- "$XDG_DATA_HOME/omabot"
      printf '%s\n' "$identity" > "$XDG_DATA_HOME/omabot/.sim-installation"
    fi
    chmod 700 -- "$XDG_DATA_HOME/omabot"
    version=$("$HOME/.local/bin/omabot" --version)
    failure=$(cat "$SIM_FAILURE" 2>/dev/null || true)
    if [[ "$version" == 'omabot 1.1.0' && "$failure" == antes-de-migrar || "$failure" == sin-abrir ]]; then
      exit 1
    fi
    rm -f -- "$XDG_DATA_HOME/omabot/.omabot-install-check"
    if [[ "$failure" == inicio || "$failure" == sin-respuesta ]]; then
      data="$XDG_DATA_HOME/omabot"
      python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=51")' "$data/omabot.sqlite"
      echo 'nota de prueba' > "$data/nota.txt"
      chmod 600 "$data/omabot.sqlite" "$data/nota.txt"
      [[ "$failure" != inicio ]] || exit 1
    fi
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == activar ]]; then
      python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=51")' "$XDG_DATA_HOME/omabot/omabot.sqlite"
    fi
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == arranque ]]; then
      mkdir -p -- "$XDG_DATA_HOME/omabot"
      python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=9")' "$XDG_DATA_HOME/omabot/omabot.sqlite"
      exit 1
    fi
    if [[ $("$HOME/.local/bin/omabotd" --version) == 'omabotd 1.2.0' ]]; then
      python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=52")' "$XDG_DATA_HOME/omabot/omabot.sqlite"
      [[ "$failure" != tras-migrar ]] || exit 1
    fi
    OMABOT_INSTALLATION_ID="$identity" SIM_DAEMON=1 "$HOME/.local/bin/omabotd" 9<&- </dev/null >>"$SIM_DAEMON_LOG" 2>&1 &
    echo "$!" > "$SIM_STATE"
    ;;
  stop)
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == parada && $("$HOME/.local/bin/omabotd") == roto ]]; then exit 1; fi
    if [[ -f "$SIM_STATE" ]]; then kill "$(cat "$SIM_STATE")"; fi
    rm -f -- "$SIM_STATE" "$XDG_RUNTIME_DIR/omabot/omabotd.sock"
    ;;
  is-active) [[ -e "$SIM_STATE" ]] ;;
  *) exit 1 ;;
esac
EOF
cat > "$tmp/bin/omabot" <<'EOF'
#!/usr/bin/env bash
set -eu
case "$*" in
  --version)
    if [[ ${0##*/} == staged-omabot && -v SIM_STAGED_VERSION ]]; then
      printf '%s\n' "$SIM_STAGED_VERSION"
    else
      # Permite simular bytes que no caben en una variable de entorno, como NUL.
      printf '%b\n' "${SIM_CLI_VERSION-omabot TEST_VERSION}"
    fi
    ;;
  'service install --bin '*)
    mkdir -p -- "${SIM_UNIT%/*}"
    [[ $5 == --perfil-nuevo ]]
    printf 'ExecStart=%s\nEnvironment=OMABOT_INSTALLATION_ID=%s\n' "$4" "$6" > "$SIM_UNIT"
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == corte ]]; then
      kill -KILL "$PPID"
    fi
    ;;
  'service renovar --salida '*|'service renovar --simular')
    if [[ ${3:-} == --salida && $(cat "$SIM_FAILURE" 2>/dev/null || true) == nueva-atascada ]]; then
      # Deja en su sitio una unidad nueva que no se puede borrar con rm.
      mkdir -p -- "$4"
      touch -- "$4/dentro"
      exit 1
    fi
    # Como la CLI real: conserva el programa y la identidad, y no pisa la que lleva cambios.
    if grep -q '^Nice=' "$SIM_UNIT"; then
      printf 'Le faltan estas líneas de la de omaBOT:\n  %s\n' "${SIM_UNIT_LINE:-PrivateTmp=yes}" >&2
      printf 'ln -T -- %q %q && rm -- %q && { "$HOME/.local/bin/omabot" service install --bin "$HOME/.local/bin/omabotd" --perfil-nuevo %s || { mv -fT -- %q %q; false; }; } && systemctl --user daemon-reload\n' \
        "$SIM_UNIT" "$SIM_UNIT.mia" "$SIM_UNIT" "$(sed -n 's/^Environment=OMABOT_INSTALLATION_ID=//p' "$SIM_UNIT")" \
        "$SIM_UNIT.mia" "$SIM_UNIT" >&2
      exit 1
    fi
    if [[ ${3:-} == --salida && -n ${SIM_UNIT_LINE:-} ]] && ! grep -Fxq "$SIM_UNIT_LINE" "$SIM_UNIT"; then
      { grep -E '^(ExecStart|Environment)=' "$SIM_UNIT"; echo "$SIM_UNIT_LINE"; } > "$4"
    fi
    ;;
  'service status')
    if [[ -e "$SIM_UNIT" ]] && grep -q '^Nice=' "$SIM_UNIT"; then
      printf 'Unidad:   %s (con cambios tuyos)\n' "$SIM_UNIT"
    elif [[ -e "$SIM_UNIT" ]]; then
      printf 'Unidad:   %s (la de omaBOT)\n' "$SIM_UNIT"
    else
      echo 'Unidad:   no instalada (omabot service install)'
    fi
    ;;
  status)
    [[ -e "$SIM_STATE" && "$OMABOT_SOCKET" == "$XDG_RUNTIME_DIR/omabot/omabotd.sock" ]]
    if [[ $(cat "$SIM_FAILURE" 2>/dev/null || true) == sin-respuesta ]]; then
      echo intento >> "$SIM_FAILURE.probes"
      exit 1
    fi
    ;;
  uninstall) systemctl --user disable; rm -- "$SIM_UNIT" ;;
  *) exit 1 ;;
esac
EOF
export SIM_REAL_MV
SIM_REAL_MV=$(command -v mv)
cat > "$tmp/tools/mv" <<'EOF'
#!/usr/bin/env bash
failure=$(cat "$SIM_FAILURE" 2>/dev/null || true)
if [[ "$failure" == corte-previo && ${!#} == "$HOME/.local/bin/omabotd" ||
      "$failure" == corte-actualizando && ${!#} == "$HOME/.local/bin/omabot" ]]; then
  kill -KILL "$PPID"
  exit 1
fi
if [[ "$failure" == corte-unidad && ${!#} == "$SIM_UNIT" && "$*" == *.nueva* ]]; then
  # Justo al publicar la unidad, antes de que el instalador pueda anotar nada más.
  "$SIM_REAL_MV" "$@"
  kill -TERM "$PPID"
  exit 0
fi
exec "$SIM_REAL_MV" "$@"
EOF
cat > "$tmp/daemon.c" <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#ifndef VERSION
#define VERSION "1.0.0"
#endif
#ifndef SCHEMA
#define SCHEMA 51
#endif
int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "--version")) {
        const char *reported = getenv("SIM_DAEMON_VERSION");
        puts(reported ? reported : "omabotd " VERSION);
        return 0;
    }
    if (argc == 3 && !strcmp(argv[1], "installation-profile")) {
        char path[4096], id[33];
        int n = snprintf(path, sizeof path, "%s/.sim-installation", argv[2]);
        if (n < 0 || (size_t)n >= sizeof path) return 1;
        FILE *marker = fopen(path, "r");
        if (!marker) return 1;
        int matched = fscanf(marker, "%32[0-9a-f]", id);
        fclose(marker);
        if (matched != 1 || strlen(id) != 32) return 1;
        printf("%s %d\n", id, SCHEMA);
        return 0;
    }
    if (argc == 5 && !strcmp(argv[1], "installation-profile") && !strcmp(argv[3], "--reservar")) {
        const char *names[] = {".sim-installation", ".omabot-install-check"};
        char path[4096];
        int n = snprintf(path, sizeof path, "%s", argv[2]);
        if (n < 0 || (size_t)n >= sizeof path) return 1;
        char *name = strrchr(path, '/');
        if (!name) return 1;
        *name = '\0';
        mkdir(path, 0700);
        if (mkdir(argv[2], 0700)) return 1;
        umask(077);
        for (int i = 0; i < 2; i++) {
            n = snprintf(path, sizeof path, "%s/%s", argv[2], names[i]);
            if (n < 0 || (size_t)n >= sizeof path) return 1;
            FILE *file = fopen(path, "w");
            if (!file) return 1;
            fprintf(file, "%s\n", argv[4]);
            if (fclose(file)) return 1;
        }
        return 0;
    }
    if (!getenv("SIM_DAEMON")) {
        puts("original");
        return 0;
    }
    if (getenv("OMABOT_TEST_SIMULATE_PEER") || getenv("SIM_SILENT_DAEMON")) {
        for (;;) pause();
    }
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    int n = snprintf(addr.sun_path, sizeof addr.sun_path, "%s/omabot/omabotd.sock", getenv("XDG_RUNTIME_DIR"));
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) {
        perror("daemon simulado: socket(AF_UNIX)");
        return 1;
    }
    if (n < 0 || (size_t)n >= sizeof addr.sun_path) {
        fprintf(stderr, "daemon simulado: ruta del socket excede sun_path\n");
        return 1;
    }
    if (bind(fd, (struct sockaddr *)&addr, sizeof addr)) {
        perror("daemon simulado: bind(AF_UNIX)");
        return 1;
    }
    if (listen(fd, 8)) {
        perror("daemon simulado: listen(AF_UNIX)");
        return 1;
    }
    for (;;) {
        int conn = accept(fd, NULL, NULL);
        if (conn < 0) return 1;
        FILE *client = fdopen(conn, "r");
        if (!client) { close(conn); continue; }
        char line[512];
        if (fgets(line, sizeof line, client) && strstr(line, "\"hello\"")) {
            dprintf(conn, "{\"kind\":\"reply\",\"id\":0,\"reply\":{\"type\":\"hello\"}}\n");
            if (fgets(line, sizeof line, client) && strstr(line, "\"bot_states\"")) {
                char state[32] = "idle";
                FILE *busy = fopen(getenv("SIM_BUSY"), "r");
                if (busy) {
                    if (fscanf(busy, "%31s", state) != 1) strcpy(state, "idle");
                    fclose(busy);
                }
                dprintf(conn, "{\"kind\":\"reply\",\"id\":1,\"reply\":{\"type\":\"bot_states\",\"states\":[{\"state\":\"%s\"}]}}\n", state);
            }
        }
        fclose(client);
    }
}
EOF
phase compilacion
cc -o "$tmp/bin/omabotd" "$tmp/daemon.c"
printf '#!/bin/sh\nexit 0\n' > "$tmp/bin/omabot-desktop"
chmod +x "$tmp/tools/"* "$tmp/bin/"*
make_package() {
  local output=$1 binary_dir=${2:-$tmp/bin}
  mkdir "$output"
  PYTHONPATH="$repo/scripts" python3 -B -c '
import release
from pathlib import Path
import sys
root = Path(sys.argv[3])
version = release.workspace_version(root)
archive, _ = release.package(version, Path(sys.argv[1]), Path(sys.argv[2]), root)
release.verify_package(archive.parent, f"v{version}", root)
' "$binary_dir" "$output" "$tmp/staging"
  tar -xzf "$output"/omabot-*.tar.gz -C "$output"
  if ((EUID == 0)); then
    sed -i 's/((EUID != 0))/((1))/' "$output"/omabot-*/install.sh
  fi
}
cp -- "$tmp/bin/omabot" "$tmp/cli-template"
sed -i 's/TEST_VERSION/1.0.0/' "$tmp/bin/omabot"
# Con --build se reutilizan el servicio y los binarios ficticios del paquete.
if [[ ${1:-} == --build ]]; then
  phase requisitos-fuentes
  export SIM_ROOT="$tmp/root" SIM_BIN="$tmp/bin" TMPDIR="$tmp"
  mkdir -p "$SIM_ROOT/etc" "$SIM_ROOT/run/systemd/system"
  case "$2" in
    fedora43)
      printf 'ID=fedora\nVERSION_ID=43\n' > "$SIM_ROOT/etc/os-release"
      echo /usr/lib/systemd/user/service.d/10-timeout-abort.conf > "$SIM_DROPINS"
      manager=dnf package=webkit2gtk4.1-devel runtime=webkit2gtk4.1 ;;
    debian)
      printf 'ID=debian\n' > "$SIM_ROOT/etc/os-release"
      manager=apt package=libwebkit2gtk-4.1-dev runtime=libwebkit2gtk-4.1-0 ;;
    omarchy)
      printf 'ID=omarchy\nID_LIKE=arch\n' > "$SIM_ROOT/etc/os-release"
      manager=pacman package=webkit2gtk-4.1 runtime=webkit2gtk-4.1 ;;
    *) exit 2 ;;
  esac
  simulate_root() {
    mv "$1/entorno-linux.sh" "$1/helper.sh"
    printf '%s\n' 'exec bash "${0%/*}/helper.sh" --raiz "$SIM_ROOT" "$@"' > "$1/entorno-linux.sh"
  }
  if [[ -z ${3:-} ]]; then
    make_package "$tmp/package"
    extracted=("$tmp/package"/omabot-*/install.sh)
    simulate_root "${extracted[0]%/*}/scripts"
  fi
  cd "$tmp/staging/scripts"
  simulate_root "$PWD"
  if ((EUID == 0)); then sed -i 's/((EUID != 0))/((1))/' install.sh; fi
  for tool in "$manager" rustc; do
    printf '#!/bin/sh\nexit 0\n' > "$tmp/tools/$tool"
  done
  cat > "$tmp/tools/npm" <<'EOF'
#!/bin/sh
if [ "$1" = run ] && [ "$2" = build:web ]; then
  [ "${TEST_WEB_BUILD_FAIL:-0}" != 1 ] || exit 1
  mkdir -p dist-web
  printf '%s\n' "${TEST_WEB_BUILD_CONTENT:-<!doctype html>}" > dist-web/index.html
fi
exit 0
EOF
  # El doble de Cargo apenas ocupa espacio, incluso en un /tmp pequeño.
  printf '#!/bin/sh\necho "fs 0 0 9000000 0%% /"\n' > "$tmp/tools/df"
  printf '#!/bin/sh\necho v22.12.0\n' > "$tmp/tools/node"
  printf '#!/bin/sh\n[ "$2" != "${SIM_MISSING:-}" ]\n' > "$tmp/tools/pkg-config"
  cat > "$tmp/tools/cargo" <<'EOF'
#!/bin/bash
set -eu
[[ $1 == --version ]] && exit 0
[[ $1 == build && $5 == "$TMPDIR"/omabot-release.*/target ]]
mkdir -p "$5/release"
cp "$SIM_BIN"/omabot* "$5/release/"
EOF
  chmod +x "$tmp/tools/"*
  check_session() {
    local mode=$1
    shift
    if "$@" --yes > "$tmp/session" 2>&1; then exit 1; fi
    grep -Fq "Se comprueba: $mode." "$tmp/session"
    grep -Fq 'No responde el inicio automático' "$tmp/session"
    grep -Fq -- '--sin-servicio' "$tmp/session"
    if grep -Ei 'webkit|^Falta:' "$tmp/session"; then exit 1; fi
  }
  check_missing_webkit() {
    local expected=$1 detail=$2
    shift 2
    if "$@" > "$tmp/missing" 2>&1; then exit 1; fi
    [[ $(awk -v manager="$manager" '$1 == "sudo" && $2 == manager {print $NF}' "$tmp/missing") == "$expected" ]]
    grep -Fq -- "$detail" "$tmp/missing"
    if grep -F 'No falta ningún paquete' "$tmp/missing"; then exit 1; fi
  }
  echo sin-inicio > "$SIM_FAILURE"
  # El módulo de desarrollo está disponible aunque ldconfig no liste WebKit.
  SIM_MISSING_LIBRARY=libwebkit2gtk-4.1.so.0 check_session 'compilar desde el código' ./install.sh --build
  development_detail='webkit2gtk-4.1 (ficheros de desarrollo)'
  SIM_MISSING=webkit2gtk-4.1 check_missing_webkit "$package" "$development_detail" ./install.sh --build --yes
  if [[ -z ${3:-} ]]; then
    check_session 'paquete ya compilado' "${extracted[0]}"
    library=libwebkit2gtk-4.1.so.0
    SIM_MISSING_LIBRARY=$library check_missing_webkit "$runtime" "- $library" "${extracted[0]}" --yes
    # El comprobador directo informa de paquetes y sesión en la misma ejecución.
    SIM_MISSING=webkit2gtk-4.1 check_missing_webkit "$package" "$development_detail" bash ./entorno-linux.sh --build
    grep -Fq 'Los servicios de tu usuario no responden' "$tmp/missing"
    SIM_MISSING_LIBRARY=$library check_missing_webkit "$runtime" "- $library" bash ./entorno-linux.sh
    grep -Fq 'Los servicios de tu usuario no responden' "$tmp/missing"
  fi
  rm -- "$SIM_FAILURE"
  [[ ! -e "$HOME/.local" && ! -e "$SIM_UNIT" ]]
  data="$XDG_DATA_HOME/omabot"
  mkdir -p "$XDG_DATA_HOME/omabot-web"
  printf 'ajena\n' > "$XDG_DATA_HOME/omabot-web/index.html"
  if [[ -n ${3:-} ]]; then
    echo "$3" > "$SIM_FAILURE"
    phase fallo-fuentes
    if ./install.sh --build --yes > "$tmp/error" 2>&1; then exit 1; fi
    tail -n 8 "$tmp/error"
    if grep -Eq 'activo y responde|Abre «omaBOT»|ya está al día' "$tmp/error"; then exit 1; fi
    [[ -e "$SIM_STARTED" && ! -e "$SIM_ENABLED" && ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]]
    if [[ $3 == inicio ]]; then
      [[ ! -e "$SIM_STATE" ]]
      grep -Fq 'No se pudo arrancar omaBOT' "$tmp/error"
    else
      [[ -s "$SIM_STATE" && $(wc -l < "$SIM_FAILURE.probes") -ge 2 ]]
      pid_before_retry=$(cat "$SIM_STATE")
      grep -Fq 'No se pudo obtener respuesta de omaBOT' "$tmp/error"
    fi
    grep -Fq 'journalctl --user -u omabotd' "$tmp/error"
    grep -Fq 'docs/servicio.md' "$tmp/error"
    grep -Fq 'Conserva los datos y el registro' "$tmp/error"
    grep -Fq -- '--verificar-servicio' "$tmp/error"
    operation=("$HOME"/.local/bin/.omabot-install.*/recovery)
    record=${operation[0]}
    grep -Fq "Registro: ${record%/*}" "$tmp/error"
    if grep -Ei 'programas anteriores|copia previa verificada' "$tmp/error"; then exit 1; fi
    [[ $(stat -c %a "$record") == 600 && $(stat -c %a "$data") == 700 ]]
    [[ $(stat -c %a "$data/omabot.sqlite") == 600 && $(stat -c %a "$data/nota.txt") == 600 ]]
    grep -Fxq arranque_autorizado "$record"
    identity=$(sed -n 's/^instalacion=//p' "$record")
    grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$identity" "$SIM_UNIT"
    "$HOME/.local/bin/omabot" service status | grep -q 'la de omaBOT'
    for binary in "$HOME"/.local/bin/{omabot,omabotd,omabot-desktop}; do
      cmp "$binary" "$SIM_BIN/${binary##*/}"
    done
    sha256sum "$data"/{omabot.sqlite,nota.txt,.sim-installation} "$SIM_UNIT" > "$tmp/hashes"
    rm -- "$SIM_FAILURE"
    systemctl --user daemon-reload
    systemctl --user start omabotd.service
    if [[ $3 == sin-respuesta ]]; then
      [[ $(cat "$SIM_STATE") == "$pid_before_retry" ]]
    fi
    ./install.sh --verificar-servicio "$data" "$XDG_RUNTIME_DIR/omabot/omabotd.sock" "$identity"
    PATH="$HOME/.local/bin:$PATH" bash ../packaging/desktop/install-links.sh --desktop-bin "$HOME/.local/bin/omabot-desktop"
    systemctl --user enable omabotd.service
    mv -- "${record%/*}" "$HOME/.local/recuperacion"
    sha256sum -c "$tmp/hashes"
    [[ $(stat -c %a "$data/omabot.sqlite") == 600 && $(stat -c %a "$data/nota.txt") == 600 ]]
  else
    phase instalacion-fuentes
    ./install.sh --build --yes
    [[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == ajena ]]
    mkdir -p "$XDG_DATA_HOME/ajeno"
    printf 'conservar\n' > "$XDG_DATA_HOME/ajeno/nota.txt"
    python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=51")' "$data/omabot.sqlite"
    echo 'nota de prueba' > "$data/nota.txt"
    chmod 600 "$data/omabot.sqlite" "$data/nota.txt"
  fi
  pid=${pid_before_retry:-$(cat "$SIM_STATE")}
  build_snapshot() {
    local binary
    local binaries=("$HOME"/.local/bin/{omabot,omabotd,omabot-desktop})
    local files=("${binaries[@]}" "$SIM_UNIT" "$data/omabot.sqlite" "$data/nota.txt"
      "$XDG_DATA_HOME/applications/omabot.desktop" "$XDG_DATA_HOME/icons/hicolor/scalable/apps/omabot.svg")
    [[ -f "$SIM_ENABLED" && $(cat "$SIM_STATE") == "$pid" ]]
    [[ /proc/$pid/exe -ef "$HOME/.local/bin/omabotd" ]]
    [[ $(stat -c %a "$data") == 700 ]]
    for binary in "${binaries[@]}"; do
      [[ $(stat -c %a "$binary") == 755 ]]
    done
    stat -c '%a %n' "${files[@]}"
    sha256sum "${files[@]}"
  }
  phase repeticion-fuentes
  sha256sum "$data"/{omabot.sqlite,nota.txt,.sim-installation} > "$tmp/data-before"
  if [[ -s "$XDG_DATA_HOME/omabot-web/index.html" ]]; then
    previous_web=$(cat "$XDG_DATA_HOME/omabot-web/index.html")
    if TEST_WEB_BUILD_FAIL=1 ./install.sh --build --yes > "$tmp/web-failed" 2>&1; then
      echo "La prueba esperaba el fallo de compilación web." >&2; exit 1
    fi
    [[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == "$previous_web" ]]
  fi
  TEST_WEB_BUILD_CONTENT='<!doctype html> actualizada' ./install.sh --build --yes > "$tmp/repeat"
  [[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == "$previous_web" ]]
  sha256sum "$data"/{omabot.sqlite,nota.txt,.sim-installation} > "$tmp/data-after"
  diff -u "$tmp/data-before" "$tmp/data-after"
  pid=$(cat "$SIM_STATE")
  echo "OK $2 simulado: requisito ausente, arranque y segunda instalación desde código"

  if [[ $2 == omarchy && -z ${3:-} ]]; then
    config="$XDG_CONFIG_HOME/omabot"
    mkdir -m 700 "$config"
    printf 'theme = "dark"\n' > "$config/config.toml"
    chmod 600 "$config/config.toml" "$data/.sim-installation"
    python3 - "$data/omabot.sqlite" <<'PY'
import sqlite3
import sys

with sqlite3.connect(sys.argv[1]) as db:
    db.execute("CREATE TABLE bots (id TEXT PRIMARY KEY, name TEXT)")
    db.execute("INSERT INTO bots VALUES ('bot-01', 'Asistente de prueba')")
PY
    identity=$(cat "$data/.sim-installation")
    launcher="$XDG_DATA_HOME/applications/omabot.desktop"
    icons=("$XDG_DATA_HOME"/icons/hicolor/*/apps/omabot.{svg,png})
    foreign=("${SIM_UNIT%/*}/otro.service" "${launcher%/*}/otro.desktop" "$HOME/.local/bin/otro")
    for file in "${foreign[@]}"; do printf 'archivo ajeno\n' > "$file"; done

    preserved_snapshot() {
      local files=("$data"/{omabot.sqlite,nota.txt,.sim-installation} "$config/config.toml" "${foreign[@]}")
      stat -c '%d:%i %a %n' "$data" "$config" "${files[@]}"
      sha256sum "${files[@]}"
    }
    build_snapshot > "$tmp/installed"
    preserved_snapshot > "$tmp/preserved"
    systemctl --user stop omabotd.service
    phase desinstalacion-fuentes
    ./install.sh --uninstall --yes
    [[ $(cat "$XDG_DATA_HOME/omabot-web/index.html") == "$previous_web" && $(cat "$XDG_DATA_HOME/ajeno/nota.txt") == conservar ]]
    for file in "$SIM_UNIT" "$SIM_ENABLED" "$SIM_STATE" "$launcher" "${icons[@]}" \
      "$HOME"/.local/bin/{omabot,omabotd,omabot-desktop}; do
      [[ ! -e "$file" && ! -L "$file" ]]
    done
    preserved_snapshot > "$tmp/removed"
    diff -u "$tmp/preserved" "$tmp/removed"

    ./install.sh --build --yes
    pid=$(cat "$SIM_STATE")
    grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$identity" "$SIM_UNIT"
    build_snapshot > "$tmp/reinstalled"
    diff -u "$tmp/installed" "$tmp/reinstalled"
    preserved_snapshot > "$tmp/restored"
    diff -u "$tmp/preserved" "$tmp/restored"
    echo "OK Omarchy: desinstalar y reinstalar conserva el equipo, la configuración, los permisos y los archivos ajenos"
  fi
  exit 0
fi
# El instalador sondea el servicio cada 1 s y los bots cada 2 s. Aquí se acortan esas pausas:
# el número de sondeos no se comprueba y los plazos del instalador siguen siendo los reales.
export SIM_REAL_SLEEP
SIM_REAL_SLEEP=$(command -v sleep)
cat > "$tmp/tools/sleep" <<'EOF'
#!/bin/sh
case "$*" in 1|2) set -- .2 ;; esac
exec "$SIM_REAL_SLEEP" "$@"
EOF
chmod +x "$tmp/tools/sleep"
# Dos partes independientes, cada una con su paquete y su perfil. Sin argumento van seguidas.
part=${1:-todo}
case "$part" in todo|instalacion|recuperacion|directorio) ;; *) exit 2 ;; esac
data="$XDG_DATA_HOME/omabot"
launcher="$XDG_DATA_HOME/applications/omabot.desktop"
sha=0123456789abcdef0123456789abcdef01234567
sed "s/TEST_VERSION/1.0.0 ($sha)/" "$tmp/cli-template" > "$tmp/bin/omabot"
phase empaquetado
make_package "$tmp/primera"
installer=("$tmp/primera"/omabot-*/install.sh)
resume_published() {
  local archive=$1 package_dir=${installer[0]%/*} name published
  local operation=("$HOME"/.local/bin/.omabot-install.*/)
  for name in omabotd omabot omabot-desktop; do
    cmp -- "$package_dir/$name" "$HOME/.local/bin/$name"
  done
  published=$(stat -c '%d:%i' "$HOME/.local/bin/omabotd")
  "$HOME/.local/bin/omabot" service status | grep -q 'la de omaBOT'
  local identity decoy verify_result=0
  identity=$(sed -n 's/^instalacion=//p' "${operation[0]}recovery")
  [[ "$identity" =~ ^[0-9a-f]{32}$ ]]
  grep -Fxq arranque_autorizado "${operation[0]}recovery"
  grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$identity" "$SIM_UNIT"
  systemctl --user daemon-reload
  systemctl --user start omabotd.service
  # Mismo ejecutable y perfil, pero el PID atribuido a la unidad no escucha.
  OMABOT_INSTALLATION_ID="$identity" SIM_DAEMON=1 SIM_SILENT_DAEMON=1 "$HOME/.local/bin/omabotd" &
  decoy=$!
  SIM_WRONG_PID=$decoy timeout 3s "${installer[@]}" --verificar-servicio \
    "$XDG_DATA_HOME/omabot" "$XDG_RUNTIME_DIR/omabot/omabotd.sock" "$identity" || verify_result=$?
  kill "$decoy"
  wait "$decoy" 2>/dev/null || true
  [[ $verify_result == 124 && ! -e "$SIM_ENABLED" ]]
  "${installer[@]}" --verificar-servicio "$XDG_DATA_HOME/omabot" "$XDG_RUNTIME_DIR/omabot/omabotd.sock" "$identity"
  PATH="$HOME/.local/bin:$PATH" bash "$package_dir/packaging/desktop/install-links.sh" --desktop-bin "$HOME/.local/bin/omabot-desktop"
  systemctl --user enable omabotd.service
  mv -- "${operation[0]%/}" "$archive"
  [[ $(stat -c '%d:%i' "$HOME/.local/bin/omabotd") == "$published" && -e "$SIM_ENABLED" ]]
  [[ -e "$XDG_DATA_HOME/applications/omabot.desktop" ]]
}

# Parte «directorio» (#1631): programas copiados y servicio añadido a mano. No se puede actualizar,
# y retirar solo el servicio permite pasar a la instalación completa sin perder datos ni identidad.
if [[ $part == directorio ]]; then
  phase directorio
  "${installer[@]}" "${installer[0]%/*}" > "$tmp/directorio.log" 2>&1
  grep -Fq 'no se podrá actualizar después' "$tmp/directorio.log"
  mkdir -p -- "${SIM_UNIT%/*}" "$data"
  chmod 700 "$data"
  printf 'ExecStart=%s\n' "$HOME/.local/bin/omabotd" > "$SIM_UNIT"
  identity=0123456789abcdef0123456789abcdef
  printf '%s\n' "$identity" > "$data/.sim-installation"
  python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=51")' "$data/omabot.sqlite"
  echo 'nota de prueba' > "$data/nota.txt"
  sha256sum "$data"/{omabot.sqlite,nota.txt,.sim-installation} > "$tmp/directorio.datos"
  sha256sum "$HOME"/.local/bin/omabot* "$SIM_UNIT" > "$tmp/directorio.programas"
  if "${installer[@]}" --yes > "$tmp/directorio.log" 2>&1; then exit 1; fi
  grep -Fq 'su configuración de arranque no coincide con la original' "$tmp/directorio.log"
  sha256sum --quiet -c "$tmp/directorio.programas"
  "$HOME/.local/bin/omabot" uninstall
  "${installer[@]}" --yes
  [[ -s "$SIM_STATE" && -e "$SIM_ENABLED" ]]
  grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$identity" "$SIM_UNIT"
  sha256sum --quiet -c "$tmp/directorio.datos"
  echo "OK una copia sin identidad pasa a la instalación completa y conserva sus datos"
  exit 0
fi

# Parte «instalacion»: versiones, instalación, actualización, retirada y copia previa.
if [[ $part != recuperacion ]]; then
if "${installer[@]}" </dev/null; then exit 1; fi
[[ ! -e "$HOME/.local" ]]

# Sin una biblioteca, el paquete explica qué falta y no toca nada.
if SIM_MISSING_LIBRARY=libwebkit2gtk-4.1.so.0 "${installer[@]}" --yes > "$tmp/sin-biblioteca.log" 2>&1; then exit 1; fi
grep -Fq -- '- libwebkit2gtk-4.1.so.0' "$tmp/sin-biblioteca.log"
grep -Fxq 'No se ha instalado nada. Resuelve lo anterior y repite la orden.' "$tmp/sin-biblioteca.log"
[[ ! -e "$HOME/.local" ]]
# El paquete no se compila, aunque falten herramientas para hacerlo.
if "${installer[@]}" --build --yes > "$tmp/paquete-build.log" 2>&1; then exit 1; fi
grep -q 'El paquete ya está compilado' "$tmp/paquete-build.log"
# Fedora ajusta así todos los servicios de usuario. Se mantiene durante la instalación y las
# actualizaciones de este bloque.
general_dropin=/usr/lib/systemd/user/service.d/10-timeout-abort.conf
printf '%s\n' "$general_dropin" > "$SIM_DROPINS"
phase versiones
# El sufijo exige una revisión completa y solo se admite para la CLI.
for invalid in "omabotd 1.0.0 ($sha)" "omabot 1.0.0 (${sha:1})" "omabot 1.0.0 (${sha:1}z)" \
               "omabot 1.0.0 (${sha:0:20}\x00${sha:20})" \
               "omabot 1.0.0 ($sha) extra" "omabot 1.0.0 (desconocida)" "omabot v1.0.0 ($sha)"; do
  if SIM_CLI_VERSION="$invalid" "${installer[@]}" --yes > "$tmp/invalid.log" 2>&1; then cat "$tmp/invalid.log"; exit 1; fi
  grep -Fq 'No se pudo comprobar la versión del programa nuevo' "$tmp/invalid.log"
done
# Ni siquiera el acuerdo de ambos programas convierte una versión inválida en válida.
for version in 1..0 1xyz 1.0.0+ 01.0.0 1.0.0-01 1.0.0+a..b; do
  if SIM_CLI_VERSION="omabot $version ($sha)" SIM_DAEMON_VERSION="omabotd $version" \
      "${installer[@]}" --yes > "$tmp/invalid.log" 2>&1; then cat "$tmp/invalid.log"; exit 1; fi
  grep -Fq 'No se pudo comprobar la versión del programa nuevo' "$tmp/invalid.log"
done
for invalid in "omabot 1.0.0" "omabotd 1.0.0 ($sha)" "omabotd 1.0.0 (revisión desconocida)"; do
  if SIM_DAEMON_VERSION="$invalid" "${installer[@]}" --yes > "$tmp/invalid.log" 2>&1; then exit 1; fi
  grep -Fq 'Los programas del paquete no coinciden con la versión 1.0.0' "$tmp/invalid.log"
done
# Una versión preliminar con metadatos llega hasta la comparación con el daemon.
if SIM_CLI_VERSION="omabot 1.0.0-rc.1+build.007 ($sha)" "${installer[@]}" --yes > "$tmp/invalid.log" 2>&1; then exit 1; fi
grep -Fq 'Los programas del paquete no coinciden con la versión 1.0.0-rc.1+build.007' "$tmp/invalid.log"
[[ ! -e "$SIM_STATE" && ! -e "$HOME/.local/bin/omabot" ]]
phase instalacion
"${installer[@]}" --yes
[[ -f "$SIM_STATE" && -f "$SIM_ENABLED" ]]
grep -Fq "Exec=\"$HOME/.local/bin/omabot-desktop\" %u" "$XDG_DATA_HOME/applications/omabot.desktop"
icon="$XDG_DATA_HOME/icons/hicolor/scalable/apps/omabot.svg"
cp -- "$launcher" "$tmp/launcher"
cp -- "$icon" "$tmp/icon"

phase repeticion
# Misma versión: no se para ni se cambia el arranque existente.
pid=$(cat "$SIM_STATE")
unit_before=$(sha256sum "$SIM_UNIT")
bin_before=$(stat -c '%d:%i' "$HOME/.local/bin/omabotd")
"${installer[@]}" --sin-servicio --yes
staged=("$HOME"/.local/omabot-preparado.*/)
[[ -x "${staged[0]}omabotd" && $(stat -c '%d:%i' "${staged[0]}omabotd") != "$bin_before" ]]
[[ $(stat -c '%d:%i' "$HOME/.local/bin/omabotd") == "$bin_before" && $(sha256sum "$SIM_UNIT") == "$unit_before" ]]
"${installer[@]}" > "$tmp/activo.log" 2>&1 </dev/null
grep -q 'ya está al día' "$tmp/activo.log"
[[ $(cat "$SIM_STATE") == "$pid" && -e "$SIM_ENABLED" ]]
if "${installer[@]}" --uninstall --yes > "$tmp/retirada-activa.log" 2>&1; then exit 1; fi
grep -q 'Espera a que terminen.*systemctl --user stop omabotd.service.*--uninstall' "$tmp/retirada-activa.log"
[[ $(cat "$SIM_STATE") == "$pid" && -e "$SIM_UNIT" ]]
[[ $(stat -c %a "$data") == 700 ]]
python3 - "$data/omabot.sqlite" <<'PY'
import sqlite3
import sys
with sqlite3.connect(sys.argv[1]) as db:
    db.executescript("PRAGMA user_version=51; CREATE TABLE preserved (value); INSERT INTO preserved VALUES ('sigue aquí');")
PY
db_before=$(sha256sum "$data/omabot.sqlite")

# Misma versión con otro contenido: basta con que cambie uno de los tres programas.
# Contesta «n» en una terminal simulada cuando el instalador pide confirmación.
reject_install() {
  python3 -B - "$@" <<'PY'
import os
import pty
import sys

pid, terminal = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], sys.argv[1:])
output, answered = b"", False
while True:
    try:
        chunk = os.read(terminal, 4096)
    except OSError:
        break
    if not chunk:
        break
    output += chunk
    if not answered and b"[s/N]" in output:
        os.write(terminal, b"n\n")
        answered = True
sys.stdout.buffer.write(output)
status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
sys.exit(status if answered else 99)
PY
}
installed_state() {
  stat -c '%n %d:%i %a' "$HOME/.local/bin/"{omabot,omabotd,omabot-desktop} "$launcher" "$icon"
  sha256sum "$HOME/.local/bin/"{omabot,omabotd,omabot-desktop} "$SIM_UNIT" "$data/omabot.sqlite"
  cat "$SIM_STATE"
}
state_before=$(installed_state)
phase otra-compilacion
for changed in omabotd omabot-desktop omabot; do
  cp -a -- "$tmp/bin" "$tmp/bin-otra-$changed"
  if [[ $changed == omabot ]]; then
    # Solo cambia la revisión de la CLI. Este paquete se acepta más abajo.
    sed -i "s/$sha/${sha:0:32}${sha:0:32}/" "$tmp/bin-otra-$changed/omabot"
  else
    printf '\n# otra compilación\n' >> "$tmp/bin-otra-$changed/$changed"
  fi
  make_package "$tmp/otra-$changed" "$tmp/bin-otra-$changed"
  other=("$tmp/otra-$changed"/omabot-*/install.sh)
  reject_install "${other[@]}" > "$tmp/otra-rechazada.log" 2>&1 || { cat "$tmp/otra-rechazada.log"; exit 1; }
  grep -q 'otra compilación de la misma versión (1.0.0)' "$tmp/otra-rechazada.log"
  grep -q 'Instalación cancelada' "$tmp/otra-rechazada.log"
  if "${other[@]}" > "$tmp/otra-sin-terminal.log" 2>&1 </dev/null; then exit 1; fi
  grep -q 'No hay terminal para confirmar' "$tmp/otra-sin-terminal.log"
  if grep -q 'ya está al día' "$tmp/otra-rechazada.log" "$tmp/otra-sin-terminal.log"; then exit 1; fi
  [[ $(installed_state) == "$state_before" && -e "$SIM_ENABLED" ]]
done
phase copia-preparada
# La copia preparada debe conservar la revisión del paquete, aunque la instalada sea otra.
if SIM_STAGED_VERSION="omabot 1.0.0 ($sha)" "${other[@]}" --yes > "$tmp/staged.log" 2>&1; then
  cat "$tmp/staged.log"
  exit 1
fi
grep -Fq 'Los programas del paquete no coinciden con la versión 1.0.0' "$tmp/staged.log"
[[ $(installed_state) == "$state_before" && -e "$SIM_ENABLED" ]]
phase programas-ausentes
# Sin la CLI o el daemon no se acredita la instalación: se niega y dice cuál falta.
for name in omabot omabotd; do
  mv -- "$HOME/.local/bin/$name" "$tmp/apartado"
  if "${installer[@]}" --yes > "$tmp/falta-$name.log" 2>&1; then exit 1; fi
  grep -Fq "$HOME/.local/bin/$name falta o no se puede ejecutar" "$tmp/falta-$name.log"
  [[ ! -e "$HOME/.local/bin/$name" ]]
  mv -- "$tmp/apartado" "$HOME/.local/bin/$name"
  [[ $(installed_state) == "$state_before" ]]
done
# Sin el escritorio sí se ofrece reponerlo; al rechazar, todo sigue como estaba.
mv -- "$HOME/.local/bin/omabot-desktop" "$tmp/apartado"
reject_install "${installer[@]}" > "$tmp/falta-escritorio.log" 2>&1
grep -q 'otra compilación de la misma versión' "$tmp/falta-escritorio.log"
[[ ! -e "$HOME/.local/bin/omabot-desktop" ]]
mv -- "$tmp/apartado" "$HOME/.local/bin/omabot-desktop"
[[ $(installed_state) == "$state_before" ]]
phase ajustes-actualizacion
# Un ajuste ajeno, aunque acompañe al general, impide actualizar y se dice cuál es.
foreign_dropins=(
  "$SIM_UNIT.d/ajeno.conf"
  /etc/systemd/user/service.d/ajeno.conf
  /usr/lib/systemd/user/omabotd.service.d/ajeno.conf
  /usr/lib/systemd/user/service.d/carpeta/ajeno.conf
  /usr/lib/systemd/user/service.d/ajeno.txt
)
check_rejected_dropin() {
  grep -Fxq "systemd aplica a omaBOT un ajuste que el instalador no admite: $1" "$2" || { cat "$2"; exit 1; }
}
for foreign in "${foreign_dropins[@]}"; do
  printf '%s\n' "$general_dropin" "$foreign" > "$SIM_DROPINS"
  if "${other[@]}" --yes > "$tmp/ajuste-ajeno.log" 2>&1; then exit 1; fi
  check_rejected_dropin "$foreign" "$tmp/ajuste-ajeno.log"
  [[ $(installed_state) == "$state_before" ]]
done
# El que solo añade carpetas, que es la salida para un proyecto fuera de la personal, sí se admite.
# Con una línea más, un enlace o una lista vacía, no.
folders_dropin="$SIM_UNIT.d/override.conf"
mkdir -p -- "${folders_dropin%/*}"
printf '%s\n' "$folders_dropin" > "$SIM_DROPINS"
for bad in 'Environment=LD_PRELOAD=/x' 'ReadWritePaths=' 'ReadWritePaths=%h/x' 'ExecStart=/x' \
  'ReadWritePaths=/' 'ReadWritePaths=-/usr' 'ReadWritePaths="/etc/x"' 'ReadWritePaths=/mnt/../etc' \
  'ReadWritePaths=//etc' 'ReadWritePaths=/mnt/x /etc' \
  'ReadWritePaths=/mnt/x\0ExecStart=/x' 'ReadWritePaths="/mnt/x\rExecStart=/x"'; do
  # %b: el byte nulo y el retorno de carro, que pueden esconder otra directiva, no caben en $bad.
  printf '[Service]\nReadWritePaths=/mnt/datos\n%b\n' "$bad" > "$folders_dropin"
  if "${other[@]}" --yes > "$tmp/ajuste-carpetas.log" 2>&1; then exit 1; fi
  check_rejected_dropin "$folders_dropin" "$tmp/ajuste-carpetas.log"
  [[ $(installed_state) == "$state_before" ]]
done
printf '# mío\n\t# con tabulador\n[Service]\nReadWritePaths=-/mnt/datos\nReadWritePaths="-/mnt/mis datos"\n' > "$folders_dropin"
reject_install "${other[@]}" > "$tmp/ajuste-carpetas.log" 2>&1 || { cat "$tmp/ajuste-carpetas.log"; exit 1; }
[[ $(installed_state) == "$state_before" ]]
mv -- "$folders_dropin" "$tmp/carpetas.conf"
ln -s -- "$tmp/carpetas.conf" "$folders_dropin"
if "${other[@]}" --yes > "$tmp/ajuste-carpetas.log" 2>&1; then exit 1; fi
check_rejected_dropin "$folders_dropin" "$tmp/ajuste-carpetas.log"
rm -- "$folders_dropin"
phase unidad-editada
# Con cambios de la persona no se actualiza ni se toca, y se dice qué le falta.
echo 'Nice=5' >> "$SIM_UNIT"
edited=$(sha256sum "$SIM_UNIT")
printf '%s\n' "$general_dropin" > "$SIM_DROPINS"
if SIM_UNIT_LINE=NoNewPrivileges=yes "${other[@]}" --yes > "$tmp/unidad-editada.log" 2>&1; then exit 1; fi
grep -Fxq '  NoNewPrivileges=yes' "$tmp/unidad-editada.log"
grep -q 'no coincide con la original' "$tmp/unidad-editada.log"
[[ $(sha256sum "$SIM_UNIT") == "$edited" && $(cat "$SIM_STATE") == "$pid" ]]
# Tras la orden sugerida, el instalador ya ofrece actualizar.
bash -c "$(grep '^ln -T -- ' "$tmp/unidad-editada.log")"
rm -- "$SIM_UNIT.mia"
reject_install "${other[@]}" > "$tmp/unidad-repuesta.log" 2>&1 || { cat "$tmp/unidad-repuesta.log"; exit 1; }
[[ $(installed_state) == "$state_before" ]]
phase bloqueo-anulado
# El bloqueo figura en DropInPaths, pero un ajuste general lo anula: no se para ni se cambia nada.
resetting_dropin=/usr/lib/systemd/user/service.d/zz-sin-condiciones.conf
printf '%s\n' "$general_dropin" "$resetting_dropin" > "$SIM_DROPINS"
rm -f -- "$SIM_DROPINS.vistos"
if "${other[@]}" --yes > "$tmp/bloqueo-anulado.log" 2>&1; then exit 1; fi
grep -Fq "$resetting_dropin $SIM_UNIT.d/omabot-update-incomplete.conf" "$SIM_DROPINS.vistos"
grep -q 'No se pudo comprobar que el bloqueo temporal de arranque de omaBOT esté vigente' "$tmp/bloqueo-anulado.log"
grep -Fxq "  $resetting_dropin" "$tmp/bloqueo-anulado.log"
[[ $(installed_state) == "$state_before" && ! -e "$SIM_UNIT.d/omabot-update-incomplete.conf" ]]
remaining=("$HOME"/.local/bin/.omabot-install.*/)
[[ ! -e "${remaining[0]}" ]]
printf '%s\n' "$general_dropin" > "$SIM_DROPINS"
phase actualizacion
# Al aceptar se actualiza y, desde entonces, ese paquete sí está al día.
rm -f -- "$SIM_DROPINS.vistos"
"${other[@]}" --yes > "$tmp/otra-aceptada.log" 2>&1 || { cat "$tmp/otra-aceptada.log"; exit 1; }
# Durante la actualización convivieron el ajuste general y el bloqueo temporal.
grep -Fxq "$general_dropin $SIM_UNIT.d/omabot-update-incomplete.conf" "$SIM_DROPINS.vistos"
for name in omabot omabotd omabot-desktop; do
  cmp -- "${other[0]%/*}/$name" "$HOME/.local/bin/$name"
done
[[ $(cat "$SIM_STATE") != "$pid" && -e "$SIM_ENABLED" && $(sha256sum "$SIM_UNIT") == "$unit_before" ]]
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
"${other[@]}" > "$tmp/otra-al-dia.log" 2>&1 </dev/null
grep -q 'ya está al día' "$tmp/otra-al-dia.log"
"${installer[@]}" --yes > "$tmp/otra-vuelta.log" 2>&1
grep -q 'otra compilación de la misma versión' "$tmp/otra-vuelta.log"

systemctl --user stop omabotd.service
"${installer[@]}" --yes > "$tmp/parado.log" 2>&1
grep -q 'ya está al día' "$tmp/parado.log"
[[ ! -e "$SIM_STATE" ]]
"${installer[@]}" --uninstall --yes
[[ ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabot" ]]
[[ ! -e "$XDG_DATA_HOME/applications/omabot.desktop" ]]

phase ajustes-instalacion
# En una instalación nueva el ajuste ajeno se ve al cargar la unidad: se revierte y, después,
# se dice qué fichero lo impide. Se prueba solo y mezclado con el general, en los dos órdenes.
for foreign in "${foreign_dropins[@]}"; do
  for dropins in "$foreign" "$general_dropin"$'\n'"$foreign" "$foreign"$'\n'"$general_dropin"; do
    printf '%s\n' "$dropins" > "$SIM_DROPINS"
    if "${installer[@]}" --yes > "$tmp/ajuste-ajeno.log" 2>&1; then exit 1; fi
    check_rejected_dropin "$foreign" "$tmp/ajuste-ajeno.log"
    sed -n '/Se han revertido los cambios/,$p' "$tmp/ajuste-ajeno.log" | grep -Fq "$foreign"
    [[ ! -e "$SIM_UNIT" && ! -e "$SIM_STATE" && ! -e "$SIM_ENABLED" && ! -e "$HOME/.local/bin/omabot" ]]
    [[ $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
  done
done
rm -- "$SIM_DROPINS"

phase restos
# Simula los restos que sobreviven al retirar el perfil y su registro.
rm -rf -- "$data/desktop-install-v2"
install -D -- "$tmp/launcher" "$launcher"
install -D -- "$tmp/icon" "$icon"
rm -- "$SIM_STARTED"
for asset in launcher icon; do
  target=${!asset}
  printf 'archivo ajeno\n' > "$target"
  if "${installer[@]}" --yes > "$tmp/lanzador-ajeno.log" 2>&1; then exit 1; fi
  grep -Fq "$target ya existe" "$tmp/lanzador-ajeno.log"
  grep -Fq 'quita ese archivo' "$tmp/lanzador-ajeno.log"
  grep -Fxq 'archivo ajeno' "$target"
  [[ ! -e "$SIM_STARTED" && ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabot" ]]
  cp -- "$tmp/$asset" "$target"
done
launcher_inode=$(stat -c '%d:%i' "$launcher")
icon_inode=$(stat -c '%d:%i' "$icon")

phase unidad-fallida
# Systemd aún recuerda un fallo, aunque la unidad ya no existe.
touch "$SIM_FAILED"
chmod 755 "$data"
"${installer[@]}" --yes
[[ -f "$SIM_STATE" && -f "$SIM_ENABLED" && ! -e "$SIM_FAILED" ]]
[[ $(stat -c '%d:%i' "$launcher") == "$launcher_inode" && $(stat -c '%d:%i' "$icon") == "$icon_inode" ]]
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" && $(stat -c %a "$data") == 700 ]]
systemctl --user stop omabotd.service
"${installer[@]}" --uninstall --yes
[[ ! -e "$launcher" && ! -e "$icon" ]]

phase copia-previa
# Antes de migrar, el paquete verifica una copia o no arranca.
python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=50")' "$data/omabot.sqlite"
db_before=$(sha256sum "$data/omabot.sqlite")
if SIM_BACKUP_FAILURE=1 "${installer[@]}" --yes > "$tmp/copia-fallida.log" 2>&1; then exit 1; fi
grep -q 'No se pudo verificar o guardar la copia previa' "$tmp/copia-fallida.log"
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" && ! -e "$SIM_STATE" && ! -e "$SIM_UNIT" ]]
"${installer[@]}" --yes > "$tmp/copia.log" 2>&1
grep -q 'Copia verificada antes de migrar' "$tmp/copia.log"
copia=("$data".copia-reinstalacion-*/omabot.sqlite)
python3 - "${copia[0]}" <<'PY'
import sqlite3
import sys
with sqlite3.connect(sys.argv[1]) as db:
    assert db.execute("PRAGMA user_version").fetchone() == (50,)
    assert db.execute("SELECT value FROM preserved").fetchone() == ("sigue aquí",)
PY
systemctl --user stop omabotd.service
"${installer[@]}" --uninstall --yes

phase activacion
# Si falla la activación tras migrar, conserva la base migrada y explica cómo volver.
printf 'activar\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/migrada.log" 2>&1; then exit 1; fi
operation=("$HOME"/.local/bin/.omabot-install.*/)
migration_backup=$(sed -n 's/^Copia verificada antes de migrar: //p' "$tmp/migrada.log")
[[ -d "$migration_backup" && -e "$SIM_STATE" && ! -e "$SIM_ENABLED" ]]
grep -Fxq "copia_pre_migracion=$migration_backup esquema=50" "${operation[0]}recovery"
grep -Fq 'systemctl --user stop omabotd.service' "$tmp/migrada.log"
grep -Fq "recuperar --datos $data --socket $XDG_RUNTIME_DIR/omabot/omabotd.sock --copia $migration_backup" "$tmp/migrada.log"
grep -Fq 'programas compatibles con el esquema 50' "$tmp/migrada.log"
python3 - "$data/omabot.sqlite" "$migration_backup/omabot.sqlite" <<'PY'
import sqlite3
import sys
for path, version in zip(sys.argv[1:], (51, 50), strict=True):
    with sqlite3.connect(path) as db:
        assert db.execute("PRAGMA user_version").fetchone() == (version,)
        assert db.execute("SELECT value FROM preserved").fetchone() == ("sigue aquí",)
PY
systemctl --user stop omabotd.service
mv -- "${operation[0]%/}" "$HOME/.local/recuperacion-migracion"
rm -- "$SIM_FAILURE"
"${installer[@]}" --uninstall --yes

phase base-futura
# Una base más nueva se conserva sin arrancar ni publicar.
python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=52")' "$data/omabot.sqlite"
db_before=$(sha256sum "$data/omabot.sqlite")
if "${installer[@]}" --yes > "$tmp/base-futura.log" 2>&1; then exit 1; fi
grep -q 'La base es más nueva' "$tmp/base-futura.log"
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" && ! -e "$SIM_UNIT" && ! -e "$SIM_STATE" ]]
rm -rf -- "$data"
fi
[[ $part != instalacion ]] || exit 0

# Parte «recuperacion»: perfiles ajenos, cortes, reversiones y actualización entre versiones.
phase traspaso
# Otro daemon real intenta abrir el perfil entre el fin de la guarda y el arranque del servicio.
target_dir=${CARGO_TARGET_DIR:-"$repo/target"}
real_daemon=$(realpath -- "$target_dir/debug/omabotd")
[[ -x "$real_daemon" ]]
install_with_rival() {
  export SIM_RIVAL_DIR="$tmp/rival-$1"
  mkdir -m 700 "$SIM_RIVAL_DIR"
  SIM_RIVAL_DAEMON="$real_daemon" "${installer[@]}" --yes > "$SIM_RIVAL_DIR/instalador.log" 2>&1 || {
    cat "$SIM_RIVAL_DIR/instalador.log" "$SIM_RIVAL_DIR/log"
    exit 1
  }
  # Se retira por sí solo, sin llegar a pedir ningún cerrojo.
  [[ $(cat "$SIM_RIVAL_DIR/status") == 1 && ! -e "$SIM_RIVAL_DIR/rival.sock.lock" ]] &&
    grep -Fq 'el perfil está reservado para la instalación acreditada' "$SIM_RIVAL_DIR/log" || {
    cat "$SIM_RIVAL_DIR/log"
    exit 1
  }
  [[ -s "$SIM_STATE" && -e "$SIM_ENABLED" && ! -e "$data/.omabot-install-check" ]]
}
# Perfil nuevo: no puede crearlo ni abrir una base en él.
install_with_rival nuevo
[[ ! -s "$SIM_RIVAL_DIR/bases" ]]
systemctl --user stop omabotd.service
"${installer[@]}" --uninstall --yes
# Perfil conservado con un esquema anterior: no puede migrarlo.
python3 -c 'import sqlite3,sys; sqlite3.connect(sys.argv[1]).execute("PRAGMA user_version=50")' "$data/omabot.sqlite"
db_before=$(sha256sum "$data/omabot.sqlite")
install_with_rival conservado
[[ $(cat "$SIM_RIVAL_DIR/bases") == "$data/omabot.sqlite" ]]
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
systemctl --user stop omabotd.service
"${installer[@]}" --uninstall --yes
rm -rf -- "$data" "$data".copia-reinstalacion-*

phase reserva-interrumpida
# El servicio no llega a abrir el perfil reservado: retirar y reinstalar sigue funcionando.
printf 'sin-abrir\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/sin-abrir.log" 2>&1; then exit 1; fi
[[ -f "$data/.omabot-install-check" && ! -e "$data/omabot.sqlite" && ! -e "$SIM_STATE" ]]
[[ $(stat -c %a "$data") == 700 && $(stat -c %a "$data/.omabot-install-check") == 600 ]]
identity=$(cat "$data/.omabot-install-check")
rm -- "$SIM_FAILURE"
operation=("$HOME"/.local/bin/.omabot-install.*/)
mv -- "${operation[0]%/}" "$tmp/registro-sin-abrir"
"${installer[@]}" --uninstall --yes
"${installer[@]}" --yes
grep -Fxq "Environment=OMABOT_INSTALLATION_ID=$identity" "$SIM_UNIT"
[[ -s "$SIM_STATE" && ! -e "$data/.omabot-install-check" ]]
systemctl --user stop omabotd.service
"${installer[@]}" --uninstall --yes
rm -rf -- "$data"

phase perfil
# Una carpeta sin marca válida no se toca, incluso sin unidad.
mkdir -p "$XDG_DATA_HOME/omabot"
printf 'marca no válida\n' > "$data/.sim-installation"
chmod 755 "$data"
if "${installer[@]}" --yes > "$tmp/perfil.log" 2>&1; then exit 1; fi
grep -q 'Ya existe un perfil' "$tmp/perfil.log"
[[ $(stat -c %a "$data") == 755 && $(cat "$data/.sim-installation") == 'marca no válida' ]]
[[ ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabotd" ]]
rm -rf -- "$XDG_DATA_HOME/omabot"

phase desarrollo
# Una instancia de desarrollo en otro perfil impide la publicación.
mkdir "$SIM_EMPTY_PROC/4321"
printf 'omabotd\n' > "$SIM_EMPTY_PROC/4321/comm"
printf '4321 (omabotd) S\n' > "$SIM_EMPTY_PROC/4321/stat"
printf 'OMABOT_DATA_DIR=%s\0OMABOT_SOCKET=%s\0' "$tmp/dev-data" "$tmp/dev.sock" > "$SIM_EMPTY_PROC/4321/environ"
if "${installer[@]}" --yes > "$tmp/desarrollo.log" 2>&1; then exit 1; fi
grep -q 'Hay un omabotd' "$tmp/desarrollo.log"
[[ ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabotd" ]]
rm -rf -- "$SIM_EMPTY_PROC/4321" "$HOME"/.local/bin/.omabot-install.*/

phase plazo-previo
# Vence el plazo previo cuando la comprobación no llega a «listo».
if SIM_SHORT_GUARD=1 SIM_GUARD_TIMEOUT=1 "${installer[@]}" --yes > "$tmp/plazo.log" 2>&1; then exit 1; fi
grep -q 'Se agotó el plazo' "$tmp/plazo.log" || { cat "$tmp/plazo.log"; exit 1; }
[[ ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabotd" ]]
for suffix in .lock .mcp.lock; do flock -n "$XDG_RUNTIME_DIR/omabot/omabotd.sock$suffix" true; done
rm -rf -- "$HOME"/.local/bin/.omabot-install.*/

phase publicacion-reversion
# Publicación y reversión duran más que ese plazo después de «listo».
printf 'publicacion\n' > "$SIM_FAILURE"
if SIM_SHORT_GUARD=1 "${installer[@]}" --yes > "$tmp/publicacion.log" 2>&1; then exit 1; fi
grep -q 'publicación protegida' "$SIM_ROLLBACK"
grep -q 'reversión protegida' "$SIM_ROLLBACK"
[[ ! -e "$SIM_UNIT" && ! -e "$SIM_STATE" && ! -e "$HOME/.local/bin/omabotd" ]]
for suffix in .lock .mcp.lock; do flock -n "$XDG_RUNTIME_DIR/omabot/omabotd.sock$suffix" true; done

phase base-nueva
# Si aparece un perfil durante la publicación, no se intenta arrancar.
printf 'base-nueva\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/base-nueva.log" 2>&1; then exit 1; fi
grep -q 'Ya existe un perfil' "$tmp/base-nueva.log"
grep -q 'No arranques omaBOT manualmente' "$tmp/base-nueva.log"
operation=("$HOME"/.local/bin/.omabot-install.*/)
! grep -Fxq arranque_autorizado "${operation[0]}recovery" || exit 1
[[ ! -e "$SIM_STATE" && ! -e "$SIM_ENABLED" && -s "$XDG_DATA_HOME/omabot/omabot.sqlite" ]]
rm -rf -- "$HOME/.local" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME"

phase arranque
# Un fallo tras soltar los cerrojos conserva el perfil y la versión publicada.
printf 'arranque\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/arranque.log" 2>&1; then exit 1; fi
grep -q 'No se pudo completar la recuperación' "$tmp/arranque.log"
[[ ! -e "$SIM_ENABLED" && -e "$SIM_UNIT" && -x "$HOME/.local/bin/omabotd" ]]
[[ -s "$XDG_DATA_HOME/omabot/omabot.sqlite" ]]
operation=("$HOME"/.local/bin/.omabot-install.*/)
[[ -f "${operation[0]}recovery" ]]
rm -- "$SIM_FAILURE"
db_before=$(sha256sum "$XDG_DATA_HOME/omabot/omabot.sqlite")
resume_published "$HOME/.local/recuperacion-arranque"
[[ $(sha256sum "$XDG_DATA_HOME/omabot/omabot.sqlite") == "$db_before" ]]
systemctl --user stop omabotd.service
systemctl --user disable omabotd.service

phase corte-previo
# Un corte previo permite archivar el registro. Si ya hay unidad pero no
# autorización, se conserva todo y no se ofrece arrancar manualmente.
rm -rf -- "$HOME/.local" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME"
printf 'corte-previo\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/corte-previo.log" 2>&1; then exit 1; fi
operation=("$HOME"/.local/bin/.omabot-install.*/)
[[ -f "${operation[0]}recovery" && ! -e "$SIM_UNIT" && ! -e "$HOME/.local/bin/omabotd" ]]
mv -- "${operation[0]%/}" "$HOME/.local/recuperacion-previa"
printf 'corte\n' > "$SIM_FAILURE"
if "${installer[@]}" --yes > "$tmp/corte.log" 2>&1; then exit 1; fi
[[ ! -e "$SIM_ENABLED" && ! -e "$SIM_STATE" ]]
operation=("$HOME"/.local/bin/.omabot-install.*/)
[[ -f "${operation[0]}recovery" ]]
rm -- "$SIM_FAILURE"
! grep -Fxq arranque_autorizado "${operation[0]}recovery" || exit 1
[[ -e "$SIM_UNIT" && ! -e "$SIM_STATE" && ! -e "$SIM_ENABLED" ]]
mv -- "${operation[0]%/}" "$HOME/.local/recuperacion-publicada"
"${installer[@]}" --uninstall --yes
"${installer[@]}" --yes
[[ -e "$SIM_STATE" && -e "$SIM_ENABLED" ]]
[[ -f "$HOME/.local/recuperacion-previa/recovery" ]]

phase tres-versiones
# Actualizaciones con tres versiones, una base real y procesos aislados.
for spec in 1.1.0:51 1.2.0:52; do
  version=${spec%:*} schema=${spec#*:}
  mkdir "$tmp/bin-$version"
  cc -DVERSION="\"$version\"" -DSCHEMA="$schema" -o "$tmp/bin-$version/omabotd" "$tmp/daemon.c"
  # B conserva la salida antigua y C se compiló sin información de Git.
  reported=$version
  if [[ $version == 1.2.0 ]]; then reported+=' (revisión desconocida)'; fi
  sed "s/TEST_VERSION/$reported/" "$tmp/cli-template" > "$tmp/bin-$version/omabot"
  chmod 755 "$tmp/bin-$version/omabot"
  cp -- "$tmp/bin/omabot-desktop" "$tmp/bin-$version/"
  make_package "$tmp/paquete-$version" "$tmp/bin-$version"
done
b=("$tmp/paquete-1.1.0"/omabot-*/install.sh)
c=("$tmp/paquete-1.2.0"/omabot-*/install.sh)
python3 - "$data/omabot.sqlite" <<'PY'
import sqlite3
import sys
with sqlite3.connect(sys.argv[1]) as db:
    db.executescript("""
        PRAGMA user_version=51;
        CREATE TABLE bots (name);
        INSERT INTO bots VALUES ('equipo de prueba');
        CREATE TABLE messages (text);
        INSERT INTO messages VALUES ('conversación de prueba');
    """)
PY
db_before=$(sha256sum "$data/omabot.sqlite")
unit_before=$(sha256sum "$SIM_UNIT")
pid=$(cat "$SIM_STATE")
printf 'sin-inicio\n' > "$SIM_FAILURE"
if "${b[@]}" --yes > "$tmp/no-inicio.log" 2>&1; then exit 1; fi
grep -q 'No responde el inicio automático' "$tmp/no-inicio.log"
grep -q -- '--sin-servicio' "$tmp/no-inicio.log"
rm -- "$SIM_FAILURE"

# Cada estado activo permite cancelar sin publicar ni detener nada.
phase cancelacion
for state in listening working waiting_approval; do
  printf '%s\n' "$state" > "$SIM_BUSY"
  "${b[@]}" --yes > "$tmp/espera.log" 2>&1 &
  install_pid=$!
  for ((i = 0; i < 100; i++)); do
    if grep -q 'Hay bots trabajando' "$tmp/espera.log"; then break; fi
    kill -0 "$install_pid" || { cat "$tmp/espera.log"; exit 1; }
    sleep .1
  done
  grep -q 'Hay bots trabajando' "$tmp/espera.log"
  kill -TERM "$install_pid"
  status=0
  wait "$install_pid" || status=$?
  [[ $status == 143 && $(cat "$SIM_STATE") == "$pid" ]]
  [[ $("$HOME/.local/bin/omabot" --version) == "omabot 1.0.0 ($sha)" ]]
done
rm -- "$SIM_BUSY"

phase reversion
# Fallo antes de abrir la base: repone todos los programas y vuelve a arrancar A.
printf 'antes-de-migrar\n' > "$SIM_FAILURE"
if "${b[@]}" --yes > "$tmp/reversion.log" 2>&1; then exit 1; fi
grep -q 'La versión anterior de omaBOT vuelve a estar en marcha' "$tmp/reversion.log"
start_block="$SIM_UNIT.d/omabot-update-incomplete.conf"
[[ ! -e "$start_block" && -e "$SIM_ENABLED" ]]
[[ $(cat "$SIM_STATE") != "$pid" && $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
for name in omabot omabotd omabot-desktop; do
  cmp -- "${installer[0]%/*}/$name" "$HOME/.local/bin/$name"
done
rm -- "$SIM_FAILURE"

phase reversion-unidad
# Lo mismo con una unidad renovada, y también si se interrumpe al publicarla: vuelve el mismo
# fichero de antes, y no quedan copias.
unit_inode=$(stat -c '%d:%i' "$SIM_UNIT")
for failure in antes-de-migrar corte-unidad; do
  pid=$(cat "$SIM_STATE")
  printf '%s\n' "$failure" > "$SIM_FAILURE"
  if SIM_UNIT_LINE=PrivateTmp=yes "${b[@]}" --yes > "$tmp/$failure.log" 2>&1; then exit 1; fi
  grep -q 'La versión anterior de omaBOT vuelve a estar en marcha' "$tmp/$failure.log" || { cat "$tmp/$failure.log"; exit 1; }
  [[ $(stat -c '%d:%i' "$SIM_UNIT") == "$unit_inode" && $(sha256sum "$SIM_UNIT") == "$unit_before" ]]
  [[ $(cat "$SIM_STATE") != "$pid" && ! -e "$start_block" && -e "$SIM_ENABLED" ]]
  leftovers=("${SIM_UNIT%/*}"/.omabotd.service.*)
  [[ ! -e "${leftovers[0]}" ]]
done
grep -q 'Se ha renovado la configuración de arranque' "$tmp/antes-de-migrar.log"
rm -- "$SIM_FAILURE"

phase copia-atascada
# Si no se puede borrar la unidad nueva, el aviso nombra esa y no la anterior, que sí se borró.
printf 'nueva-atascada\n' > "$SIM_FAILURE"
if "${b[@]}" --yes > "$tmp/copia-atascada.log" 2>&1; then exit 1; fi
stuck=("${SIM_UNIT%/*}"/.omabotd.service.*.nueva)
[[ -d "${stuck[0]}" && ! -e "${stuck[0]%.nueva}.anterior" ]] || { cat "$tmp/copia-atascada.log"; exit 1; }
grep -Fxq "No se pudo borrar la copia de la configuración de arranque: ${stuck[0]}" "$tmp/copia-atascada.log" ||
  { cat "$tmp/copia-atascada.log"; exit 1; }
[[ $(sha256sum "$SIM_UNIT") == "$unit_before" ]]
rm -r -- "${stuck[0]}" "$SIM_FAILURE"

phase corte-actualizando
# Corte entre dos reemplazos. Se conserva el registro y no se arranca una mezcla.
printf 'corte-actualizando\n' > "$SIM_FAILURE"
if "${c[@]}" --yes > "$tmp/corte-actualizando.log" 2>&1; then exit 1; fi
operation=("$HOME"/.local/bin/.omabot-install.*/)
[[ -f "${operation[0]}recovery" && ! -e "$SIM_STATE" ]]
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
! grep -Fxq arranque_autorizado "${operation[0]}recovery" || exit 1
cmp -- "$HOME/.local/bin/omabotd" "${c[0]%/*}/omabotd"
cmp -- "$HOME/.local/bin/omabot" "${installer[0]%/*}/omabot"
if "${b[@]}" --yes > "$tmp/reintento-corte.log" 2>&1; then exit 1; fi
grep -q 'instalación interrumpida' "$tmp/reintento-corte.log"
[[ -e "$SIM_ENABLED" && -e "$start_block" ]]
rm -f -- "$SIM_STARTED"
systemctl --user login
[[ ! -e "$SIM_STARTED" && ! -e "$SIM_STATE" &&
   ! -e "$data/.omabot-install-check" && $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]
# Simula la recuperación guiada del corte sin tocar la base.
ln -f -- "${operation[0]}old-link-omabotd" "$HOME/.local/bin/omabotd"
mv -- "${operation[0]%/}" "$tmp/registro-corte"
rm -- "$SIM_FAILURE"
rm -- "$start_block"
systemctl --user daemon-reload
systemctl --user start omabotd.service

phase espera-bots
# Si terminan los bots, la espera continúa hasta completar B.
systemctl --user disable omabotd.service
printf 'listening\n' > "$SIM_BUSY"
SIM_UNIT_LINE=PrivateTmp=yes "${b[@]}" --yes > "$tmp/actualizada.log" 2>&1 &
install_pid=$!
for ((i = 0; i < 100; i++)); do
  if grep -q 'Hay bots trabajando' "$tmp/actualizada.log"; then break; fi
  kill -0 "$install_pid" || { cat "$tmp/actualizada.log"; exit 1; }
  sleep .1
done
grep -q 'Hay bots trabajando' "$tmp/actualizada.log"
rm -- "$SIM_BUSY"
wait "$install_pid" || { cat "$tmp/actualizada.log"; exit 1; }
grep -q '1.0.0 a 1.1.0' "$tmp/actualizada.log"
# La unidad intacta se renueva con la misma identidad, sin activar un arranque que no lo estaba.
[[ $(sha256sum "$SIM_UNIT") != "$unit_before" && ! -e "$SIM_ENABLED" && ! -e "$start_block" ]]
grep -Fxq 'PrivateTmp=yes' "$SIM_UNIT"
[[ $(grep -E '^(ExecStart|Environment)=' "$SIM_UNIT" | sha256sum) == "${unit_before%% *}  -" ]]
[[ ! -e "${leftovers[0]}" ]]
[[ $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]

phase sin-servicio
# Retirar solo el servicio deja los programas de B. Otra versión compatible
# puede sustituirlos, recuperar el arranque automático y conservar la base.
systemctl --user stop omabotd.service
"$HOME/.local/bin/omabot" uninstall
[[ ! -e "$SIM_UNIT" && -x "$HOME/.local/bin/omabot" && -e "$launcher" ]]
"${installer[@]}" --yes > "$tmp/sin-servicio-previo.log" 2>&1 ||
  { cat "$tmp/sin-servicio-previo.log"; exit 1; }
grep -q '1.1.0 a 1.0.0' "$tmp/sin-servicio-previo.log"
[[ -e "$SIM_STATE" && -e "$SIM_ENABLED" && $(sha256sum "$data/omabot.sqlite") == "$db_before" ]]

phase tras-migrar
# Con el perfil ya migrado no se vuelve a arrancar A.
printf 'tras-migrar\n' > "$SIM_FAILURE"
if "${c[@]}" --yes > "$tmp/tras-migrar.log" 2>&1; then exit 1; fi
grep -q 'El esquema de la base cambió' "$tmp/tras-migrar.log"
grep -q 'Copia previa verificada' "$tmp/tras-migrar.log"
operation=("$HOME"/.local/bin/.omabot-install.*/)
grep -Fq "Registro y programas anteriores: ${operation[0]%/}" "$tmp/tras-migrar.log"
[[ -f "${operation[0]}old-omabot" && -f "${operation[0]}old-omabotd" ]]
[[ ! -e "$SIM_STATE" && $("$HOME/.local/bin/omabot" --version) == 'omabot 1.2.0 (revisión desconocida)' ]]
migration_backup=$(sed -n 's/^Copia verificada antes de migrar: //p' "$tmp/tras-migrar.log")
grep -Fxq "Copia previa verificada (esquema 51): $migration_backup" "$tmp/tras-migrar.log"
grep -Fxq '  systemctl --user stop omabotd.service' "$tmp/tras-migrar.log"
printf -v restore_cmd '  python3 %q recuperar --datos %q --socket %q --copia %q' \
  "${c[0]%/*}/scripts/base-datos.py" "$data" "$XDG_RUNTIME_DIR/omabot/omabotd.sock" "$migration_backup"
grep -Fxq "$restore_cmd" "$tmp/tras-migrar.log"
grep -Fq 'programas compatibles con el esquema 51' "$tmp/tras-migrar.log"
python3 - "$data/omabot.sqlite" "$migration_backup/omabot.sqlite" <<'PY'
import sqlite3
import sys
for path, schema in zip(sys.argv[1:], (52, 51), strict=True):
    with sqlite3.connect(path) as db:
        assert db.execute("PRAGMA user_version").fetchone() == (schema,)
        assert db.execute("SELECT name FROM bots").fetchone() == ("equipo de prueba",)
        assert db.execute("SELECT text FROM messages").fetchone() == ("conversación de prueba",)
PY
rm -- "$SIM_FAILURE"
mv -- "${operation[0]%/}" "$tmp/registro-tras-migrar"
rm -- "$start_block"
systemctl --user daemon-reload
systemctl --user start omabotd.service
phase incompatibilidad
if "${b[@]}" --yes > "$tmp/incompatible.log" 2>&1; then exit 1; fi
grep -q 'La base es más nueva' "$tmp/incompatible.log"
[[ -e "$SIM_STATE" && $("$HOME/.local/bin/omabot" --version) == 'omabot 1.2.0 (revisión desconocida)' ]]

phase fallo-real-tras-migrar
# Simula un fallo de arranque matando el daemon real justo después de abrir el socket.
# Si el sandbox impide bind(2), se verifica el fallo de socket tras confirmar la migración.
real_data="$tmp/real-data"
real_socket="$tmp/real.sock"
mkdir -m 700 -- "$real_data"
read -r real_identity previous_schema latest_schema < <(python3 - "$real_data" "$repo" <<'PY'
import os
from pathlib import Path
import sqlite3
import sys
import uuid

data = Path(sys.argv[1])
repo = Path(sys.argv[2])
migrations = sorted((repo / "crates/omabot-store/migrations").glob("*.sql"))
assert len(migrations) >= 2
previous_schema = int(migrations[-2].name.split("_", 1)[0])
latest_schema = int(migrations[-1].name.split("_", 1)[0])
identity = uuid.uuid4().hex
metadata = data.stat()
(data / ".omabot-owner").write_text(
    f"format=omabot-data-dir\nversion=1\nid={identity}\n"
    f"directory={metadata.st_dev}:{metadata.st_ino}\n",
    encoding="ascii",
)
os.chmod(data / ".omabot-owner", 0o600)
db = sqlite3.connect(data / "omabot.sqlite")
db.create_function("omabot_index_text", 1, lambda value: value, deterministic=True)
for migration in migrations[:-1]:
    db.executescript(migration.read_text(encoding="utf-8"))
    db.execute(f"PRAGMA user_version={int(migration.name.split('_', 1)[0])}")
db.execute(
    "INSERT INTO channels (id, name, created_at_ms) VALUES ('00000000-0000-4000-8000-000000000001', 'Prueba', 1)"
)
db.execute(
    "INSERT INTO messages (id, channel_id, author_kind, text, created_at_ms) "
    "VALUES ('00000000-0000-4000-8000-000000000002', '00000000-0000-4000-8000-000000000001', 'human', 'conservar', 1)"
)
db.commit()
db.close()
print(identity, previous_schema, latest_schema)
PY
)
# Si no se puede crear la copia automática, el daemon real no debe migrar la base.
failure_data="$tmp/real-data-sin-copia"
mkdir -m 700 -- "$failure_data"
cp -- "$real_data/omabot.sqlite" "$failure_data/omabot.sqlite"
printf 'ocupado\n' > "$failure_data/backups"
if timeout --kill-after=2s 30s env \
  OMABOT_DATA_DIR="$failure_data" OMABOT_SOCKET="$tmp/sin-copia.sock" \
  OMABOT_ENGINE=fake OMABOT_LOG_SINK=stderr OMABOT_SECRETS=memory RUST_LOG=info \
  XDG_CONFIG_HOME="$tmp/real-config" XDG_RUNTIME_DIR="$tmp/real-run" \
  XDG_STATE_HOME="$tmp/real-state" "$real_daemon" >"$tmp/sin-copia.log" 2>&1; then
  echo 'El daemon arrancó pese al fallo de la copia previa' >&2
  exit 1
else
  result=$?
  [[ $result != 124 && $result != 137 ]] || { cat "$tmp/sin-copia.log"; exit 1; }
fi
grep -qi 'copia previa' "$tmp/sin-copia.log"
python3 - "$failure_data/omabot.sqlite" "$previous_schema" <<'PY'
import sqlite3
import sys
from pathlib import Path

with sqlite3.connect(Path(sys.argv[1]).as_uri() + '?mode=ro', uri=True) as db:
    assert db.execute('PRAGMA user_version').fetchone() == (int(sys.argv[2]),)
    assert db.execute("SELECT text FROM messages WHERE id='00000000-0000-4000-8000-000000000002'").fetchone() == ('conservar',)
PY
coproc REAL_GUARD {
  python3 -B "$repo/packaging/systemd/restore-install-backup.py" \
    proteger "$real_data" "$real_socket" "$real_daemon" "$real_identity" "" \
    2>"$tmp/fallo-real-tras-migrar.log"
}
read -r guard_state guard_identity <&"${REAL_GUARD[0]}"
[[ "$guard_state" == listo && "$guard_identity" == "$real_identity" ]]
IFS= read -r -d '' migration_backup <&"${REAL_GUARD[0]}"
IFS= read -r -d '' backup_schema <&"${REAL_GUARD[0]}"
[[ -n "$migration_backup" && "$backup_schema" == "$previous_schema" ]]
[[ "$migration_backup" == "$real_data".copia-reinstalacion-* && -f "$migration_backup/manifiesto.json" ]]
grep -Fxq "Copia verificada antes de migrar: $migration_backup" "$tmp/fallo-real-tras-migrar.log"
printf 'arrancar %s\n' "$real_identity" >&"${REAL_GUARD[1]}"
wait "$REAL_GUARD_PID"
(
  cd -- "$tmp"
  OMABOT_DATA_DIR="$real_data" OMABOT_SOCKET="$real_socket" \
    OMABOT_ENGINE=fake OMABOT_LOG_SINK=stderr OMABOT_SECRETS=memory RUST_LOG=info \
    OMABOT_INSTALLATION_ID="$real_identity" \
    XDG_CONFIG_HOME="$tmp/real-config" XDG_RUNTIME_DIR="$tmp/real-run" \
    XDG_STATE_HOME="$tmp/real-state" "$real_daemon"
) >"$tmp/daemon-real.log" 2>&1 &
real_pid=$!
for ((i = 0; i < 100; i++)); do
  [[ -S "$real_socket" ]] && break
  kill -0 "$real_pid" 2>/dev/null || break
  sleep .1
done
if [[ -S "$real_socket" ]] && kill -0 "$real_pid" 2>/dev/null; then
  kill -KILL "$real_pid"
  wait "$real_pid" 2>/dev/null || true
else
  wait "$real_pid" 2>/dev/null || true
  grep -Fq 'No se pudo preparar el socket local' "$tmp/daemon-real.log"
fi
grep -Fq 'base de datos lista' "$tmp/daemon-real.log" || {
  cat "$tmp/daemon-real.log"
  exit 1
}
python3 - "$real_data/omabot.sqlite" "$migration_backup/omabot.sqlite" \
  "$real_data/backups/pre-migracion-$previous_schema.db" \
  "$latest_schema" "$previous_schema" <<'PY'
import sqlite3
import sys
from pathlib import Path

latest, previous = map(int, sys.argv[4:])
for path, schema in zip(sys.argv[1:4], (latest, previous, previous), strict=True):
    with sqlite3.connect(Path(path).as_uri() + "?mode=ro", uri=True) as db:
        assert db.execute("PRAGMA user_version").fetchone() == (schema,)
        assert db.execute("SELECT text FROM messages WHERE id='00000000-0000-4000-8000-000000000002'").fetchone() == ("conservar",)
PY
rm -f -- "$real_socket" "$real_socket.mcp"
python3 - "$repo/scripts/base-datos.py" "$real_data" "$real_socket" \
  "$migration_backup" "$tmp/recuperacion-real.log" "$real_daemon" <<'PY'
import errno
import os
import pty
import select
import signal
import subprocess
import sys

pid, terminal = pty.fork()
if pid == 0:
    os.execv(
        sys.executable,
        [sys.executable, "-B", sys.argv[1], "recuperar", "--datos", sys.argv[2],
         "--socket", sys.argv[3], "--copia", sys.argv[4]],
    )
try:
    with open(sys.argv[5], "wb") as output:
        plan = bytearray()
        confirmed = False
        while True:
            if not select.select([terminal], [], [], 20)[0]:
                raise TimeoutError("La recuperación dejó de responder")
            try:
                chunk = os.read(terminal, 4096)
            except OSError as error:
                if error.errno == errno.EIO:
                    break
                raise
            if not chunk:
                break
            output.write(chunk)
            if confirmed:
                continue
            plan.extend(chunk)
            if "Escribe sí para continuar: ".encode() not in plan:
                continue
            # Mientras se lee el plan, ni un segundo socket permite abrir la misma base.
            root = os.path.dirname(sys.argv[2])
            env = dict(os.environ, OMABOT_ENGINE="fake", OMABOT_SECRETS="memory",
                       OMABOT_LOG_SINK="stderr", OMABOT_DATA_DIR=sys.argv[2],
                       OMABOT_SOCKET=root + "/rival.sock", XDG_CONFIG_HOME=root + "/rival-config",
                       XDG_RUNTIME_DIR=root + "/rival-run", XDG_STATE_HOME=root + "/rival-state")
            env.pop("OMABOT_INSTALLATION_ID", None)
            rival = subprocess.run([sys.argv[6]], cwd=root, env=env, input=b"",
                                   capture_output=True, timeout=10)
            assert rival.returncode == 1, rival.stderr
            assert "otro proceso está usando el perfil".encode() in rival.stderr, rival.stderr
            assert not os.path.exists(env["OMABOT_SOCKET"])
            os.write(terminal, "sí\n".encode())
            confirmed = True
except BaseException:
    os.kill(pid, signal.SIGKILL)
    raise
finally:
    os.close(terminal)
    _, status = os.waitpid(pid, 0)
if status != 0 or not confirmed:
    raise SystemExit(open(sys.argv[5], encoding="utf-8").read())
PY
grep -Fq "Se pondrá: versión $previous_schema" "$tmp/recuperacion-real.log"
grep -Fq 'Base recuperada correctamente.' "$tmp/recuperacion-real.log"
python3 - "$real_data/omabot.sqlite" "$previous_schema" <<'PY'
import sqlite3
import sys

with sqlite3.connect(sys.argv[1]) as db:
    assert db.execute("PRAGMA user_version").fetchone() == (int(sys.argv[2]),)
    assert db.execute("SELECT text FROM messages WHERE id='00000000-0000-4000-8000-000000000002'").fetchone() == ("conservar",)
PY
