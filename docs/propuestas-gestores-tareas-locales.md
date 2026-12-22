# Contrato local para gestores de tareas

`omabot-proto::task_managers` define un contrato preparatorio y un doble determinista en
memoria para Asana, Trello, ClickUp y monday. No incorpora cuentas, credenciales, llamadas
de red, invitaciones ni cambios de permisos. Los IDs y los destinos son fixtures locales.

La vista previa valida el destino y la confirmación vuelve a comprobarlo para detectar
cambios entre ambas fases. Asana resuelve responsables solo dentro del proyecto y rechaza
nombres ambiguos; Trello conserva el ID de lista y rechaza una lista archivada aunque exista
otra con el mismo nombre; ClickUp identifica la lista por ID, exige sus campos configurados
y conserva las fechas civiles sin convertirlas a otra zona; monday comprueba grupo, ID,
nombre y tipo de cada columna.

La reanudación enlaza los acuerdos aceptados por su ID y no vuelve a crear sus tareas. Los
rechazos y fallos se pueden reabrir para reintento; los acuerdos sin responsable quedan
pendientes. Las pruebas usan datos sintéticos y no acreditan permisos ni comportamiento de
ningún servicio real. La integración con proveedores requiere resolver por separado las
dependencias humanas de cuentas y autorización.

## Lectura local de Trello

`omabot-proto::trello` añade un contrato de lectura de tableros, listas y tarjetas, junto con
un doble determinista en memoria. El autorizador emite concesiones opacas ligadas a una
cuenta, una selección exacta de tableros y permisos explícitos. El consumidor recibe solo
`TrelloReader`; cada operación comprueba la concesión y las referencias emitidas, ligadas a
la instancia que las creó. Así, dos dobles con secuencias numéricas coincidentes no pueden
aceptar entre sí concesiones ni referencias. Los IDs internos no forman parte de las
respuestas ni de su representación `Debug`.

Este contrato no llama a la API de Trello, no usa red, OAuth ni credenciales y no valida el
comportamiento del servicio real. No depende de #533.
