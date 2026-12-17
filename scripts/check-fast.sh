#!/usr/bin/env bash

# En alcance Rust, Tauri puede reutilizar la app solo si ya están ambos
# artefactos. Si falta uno, npm debe preparar la compilación.
ajustar_npm_alcance_rust() {
  if [[ -d apps/desktop/dist && -d apps/desktop/node_modules ]]; then
    npm_completo=0
    printf '%s\n' 'Modo rápido (Rust): se omite npm porque existen dist y node_modules.'
  else
    printf '%s\n' 'Modo rápido (Rust): falta dist o node_modules; se ejecuta npm para preparar la compilación de Tauri.'
  fi
}
