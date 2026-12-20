# Contrato sintético de Asana

`omabotd::asana` define un contrato local para leer los proyectos seleccionados y sus tareas. El doble en memoria emite las selecciones y permisos explícitos; el lector solo consume esos grants. Las referencias son opacas y sus representaciones de depuración no contienen identificadores del proveedor.

Este corte no implementa ni valida autenticación, permisos efectivos, estabilidad de identificadores ni comportamiento de la API real de Asana. No usa red, credenciales ni dependencias nuevas.
