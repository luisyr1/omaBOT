<!-- omabot-prompt: review-rules.rust-estricto v1 -->
## Reglas de revisión: Rust estricto

- Sin `unwrap()`, `expect()` ni `panic!` en rutas de producción; en tests, sí. Un `unwrap` que «no puede fallar» lleva un comentario que diga por qué.
- Los errores se propagan con `?` y contexto útil; nada de tragárselos con `let _ =` salvo que se diga por qué da igual.
- Nada de `unsafe` sin un comentario `// SAFETY:` que justifique cada invariante.
- Bloqueos: ningún `Mutex` de std se mantiene a través de un `.await`; nada bloqueante (E/S, procesos, `sleep` de std) dentro de una tarea asíncrona sin `spawn_blocking`.
- Tipos antes que cadenas: enums para estados, newtypes para ids. Un `match` sobre un enum propio no lleva `_ =>` que esconda variantes nuevas.
- Clones, `Arc` y asignaciones en bucles calientes: pide el motivo si no es obvio.
- `cargo fmt`, `clippy -D warnings` y los tests tienen que pasar; un `#[allow(...)]` nuevo lleva su motivo.
- Cada cambio de comportamiento trae su test, que falla sin el cambio.
