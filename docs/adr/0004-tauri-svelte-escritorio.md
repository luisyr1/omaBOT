# ADR 0004: App de escritorio con Tauri 2 y Svelte 5

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

Hace falta una app de escritorio para hablar con el Coordinador, seguir los
turnos y representar el estado de cada bot sin duplicar la lógica del núcleo.

## Decisión

La app del MVP es Tauri 2 con Svelte 5, Vite y TypeScript. El puente Rust
mantiene una conexión al socket, empareja respuestas y reenvía eventos a la
webview. El daemon sigue siendo la fuente de verdad. Las integraciones
específicas, como Hyprland, viven fuera del protocolo común.

## Consecuencias

La app comparte el núcleo con la CLI y puede iterar el diseño sin tocar el
daemon. En Linux depende de WebKitGTK y las animaciones deben medirse en
escritorio real. La decisión cubre la app del MVP, no el widget de Omarchy,
una UI móvil o el formato global de assets de mascota.

## Evidencia

- [Tauri 2](../../apps/desktop/src-tauri/Cargo.toml) y [Svelte 5](../../apps/desktop/package.json).
- [Puente del socket](../../apps/desktop/src-tauri/src/bridge.rs).
- [Arquitectura de la app y limitaciones](../app.md).
