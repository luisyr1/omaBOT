# Contrato local de ClickUp

`omabotd::clickup` define un contrato Rust sintético para leer proyectos y tareas. `MemoryClickUp` es un doble determinista en memoria; no implementa integración real, llamadas de red ni gestión de credenciales. Este contrato tampoco valida la API ni los permisos efectivos del servicio ClickUp.

El autorizador emite concesiones opacas ligadas a una cuenta, una selección y permisos. El lector comprueba la concesión registrada y el permiso vigente en cada operación. Las referencias de proyecto y tarea son handles locales opacos; las respuestas y su formato `Debug` no incluyen identificadores del proveedor.

La superficie actual es de solo lectura. Una futura integración real requiere diseño, revisión de seguridad y pruebas propias antes de considerar válidas estas suposiciones locales.
