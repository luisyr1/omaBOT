# Contrato local de Zendesk

`omabot-proto::zendesk` define una interfaz de lectura y un doble determinista en memoria para preparar futuras consultas de tickets. No implementa integración real, API, red ni manejo de credenciales.

La autorización se emite por `ZendeskAuthorizer`; el consumidor recibe únicamente `ZendeskReader`. Cada lectura valida la concesión registrada, cuenta, selección y permisos. La cola solo muestra tickets que coinciden con el grupo y estado autorizados. Las notas internas se excluyen siempre de la respuesta, y las referencias son handles opacos que no revelan IDs de Zendesk.

El doble no envía respuestas ni crea notas, cierra tickets o cambia su estado. Los IDs y comentarios de las pruebas son ficticios.

La prueba `revoked_grant_rejects_retry_after_lost_write_response` cubre el caso en que
una creación quedó confirmada en el doble, se perdió su respuesta y la concesión se
revocó antes del reintento: la llamada posterior se deniega sin crear otro ticket.
Esto comprueba el contrato local de concesiones e idempotencia; no simula una revocación
en Zendesk ni permite concluir cómo se comportaría una API remota.
