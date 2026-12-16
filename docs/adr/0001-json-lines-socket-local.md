# ADR 0001: JSON Lines sobre un socket local

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

El daemon debe responder y emitir eventos en streaming a varios clientes con poca
sobrecarga. La CLI y la app no deben depender de un servidor web externo ni
implementar protocolos diferentes.

## Decisión

Un socket Unix local transporta objetos JSON, uno por línea. El protocolo
compartido define `hello` con versión, peticiones y respuestas correlacionadas
por ID y eventos asíncronos. El daemon limita la longitud de cada línea y usa
un escritor por conexión para que una respuesta no se intercale con un evento.
El socket usa modo `0600` dentro de un directorio `0700`. No exponemos este
transporte directamente en red. Todos los clientes hablan el mismo protocolo:
la CLI, el puente de la app Tauri y `omabotd mcp`, el servidor MCP que reciben
los motores, que traduce sus herramientas a `tool_list` y `tool_call`.

## Consecuencias

Los mensajes son fáciles de inspeccionar y varios clientes comparten los tipos.
El consumidor debe admitir eventos entre peticiones y respuestas y respetar los
límites del protocolo (1 MiB por línea: una más larga recibe
`message_too_large` y se cierra solo esa conexión). Los eventos llevan `seq` y
un cliente se reanuda con `after_seq`. Un cambio incompatible sube
`protocol_version` y se documenta en `docs/nucleo.md`. La protección del socket no distingue procesos del mismo
usuario. Un cliente remoto o un transporte de Windows exige otra decisión,
no una apertura del socket actual.

## Evidencia

- [Tipos y pruebas de serialización](../../crates/omabot-proto/src/lib.rs).
- [Socket, permisos y despacho](../../crates/omabotd/src/server.rs).
- [Ejemplos de mensajes, límites y reanudación](../nucleo.md#protocolo-v1).
- [Herramientas de los bots sobre el mismo socket](../herramientas.md).
