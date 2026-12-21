# Contrato local de Microsoft To Do

`omabotd::microsoft_todo` ofrece una lectura local de listas y tareas ficticias mediante
`MemoryMicrosoftTodo`. No conecta con Microsoft ni implementa red, OAuth, credenciales ni
dependencias nuevas. No depende de #533 y no incluye escritura.

`MicrosoftTodoAuthorizer` es interno al crate y emite concesiones para una lista y una
operación (`ReadLists` o `ReadTasks`) incluidas en su política explícita. El catálogo
revalida instancia, ámbito, política, cuenta activa y permiso de lista antes de cada
consulta. Las referencias de cuenta, lista y tarea son opacas; los tipos que contienen
identificadores o contenido sensible redactan `Debug`. Las pruebas locales cubren lecturas
repetibles, aislamiento de ámbitos, revocación antes del acceso al doble y una cadena
centinela para `Debug`.

El doble y sus métodos de sembrado son internos al crate. Las cuentas, permisos y datos son
ficticios: este contrato no afirma compatibilidad semántica con el servicio real.

Verificación focalizada: `cargo test -p omabotd --lib microsoft_todo`.
