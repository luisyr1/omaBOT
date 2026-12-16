#!/bin/sh
# Instala (o quita) los hooks optativos de omaBOT: pre-commit (Gitleaks y
# cargo fmt sobre el índice) y pre-push (scripts/check.sh --rapido).
#
# Uso: scripts/install-hooks.sh [--desinstalar]
#
# Fija core.hooksPath=.githooks en la configuración local del repositorio, que
# comparten todos sus worktrees, también los que crea omabotd para los bots.
set -eu

error() { printf '%s\n' "$*" >&2; exit 1; }

raiz=$(git rev-parse --show-toplevel) || error 'Ejecuta este script dentro del repositorio de omaBOT.'
cd "$raiz"

case "${1:-}" in
    '') ;;
    --desinstalar)
        if [ "$(git config --get core.hooksPath || true)" = .githooks ]; then
            git config --local --unset core.hooksPath
            printf '%s\n' 'Hooks de omaBOT desactivados.'
        else
            printf '%s\n' 'Los hooks de omaBOT no estaban activados; no se cambia nada.'
        fi
        exit 0 ;;
    -h|--help)
        sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'
        exit 0 ;;
    *) error 'Uso: scripts/install-hooks.sh [--desinstalar]' ;;
esac

for hook in pre-commit pre-push; do
    [ -f ".githooks/$hook" ] && [ -x ".githooks/$hook" ] ||
        error "No se encuentra el hook ejecutable .githooks/$hook."
done

# Sin Gitleaks el hook rechazaría todos los commits, también los de los bots.
prefijo="${XDG_DATA_HOME:-$HOME/.local/share}/omabot-dev"
PATH="$PATH:$prefijo/bin"
command -v gitleaks >/dev/null 2>&1 ||
    error 'Falta Gitleaks. Instálalo antes con scripts/setup-dev.sh (versión fijada y verificada).'

if ruta=$(git config --get core.hooksPath); then
    [ "$ruta" = .githooks ] ||
        error 'Ya hay un core.hooksPath distinto. Revisa la configuración existente antes de cambiarla.'
else
    estado=$?
    [ "$estado" -eq 1 ] || error 'No pude consultar core.hooksPath.'
    predeterminados=$(git rev-parse --git-path hooks)
    for hook in "$predeterminados"/*; do
        [ -x "$hook" ] && [ ! -d "$hook" ] || continue
        case "$hook" in *.sample) continue ;; esac
        error 'Ya existen hooks ejecutables en la ruta predeterminada. Revísalos antes de instalar.'
    done
fi

git config --local core.hooksPath .githooks
printf '%s\n' 'Hooks de omaBOT instalados (pre-commit y pre-push) para este repositorio y sus worktrees.' \
    'Para quitarlos: scripts/install-hooks.sh --desinstalar'
