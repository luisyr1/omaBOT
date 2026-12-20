# Preparación del conector Matrix (#139)

El contrato local disponible para un futuro adaptador es `gateway::Gateway` en
`crates/omabotd/src/gateway/mod.rs`. El Hub ya consume ese contrato para sondear
eventos, aplicar el emparejamiento común y enviar respuestas. La prueba
`common_gateway_contract_preserves_opaque_room_and_event_ids` usa el doble en
memoria existente para comprobar la ida y vuelta con identificadores de sala,
hilo y evento opacos, sin exigir que el contrato los interprete.

Este doble cubre únicamente el contrato Rust local (`Inbound`, `Received`,
`Outbound` y `Gateway::send_reply`) y la conservación de sus campos. No habla
Matrix, no conecta a un homeserver ni demuestra el comportamiento de un SDK,
una cuenta de pruebas, el cifrado de extremo a extremo, el almacenamiento de
claves, la verificación de dispositivos, la sincronización de salas o la
autorización en el proveedor. Los identificadores y mensajes de la prueba son
ficticios.

Queda pendiente, con aprobación humana y alcance propio, implementar el
adaptador Matrix que cumpla `Gateway`, incorporar Matrix al catálogo de tipos
de pasarela y configurar su cuenta; probarlo contra un homeserver de pruebas;
y definir y verificar la política real de E2EE, claves y confianza/verificación
de dispositivos. Este corte no añade dependencias ni habilita un canal Matrix.

Prueba focalizada:

```sh
cargo test -p omabotd --lib common_gateway_contract_preserves_opaque_room_and_event_ids
```
