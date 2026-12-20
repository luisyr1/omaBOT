# Contrato local de Zendesk

`omabot-proto::zendesk` define una interfaz de lectura y un doble determinista en memoria para preparar futuras consultas de tickets. No implementa integración real, API, red ni manejo de credenciales.

La autorización se emite por `ZendeskAuthorizer`; el consumidor recibe únicamente `ZendeskReader`. Cada lectura valida la concesión registrada, cuenta, selección y permisos. La cola solo muestra tickets que coinciden con el grupo y estado autorizados. Las notas internas se excluyen siempre de la respuesta, y las referencias son handles opacos que no revelan IDs de Zendesk.

El doble no envía respuestas ni crea notas, cierra tickets o cambia su estado. Los IDs y comentarios de las pruebas son ficticios.
