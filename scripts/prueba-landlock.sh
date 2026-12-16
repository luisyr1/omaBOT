#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export LC_ALL=C
unset DBUS_SESSION_BUS_ADDRESS SYSTEMD_BUS_ADDRESS DBUS_SYSTEM_BUS_ADDRESS
unset RUST_BACKTRACE RUST_LIB_BACKTRACE
export XDG_RUNTIME_DIR="/run/user/$(id -u)"

ids=(socket motor descendientes normal forzada conserva grupo limpieza discos)
labels=("Socket de herramientas" "Escritura del motor" "Escritura del hijo y del nieto"
    "Salida normal" "Parada forzada" "Temporal sin confirmación" "Grupo sin scope"
    "Limpieza de la prueba" "Sistemas de ficheros distintos")

report() {
    local records=$1 fallback=$2 runner_status=${3:-0} i id line status detail index
    local good=0 bad=0 unknown=0 required_bad=0 required_unknown=0
    local -A states=() details=() seen=()
    while IFS= read -r line; do
        id=${line%%|*}
        for index in "${ids[@]}"; do
            [[ $index == "$id" ]] || continue
            if [[ ${seen[$id]:-} ]] ||
                [[ ! $line =~ ^[a-z]+\|(bien|mal|no-comprobado)\|([^\|]+)$ ]]; then
                states[$id]=no-comprobado
                details[$id]='registro repetido o ilegible'
            else
                states[$id]=${BASH_REMATCH[1]}
                details[$id]=${BASH_REMATCH[2]}
            fi
            seen[$id]=1
            break
        done
    done <<< "$records"
    for i in "${!ids[@]}"; do
        id=${ids[$i]}
        status=${states[$id]:-no-comprobado}
        detail=${details[$id]:-$fallback}
        case "$status" in
            bien) good=$((good + 1)) ;;
            mal)
                bad=$((bad + 1))
                if [[ $id != discos ]]; then required_bad=1; fi ;;
            *)
                status='no comprobado'
                unknown=$((unknown + 1))
                if [[ $id != discos ]]; then required_unknown=1; fi ;;
        esac
        printf '%s — %s — %s\n' "${labels[$i]}" "$status" "$detail"
    done
    printf 'Resumen — %d bien, %d mal, %d no comprobado\n' "$good" "$bad" "$unknown"
    if (( runner_status != 0 )); then
        printf 'Aviso Landlock — el ejecutable no terminó normalmente (código %d).\n' "$runner_status"
        required_unknown=1
    fi
    if (( required_bad )); then return 1; fi
    if (( required_unknown )); then return 2; fi
    return 0
}

not_run() {
    report '' "$1" || exit "$?"
}

cargo_private() {
    local dir=$1 verb=$2
    shift 2
    phase_command=(env "CARGO_TARGET_DIR=$dir/target" "CARGO_BUILD_TARGET_DIR=$dir/target"
        "CARGO_BUILD_BUILD_DIR=$dir/build" "${cargo_command[@]}" "$verb"
        --target-dir "$dir/target" --config "build.build-dir='$dir/build'" "$@")
}

wait_phase() {
    local limit=$1 start now uptime elapsed deadline
    phase_wait_expired=
    if ! read -r uptime _ </proc/uptime || [[ ! $uptime =~ ^[0-9]+\.[0-9]+$ ]]; then
        phase_wait_expired=1
        return
    fi
    start=${uptime%%.*}
    deadline=$((start + limit))
    if [[ -n ${phase_until:-} ]] && (( phase_until < deadline )); then
        deadline=$phase_until
    fi
    phase_until=$deadline
    while :; do
        # Actualiza la tabla del propio Bash, incluidos los trabajos parados.
        # Tras desaparecer de la tabla, wait solo recupera el estado guardado.
        jobs >/dev/null
        [[ $'\n'$(jobs -p)$'\n' == *$'\n'"$phase_pid"$'\n'* ]] || break
        if ! read -r uptime _ </proc/uptime || [[ ! $uptime =~ ^[0-9]+\.[0-9]+$ ]]; then
            phase_wait_expired=1
            return
        fi
        now=${uptime%%.*}
        elapsed=$((now - start))
        if (( now >= deadline )); then
            phase_wait_expired=1
            return
        fi
        if [[ $phase != runner ]] && (( elapsed >= next_progress )); then
            printf 'Cargo sigue en marcha (%d s en esta espera)…\n' "$elapsed"
            next_progress=$((elapsed + 15))
        fi
        # wait es interrumpible aunque la señal llegue solo a Bash.
        sleep 1 &
        wait "$!" || true
    done
    # Un SIGKILL del supervisor invalida incluso un registro ya escrito.
    if wait "$phase_pid" 2>/dev/null && [[ -f $scratch/$phase.status ]]; then
        phase_status=$(<"$scratch/$phase.status")
        if [[ $phase_status =~ ^(0|[1-9][0-9]{0,2})$ ]] && (( phase_status <= 255 )); then
            phase_confirmed=1
        fi
    fi
    phase_pid=
}

if [[ ${1:-} == --self-test ]]; then
    expect_status() {
        local expected=$1 actual=0
        report "$2" 'registro ausente' "${3:-0}" >/dev/null || actual=$?
        [[ $expected == "$actual" ]]
    }
    all=$(printf '%s|bien|simulado\n' "${ids[@]:0:8}")
    expect_status 2 ''
    expect_status 2 "${all#*$'\n'}"
    expect_status 1 'motor|mal|simulado'
    expect_status 0 "$all"$'\ndiscos|mal|opcional'
    expect_status 2 "$all" 101
    expect_status 2 "$all" 137
    expect_status 2 "$all" 124
    expect_status 1 'motor|mal|simulado' 137
    expect_status 2 "$all"$'\nmotor|bien|duplicado'
    expect_status 2 "$all"$'\nmotor|ilegible'
    cargo_command=(simulado)
    CARGO_TARGET_DIR=/tmp/otro CARGO_BUILD_TARGET_DIR=/tmp/otro CARGO_BUILD_BUILD_DIR=/tmp/otro \
        cargo_private /tmp/prueba build
    [[ ${phase_command[*]} == "env CARGO_TARGET_DIR=/tmp/prueba/target CARGO_BUILD_TARGET_DIR=/tmp/prueba/target CARGO_BUILD_BUILD_DIR=/tmp/prueba/build simulado build --target-dir /tmp/prueba/target --config build.build-dir='/tmp/prueba/build'" ]]
    (
        scratch=$(mktemp -d /tmp/omabottest-ack.XXXXXXXX)
        phase=runner
        phase_confirmed=
        trap 'rm -- "$scratch/$phase.status"; rmdir -- "$scratch"' EXIT
        (printf '0\n' >"$scratch/$phase.status"; exit 137) &
        phase_pid=$!
        next_progress=15
        wait_phase 3
        [[ -z $phase_confirmed ]]
    )
    python3 scripts/prueba-landlock-supervisor.py --self-test
    printf 'Estados simulados en verde.\n'
    exit 0
fi

if [[ $(uname -s) != Linux || $(id -u) == 0 ]]; then
    not_run 'se necesita Linux y una sesión de usuario sin sudo'
fi

artifact() {
    python3 -c '
import json, sys
for line in sys.stdin:
    event = json.loads(line)
    if event.get("reason") == "compiler-artifact" and event.get("executable"):
        if event["target"]["name"] == sys.argv[1] and event["profile"]["test"] == (sys.argv[2] == "test"):
            print(event["executable"])
' "$1" "$2"
}

printf '%s\n' 'Se compila desde cero y sin red. La compilación suele tardar varios minutos y la prueba, menos de uno.' \
    'Pulsa Ctrl+C para interrumpir. Cada fase de Cargo tiene un máximo de 30 minutos, más el margen de parada.'
cargo_deadline=1800
runner_deadline=300
wait_margin=10
toolchain=$(sed -n 's/^channel = "\([^"]*\)"$/\1/p' rust-toolchain.toml)
[[ -n $toolchain ]] || not_run 'no se pudo determinar la versión de Rust'
export RUSTUP_AUTO_INSTALL=0
cargo_command=(cargo)
if command -v rustup >/dev/null; then
    installed=$(rustup toolchain list 2>/dev/null) || not_run 'no se pudo consultar Rust instalado'
    if ! awk -v version="$toolchain" '$1 == version || index($1, version "-") == 1 {found=1} END {exit !found}' <<< "$installed"; then
        not_run 'la versión de Rust del repositorio no está instalada'
    fi
    cargo_command=(rustup run "$toolchain" cargo)
else
    [[ $(rustc --version 2>/dev/null) == "rustc $toolchain "* ]] ||
        not_run 'la versión nativa de Rust no coincide con la del repositorio'
fi

scratch=$(mktemp -d /tmp/omabottest-cargo.XXXXXXXX) || not_run 'no se pudo crear el destino privado de Cargo'
phase_pid=
scratch_checked=
phase=
phase_confirmed=
runner_status=0
clean_scratch() {
    scratch_checked=1
    if [[ -n $phase && -z $phase_confirmed || -e $scratch/active ]]; then
        printf 'Aviso Landlock — se conserva %s con los binarios de prueba. Bórralo solo tras confirmar que no quedan procesos de la prueba.\n' "$scratch"
        return 1
    fi
    if ! rm -rf -- "$scratch" 2>/dev/null; then
        printf 'Aviso Landlock — no se pudo borrar el destino privado %s. Retíralo manualmente.\n' "$scratch"
        return 1
    fi
}
trap 'if [[ ! $scratch_checked ]]; then clean_scratch || exit 1; fi' EXIT
start_phase() {
    local deadline=$1 output=$2
    shift 2
    phase_until=
    # Separa el supervisor del grupo del terminal solo al lanzarlo. Los
    # sondeos quedan en el grupo del guion, que recibe Ctrl+C.
    set -m
    python3 scripts/prueba-landlock-supervisor.py "$scratch/$phase.stop" "$scratch/$phase.status" \
        "$deadline" "$phase_grace" "$@" >"$output" 2>/dev/null &
    phase_pid=$!
    set +m
    next_progress=15
}
finish() {
    local records=
    if [[ -f $scratch/notices ]]; then
        sed -n '/^Aviso Landlock — /p' "$scratch/notices"
    fi
    if [[ -f $scratch/results ]]; then records=$(<"$scratch/results"); fi
    if ! clean_scratch; then
        # La limpieza exterior también es obligatoria. Sustituye solo su registro.
        records=$(sed '/^limpieza\(|\|$\)/d' <<< "$records")
        records+=$'\nlimpieza|mal|quedaron recursos; consulta los avisos'
    fi
    local status=0
    report "$records" "$1" "$runner_status" || status=$?
    exit "$status"
}
interrupt() {
    trap '' INT TERM
    if [[ -n $phase_pid ]]; then
        : >"$scratch/$phase.stop"
        wait_phase "$((2 * phase_grace + wait_margin))"
        check_wait
    fi
    if [[ $phase == runner ]]; then runner_status=$1; fi
    finish 'prueba interrumpida'
}
trap 'interrupt 130' INT
trap 'interrupt 143' TERM

check_wait() {
    if [[ -n $phase_wait_expired ]]; then
        printf 'Aviso Landlock — se deja de esperar al supervisor de %s sin enviar señales.\n' "$phase"
        finish 'el supervisor no respondió dentro del plazo'
    fi
}

build_phase() {
    local verb=$1 target=$2 kind=$3
    shift 3
    phase=$verb
    phase_confirmed=
    phase_grace=2
    printf 'Compilando desde cero: %s…\n' "$target"
    cargo_private "$scratch" "$verb" --offline --locked --message-format=json "$@"
    start_phase "$cargo_deadline" "$scratch/$phase.json" "${phase_command[@]}"
    wait_phase "$((cargo_deadline + 2 * phase_grace + wait_margin))"
    check_wait
    if [[ -z $phase_confirmed ]]; then
        finish 'no se confirmó la salida del grupo de Cargo'
    fi
    if (( phase_status == 124 )); then
        not_run 'se agotó el plazo de compilación de Cargo'
    fi
    if (( phase_status != 0 )); then return "$phase_status"; fi
    artifact "$target" "$kind" <"$scratch/$phase.json" >"$scratch/artifact"
}

build_phase build omabotd bin -p omabotd --bin omabotd ||
    not_run 'no se pudo compilar el lanzador sin red'
launcher=$(<"$scratch/artifact")
build_phase test omabot_engines test -p omabot-engines --lib --no-run ||
    not_run 'no se pudo compilar la prueba sin red'
runner=$(<"$scratch/artifact")
[[ $launcher == "$scratch/"* && $runner == "$scratch/"* && -x $launcher && -x $runner ]] ||
    not_run 'no se encontraron los binarios en el destino de prueba'

export PRUEBA_LANDLOCK_LANZADOR="$launcher"
export PRUEBA_LANDLOCK_RESULTADOS="$scratch/results"
export PRUEBA_LANDLOCK_ACTIVA="$scratch/active"
phase=runner
phase_confirmed=
phase_grace=15
start_phase "$runner_deadline" "$scratch/notices" \
    "$runner" --ignored --exact process::scope::tests::manual_landlock::manual_landlock --nocapture
wait_phase "$((runner_deadline + 2 * phase_grace + wait_margin))"
check_wait
if [[ -n $phase_confirmed ]]; then runner_status=$phase_status; else runner_status=125; fi
finish 'no se recibió un registro de la comprobación'
