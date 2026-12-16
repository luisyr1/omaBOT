# ADR 0003: CLI síncrona sin Tokio ni parser externo

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

`omabot` se ejecuta en scripts y atajos. Quien lo invoca espera un arranque
rápido, con pocas dependencias, sin duplicar la coordinación del daemon.

## Decisión

La CLI usa I/O síncrona de la biblioteca estándar para el socket local, con
`omabot-proto` y `serde_json` para el intercambio, `base64` para los adjuntos
y `libc` para ceder el terminal a la sesión del motor (`omabot terminal`). Interpreta argumentos de
forma explícita. No añade Tokio ni un parser externo. Un comando como
`watch` consume eventos en su propio proceso, no en el hilo de la app.

## Consecuencias

`omabot status` tarda del orden de un milisegundo con el daemon en marcha, y
`--help` responde sin conectar. Un texto que empiece por `-` va tras `--`.
Hay menos inicialización y dependencias; los argumentos y su ayuda requieren
mantenimiento en el crate. La CLI comparte el protocolo, no una copia del
daemon. Si la entrada de usuario o los subcomandos se vuelven complejos,
comparar coste y rendimiento antes de adoptar un parser o runtime adicional.

## Evidencia

- [Dependencias de la CLI](../../crates/omabot-cli/Cargo.toml).
- [Cliente y subcomandos](../../crates/omabot-cli/src/main.rs).
