# Zoom: límite del contrato local

`omabotd::zoom` define una lectura local de metadatos sintéticos de reuniones y un
doble determinista `MemoryZoom`. La selección liga explícitamente las referencias a
una cuenta y los permisos concedidos deben autorizar el listado. El autorizador interno es
el único que crea selecciones y concesiones, y almacena los permisos concedidos en el
registro de cada concesión; los consumidores reciben `ZoomClient` y un `ZoomGrant` emitido.
Cada lectura revalida la concesión registrada, sus permisos, la cuenta y la selección. El doble
solo registra datos sintéticos, sin lectura pública. Referencias, concesiones, selecciones
y datos sensibles tienen `Debug` redactado. Compile-fail doctests comprueban que un
consumidor externo no puede construir una selección o concesión ni nombrar al autorizador.

Este corte no conecta con Zoom ni realiza llamadas de red o API y no usa credenciales.
No entra en reuniones, captura audio, transcribe ni graba. No implementa autenticación,
transporte, importación de datos ni capacidades de herramienta. Los campos de fecha y
duración son valores sintéticos de prueba, no una garantía de interoperabilidad.
