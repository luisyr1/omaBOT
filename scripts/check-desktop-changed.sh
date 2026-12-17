#!/usr/bin/env bash

# Devuelve éxito cuando hay cambios de escritorio desde origin/main. Ante
# cualquier error se asume que cambió para no omitir npm en modo ligero.
escritorio_cambiado() {
  local base
  base=$(git merge-base HEAD origin/main 2>/dev/null) || return 0
  git diff --quiet "$base" -- apps/desktop || return 0
  [[ -n $(git ls-files --others --exclude-standard -- apps/desktop) ]]
}
