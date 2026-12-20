# Zoom: límite del contrato local

`omabotd::zoom` define una lectura local de metadatos sintéticos de reuniones y un
doble determinista `MemoryZoom`. La selección liga explícitamente las referencias a
una cuenta y los permisos deben autorizar el listado. `add_meeting` registra datos
sintéticos y entrega una semilla local; `select` valida las semillas de esa instancia y
cuenta y emite referencias nuevas ligadas a esa selección. No hay un constructor público
para fabricar referencias. Sus valores y su formato de depuración no exponen IDs de
proveedor; una selección inválida falla completa, sin devolver resultados parciales.

Este corte no conecta con Zoom ni realiza llamadas de red o API y no usa credenciales.
No entra en reuniones, captura audio, transcribe ni graba. No implementa autenticación,
transporte, importación de datos ni capacidades de herramienta. Los campos de fecha y
duración son valores sintéticos de prueba, no una garantía de interoperabilidad.
