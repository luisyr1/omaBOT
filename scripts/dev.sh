#!/usr/bin/env bash
# Bucle de desarrollo de la app de escritorio de omaBOT.
#
#   scripts/dev.sh [start]   arranca omabotd (si hace falta) y `tauri dev`, en segundo plano
#   scripts/dev.sh stop      para los dos
#   scripts/dev.sh restart   stop + start
#   scripts/dev.sh status    qué está en marcha y dónde
#   scripts/dev.sh env       imprime las variables para usar la CLI contra el daemon de dev
#                            (eval "$(scripts/dev.sh env)"; omabot say "hola")
#
# Todo vive en ./data/dev (ignorado por git): base de datos, socket, pids y logs. Nunca toca
# una instalación real de omabotd.
#
# Variables:
#   OMABOT_ENGINE         motor del daemon de dev (por defecto: claude)
#   OMABOT_DEV_WORKSPACE  workspace de Hyprland al que mover la ventana (por defecto: el de la
#                         ventana con clase herdr-app; si no hay, se deja donde aparezca)
#   OMABOT_DEV_ANCHOR     clase de la ventana que marca el workspace (por defecto: herdr-app)
#   OMABOT_DEV_WAIT       segundos máximos esperando a la ventana (por defecto: 900)
#   OMABOT_CHECK_WHERE    dónde se comprueba lo de los bots: ci (por defecto aquí) o local
#   OMABOT_TURN_CPU_WEIGHT peso de cada turno dentro del slice de bots (por defecto aquí: 10)
#   OMABOT_BOTS_CPU_WEIGHT peso del conjunto frente a otros procesos (por defecto: 10)
#   OMABOT_BOTS_CPU_PERCENT tope opcional sobre el total de CPU disponible (1 a 100)
#   OMABOT_MAX_DEV_BOTS   programadores trabajando a la vez (por defecto aquí: 5; los controles van en la CI)
#   OMABOT_PLAN_AUTO_CONFIRM repositorios donde los bots crean issues sin preguntar (propietario/nombre,…)
#   OMABOT_VITE_PORT      puerto de Vite (por defecto: 1420; debe coincidir con devUrl)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEV="$ROOT/data/dev"
LOGS="$DEV/logs"
RUN="$DEV/run"
APP="$ROOT/apps/desktop"

# Ajustes propios de esta copia (no se versiona): líneas `export OMABOT_…=…`.
# shellcheck source=/dev/null
[[ ! -f "$DEV/env.sh" ]] || source "$DEV/env.sh"

export OMABOT_DATA_DIR="$DEV/state"
export OMABOT_SOCKET="$RUN/omabotd.sock"
export OMABOT_ENGINE="${OMABOT_ENGINE:-claude}"
export RUST_LOG="${RUST_LOG:-info}"
export OMABOT_CHECK_WHERE="${OMABOT_CHECK_WHERE:-ci}"
export OMABOT_TURN_CPU_WEIGHT="${OMABOT_TURN_CPU_WEIGHT:-10}"
export OMABOT_MAX_DEV_BOTS="${OMABOT_MAX_DEV_BOTS:-5}"

DAEMON_PID="$RUN/omabotd.pid"
TAURI_PID="$RUN/tauri.pid"
PLACER_PID="$RUN/placer.pid"
WINDOW_CLASS="omabot"
ANCHOR="${OMABOT_DEV_ANCHOR:-herdr-app}"
WAIT="${OMABOT_DEV_WAIT:-900}"
VITE_PORT="${OMABOT_VITE_PORT:-1420}"

say() { printf '\033[1;34m[dev]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[dev]\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m[dev]\033[0m %s\n' "$*" >&2; exit 1; }

alive() { [[ -f "$1" ]] && kill -0 "$(cat "$1")" 2>/dev/null; }

on_hyprland() { [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null && command -v jq >/dev/null; }

omabot_cli() { "$ROOT/target/debug/omabot" "$@"; }

daemon_up() { [[ -S "$OMABOT_SOCKET" ]] && omabot_cli status >/dev/null 2>&1; }

start_daemon() {
  mkdir -p "$LOGS" "$RUN" "$OMABOT_DATA_DIR"
  say "compilando omabotd y omabot…"
  (cd "$ROOT" && cargo build -q -p omabotd -p omabot-cli)
  if daemon_up; then
    say "omabotd ya estaba en marcha ($OMABOT_SOCKET)"
    return
  fi
  say "arrancando omabotd (motor $OMABOT_ENGINE) → logs/omabotd.log"
  setsid nohup "$ROOT/target/debug/omabotd" >>"$LOGS/omabotd.log" 2>&1 </dev/null &
  echo $! >"$DAEMON_PID"
  for _ in $(seq 50); do
    daemon_up && { say "omabotd listo"; return; }
    alive "$DAEMON_PID" || die "omabotd ha muerto al arrancar; mira $LOGS/omabotd.log"
    sleep 0.1
  done
  die "omabotd no responde; mira $LOGS/omabotd.log"
}

start_app() {
  if alive "$TAURI_PID"; then
    say "tauri dev ya estaba en marcha (pid $(cat "$TAURI_PID"))"
    return
  fi
  if ss -ltnH "sport = :$VITE_PORT" 2>/dev/null | grep -q .; then
    die "el puerto $VITE_PORT ya está ocupado por otro proceso (OMABOT_VITE_PORT para cambiarlo)"
  fi
  # También al cambiar el lockfile: si falta un paquete nuevo, la app se abre con un error.
  local lock="$APP/package-lock.json" seen="$APP/node_modules/.omabot-lock"
  if ! cmp -s "$lock" "$seen"; then
    say "instalando dependencias de la app…"
    (cd "$APP" && npm ci --no-fund --no-audit >>"$LOGS/npm-install.log" 2>&1) \
      || die "no se pudieron instalar; mira $LOGS/npm-install.log"
    cp "$lock" "$seen"
  fi
  local conf=()
  if [[ "$VITE_PORT" != 1420 ]]; then
    conf=(--config "{\"build\":{\"devUrl\":\"http://127.0.0.1:$VITE_PORT\"}}")
  fi
  say "arrancando tauri dev (Vite HMR + recompilación de Rust) → logs/tauri.log"
  # Sin subshell: $! tiene que ser el pid de setsid (líder del grupo) para poder parar el grupo.
  OMABOT_VITE_PORT="$VITE_PORT" setsid nohup env -C "$APP" npm run tauri dev -- "${conf[@]}" \
    >>"$LOGS/tauri.log" 2>&1 </dev/null &
  echo $! >"$TAURI_PID"
}

target_workspace() {
  if [[ -n "${OMABOT_DEV_WORKSPACE:-}" ]]; then
    echo "$OMABOT_DEV_WORKSPACE"
    return
  fi
  hyprctl clients -j 2>/dev/null | jq -r --arg c "$ANCHOR" '[.[] | select(.class == $c)][0].workspace.id // empty' || true
}

# "<dirección> <workspace>" de cada ventana con la clase de la app.
app_windows() {
  hyprctl clients -j 2>/dev/null | jq -r --arg c "$WINDOW_CLASS" '.[] | select(.class == $c) | "\(.address) \(.workspace.id) \(.pid)"' || true
}

window_workspace() { app_windows | head -n1 | cut -d' ' -f2; }

# Mueve una ventana sin seguirla. Hyprland ≥ 0.5x usa dispatchers en Lua; si no, la sintaxis clásica.
move_window() {
  local addr="$1" ws="$2"
  hyprctl dispatch "hl.dsp.window.move({ workspace = \"$ws\", follow = false, window = \"address:$addr\" })" 2>/dev/null | grep -q '^ok' && return 0
  hyprctl dispatch movetoworkspacesilent "$ws,address:$addr" 2>/dev/null | grep -q '^ok'
}

# Proceso de fondo: cada ventana nueva de la app (al arrancar y en cada recompilación de Rust,
# que relanza la app) se manda una vez al workspace objetivo. Si luego la mueves tú, se respeta.
placer_loop() {
  local seen=" "
  while alive "$TAURI_PID"; do
    while read -r addr ws pid; do
      # La dirección se puede reutilizar al relanzar la app: la clave incluye el pid.
      [[ -z "$addr" || "$seen" == *" $addr/$pid "* ]] && continue
      seen+="$addr/$pid "
      local target
      target="$(target_workspace)"
      if [[ -n "$target" && "$ws" != "$target" ]]; then
        move_window "$addr" "$target" && echo "$(date +%T) ventana $addr: workspace $ws → $target"
      else
        echo "$(date +%T) ventana $addr en el workspace $ws"
      fi
    done < <(app_windows)
    sleep 0.2
  done
}

start_placer() {
  if ! on_hyprland; then
    say "no es Hyprland (o falta hyprctl/jq): la ventana se queda donde la ponga el compositor"
    return 1
  fi
  alive "$PLACER_PID" && return 0
  setsid nohup "$ROOT/scripts/dev.sh" _placer >>"$LOGS/placer.log" 2>&1 </dev/null &
  echo $! >"$PLACER_PID"
}

wait_window() {
  local ws
  ws="$(target_workspace)"
  [[ -z "$ws" ]] && say "no hay ventana '$ANCHOR' ni OMABOT_DEV_WORKSPACE: la ventana se quedará donde aparezca"
  say "esperando la ventana de clase '$WINDOW_CLASS' (la primera compilación tarda; máx. ${WAIT}s)…"
  local waited=0
  while :; do
    local cur
    cur="$(window_workspace)"
    if [[ -n "$cur" && ( -z "$ws" || "$cur" == "$ws" ) ]]; then
      say "ventana '$WINDOW_CLASS' en el workspace $cur"
      return 0
    fi
    alive "$TAURI_PID" || die "tauri dev ha terminado; mira $LOGS/tauri.log"
    if ((waited >= WAIT * 5)); then
      die "la ventana no apareció en ${WAIT}s; mira $LOGS/tauri.log"
    fi
    sleep 0.2
    waited=$((waited + 1))
  done
}

stop_pidfile() {
  local file="$1" name="$2"
  if ! alive "$file"; then
    rm -f "$file"
    say "$name no estaba en marcha"
    return
  fi
  local pid
  pid="$(cat "$file")"
  # setsid deja al proceso como líder de su grupo: se para el grupo entero (npm, vite, cargo, app).
  kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq 50); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "$pid" 2>/dev/null; then
    warn "$name no se para; SIGKILL"
    kill -KILL -- "-$pid" 2>/dev/null || true
  fi
  rm -f "$file"
  say "$name parado"
}

cmd_start() {
  start_daemon
  start_app
  if start_placer; then wait_window; fi
  say "listo. Edita apps/desktop/src (HMR) o src-tauri (recompila solo). 'scripts/dev.sh status' / 'stop'."
}

cmd_stop() {
  stop_pidfile "$PLACER_PID" "colocador de ventana"
  stop_pidfile "$TAURI_PID" "tauri dev"
  stop_pidfile "$DAEMON_PID" "omabotd"
}

cmd_status() {
  if daemon_up; then
    say "omabotd: en marcha (pid $(cat "$DAEMON_PID" 2>/dev/null || echo '?'), $OMABOT_SOCKET)"
    omabot_cli status | sed 's/^/        /'
  else
    say "omabotd: parado"
  fi
  if alive "$TAURI_PID"; then
    say "tauri dev: en marcha (pid $(cat "$TAURI_PID"))"
  else
    say "tauri dev: parado"
  fi
  if on_hyprland; then
    local ws
    ws="$(window_workspace)"
    if [[ -n "$ws" ]]; then
      say "ventana '$WINDOW_CLASS': workspace $ws (objetivo: $(target_workspace || true))"
    else
      say "ventana '$WINDOW_CLASS': no hay"
    fi
  fi
  say "logs: $LOGS"
}

cmd_env() {
  printf 'export OMABOT_DATA_DIR=%q OMABOT_SOCKET=%q PATH=%q\n' \
    "$OMABOT_DATA_DIR" "$OMABOT_SOCKET" "$ROOT/target/debug:$PATH"
}

case "${1:-start}" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  restart) cmd_stop; cmd_start ;;
  status) cmd_status ;;
  env) cmd_env ;;
  _placer) placer_loop ;;
  *) die "uso: scripts/dev.sh [start|stop|restart|status|env]" ;;
esac
