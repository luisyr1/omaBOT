#!/bin/sh
# Prueba aislada de los hooks con dobles de Gitleaks, Cargo y scripts/check.sh,
# sin motor ni red. Uso: sh scripts/test-hooks.sh
set -eu

origen=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
temporal=$(mktemp -d "${TMPDIR:-/tmp}/omabot-prueba-hooks.XXXXXX")
trap 'rm -rf "$temporal"' EXIT
trap 'exit 1' HUP INT TERM
repo="$temporal/repo"
remoto="$temporal/remoto.git"
bin="$temporal/bin"
mkdir -p "$repo/.githooks" "$repo/scripts" "$bin"
cp "$origen/.githooks/pre-commit" "$origen/.githooks/pre-push" "$repo/.githooks/"
cp "$origen/scripts/install-hooks.sh" "$repo/scripts/"
# Doble de scripts/check.sh: deja constancia de que se llamó y con qué.
cat > "$repo/scripts/check.sh" <<'DOBLE'
#!/bin/sh
printf '%s\n' "$*" >> "$OMABOT_PRUEBA_CHECK"
[ ! -e "$OMABOT_PRUEBA_CHECK.falla" ]
DOBLE
chmod +x "$repo/scripts/check.sh"
export GIT_CONFIG_GLOBAL="$temporal/gitconfig" GIT_CONFIG_NOSYSTEM=1
: > "$GIT_CONFIG_GLOBAL"
export XDG_DATA_HOME="$temporal/datos"
export OMABOT_PRUEBA_CHECK="$temporal/check-llamadas"
git init -q --template= -b main "$repo"
git init -q --bare "$remoto"
cd "$repo"
git config user.name Prueba
git config user.email sin-correo
git config commit.gpgsign false
git remote add origin "$remoto"
git add .githooks scripts
git commit -qm base

# Sin Gitleaks el instalador se niega: si no, rechazaría todos los commits.
PATH_ORIGINAL=$PATH
PATH="$bin:/usr/bin:/bin"
export PATH
if command -v gitleaks > /dev/null 2>&1; then
    echo 'Aviso: hay un Gitleaks del sistema; se omite la prueba sin Gitleaks.' >&2
elif sh scripts/install-hooks.sh > "$temporal/salida" 2>&1; then
    echo 'Instaló los hooks sin Gitleaks disponible' >&2
    exit 1
else
    grep -q 'Falta Gitleaks' "$temporal/salida"
fi
PATH=$PATH_ORIGINAL

cat > "$bin/gitleaks" <<'DOBLE'
#!/bin/sh
set -eu
[ "$1" = git ] && [ "$2" = --staged ] || exit 2
git diff --cached --name-only -- prueba-ficticia | grep -q '^prueba-ficticia$' && exit 1
exit 0
DOBLE
cat > "$bin/cargo" <<'DOBLE'
#!/bin/sh
set -eu
[ "$*" = "fmt --all --check" ] || exit 2
grep -qx 'mal formato' prueba.rs && exit 1
exit 0
DOBLE
chmod +x "$bin/gitleaks" "$bin/cargo"
PATH="$bin:$PATH"
export PATH

git config core.hooksPath "$temporal/ajenos"
if sh scripts/install-hooks.sh > "$temporal/salida" 2>&1; then
    echo 'No debía sobreescribir los hooks previos' >&2
    exit 1
fi
[ "$(git config --get core.hooksPath)" = "$temporal/ajenos" ]
git config --unset core.hooksPath
sh scripts/install-hooks.sh > /dev/null
git worktree add -qb prueba "$temporal/worktree"
cd "$temporal/worktree"
[ "$(git config --get core.hooksPath)" = .githooks ]

printf 'marcador de prueba no secreto\n' > prueba-ficticia
git add prueba-ficticia
if git commit -qm 'contenido ficticio bloqueado' > "$temporal/salida" 2>&1; then
    echo 'Gitleaks no bloqueó un rechazo simulado en el worktree' >&2
    exit 1
fi
grep -q 'posible secreto' "$temporal/salida"
git rm -qf --cached prueba-ficticia
rm prueba-ficticia
printf 'mal formato\n' > prueba.rs
git add prueba.rs
printf 'bien formateado\n' > prueba.rs
if git commit -qm 'el índice tiene mal formato' > "$temporal/salida" 2>&1; then
    echo 'Cargo no bloqueó el mal formato preparado' >&2
    exit 1
fi
grep -q 'Formato Rust incorrecto' "$temporal/salida"
git add prueba.rs
printf 'mal formato\n' > prueba.rs
git commit -qm 'solo el cambio preparado tiene formato correcto'
git show HEAD:prueba.rs | grep -qx 'bien formateado'
git diff --name-only -- prueba.rs | grep -qx prueba.rs
git checkout -q -- prueba.rs

# pre-push: lanza check.sh --rapido en ramas de personas y bloquea si falla.
: > "$OMABOT_PRUEBA_CHECK.falla"
if git push -q origin prueba > "$temporal/salida" 2>&1; then
    echo 'pre-push no bloqueó con los controles en rojo' >&2
    exit 1
fi
rm "$OMABOT_PRUEBA_CHECK.falla"
git push -q origin prueba 2> /dev/null
[ "$(cat "$OMABOT_PRUEBA_CHECK")" = "--rapido
--rapido" ]
# Ramas bot/*: omabotd ya pasó check.sh tras el turno; no se repite.
git branch -q bot/1-prueba
git push -q origin bot/1-prueba 2> /dev/null
[ "$(wc -l < "$OMABOT_PRUEBA_CHECK")" -eq 2 ]
# Borrar una rama remota no compila nada.
git push -q origin --delete prueba 2> /dev/null
[ "$(wc -l < "$OMABOT_PRUEBA_CHECK")" -eq 2 ]

cd "$repo"
sh scripts/install-hooks.sh --desinstalar > /dev/null
if git config --get core.hooksPath > /dev/null; then
    echo 'No desinstaló los hooks' >&2
    exit 1
fi
printf '%s\n' 'OK: instalación optativa, hooks previos respetados, worktree heredado, Gitleaks y formato sobre el índice, pre-push con check.sh --rapido salvo bot/* y borrados, desinstalación.'
