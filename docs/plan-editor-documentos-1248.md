# Plan de cortes 1–3 del editor de documentos (#1248)

## Objetivo y límites

Entregar primero un flujo Markdown local, visible y comprobable en escritorio y web: abrir y editar un documento, anclar comentarios a selecciones, enviar un único mensaje estructurado al chat de la conversación, y revisar la propuesta del bot antes de incorporarla. Los borradores y comentarios permanecen en el equipo hasta que la persona elige «Enviar cambios al chat»; el único envío externo de este flujo es ese mensaje al bot de esa conversación.

Los tres cortes son incrementales. No añaden dependencias. Se apoyan inicialmente en un `textarea` accesible y controles HTML nativos; cualquier cambio a un editor enriquecido requiere aprobación previa de la persona, con opciones, licencias y tamaño documentados.

## Corte 1 recomendado: Markdown, comentarios locales y envío único

Un recorrido pequeño, cerrado y demostrable que incluye abrir un Markdown existente o crear un borrador, editarlo, comentar dos fragmentos y mandar una sola solicitud al chat. El bot fake devuelve una propuesta y la interfaz la presenta como una versión aparte para aceptar o descartar completa. Se aplaza la aceptación parcial e historial al corte 2.

### Archivos y responsabilidades

- `apps/desktop/src/lib/DocumentEditor.svelte` (nuevo): editor común, selector de archivo dentro del alcance ya autorizado, acciones de guardar borrador y enviar, lista de comentarios y vista previa comparada. El destino se liga al `channel_id` de la conversación que abrió el documento y se muestra solo como información; no se permite cambiarlo desde el editor. Usar elementos nativos, etiquetas y foco visible; no acoplar la vista al escritorio.
- `apps/desktop/src/lib/document-editor.ts` (nuevo): estado puro del borrador, anclajes, cálculo de diff, serialización del mensaje y transiciones de propuesta. Sin acceso directo al daemon ni a la red.
- `apps/desktop/src/lib/api.ts`: reutilizar `sendMessage`; no modificar el protocolo para el primer corte. La carga estructurada se envía en el cuerpo de un mensaje de usuario, con un prefijo/versionado estable y JSON delimitado, para que el bot lo interprete como una sola petición. No enviar un mensaje por comentario ni cambios incrementales.
- `apps/desktop/src/lib/Chat.svelte`: añadir la acción «Abrir en editor» para un documento adjunto/elegible y montar el editor asociado al `channel_id` actual. No cambiar el comportamiento del compositor ordinario.
- `apps/desktop/src/lib/DocumentEditor.test.ts` (nuevo): pruebas de modelo y serialización, incluyendo un único `sendMessage` por envío.
- `apps/desktop/src/lib/DocumentEditor.svelte.test.ts` (nuevo, si el patrón de pruebas de interfaz existente lo permite): recorrido de interacción y accesibilidad básica.
- `apps/desktop/src-tauri/src` y el protocolo Rust: sin cambios en este corte; la lectura del contenido parte de un documento ya accesible desde la UI. Si el acceso seguro a archivos de la tarea no existe, limitar corte 1 a documentos entregados como adjuntos por el bot y registrar la ampliación de archivos locales como dependencia explícita, no abrir acceso arbitrario desde el frontend.

### Contrato del mensaje único

Enviar una sola llamada `sendMessage(channelId, body, ...)` al canal de origen, cuyo `body` contiene una instrucción legible más un bloque JSON versionado, por ejemplo `OMA_DOCUMENT_REVIEW/1`. Campos mínimos: `document_id` opaco o nombre lógico seguro, `base_text`, `edited_text` y `comments[]` con `id`, `quote`, `start`, `end` y `text`. Las posiciones son offsets UTF-16 del texto base (modelo nativo JS); verificar además que `quote === base_text.slice(start, end)` al crear la carga. Si la selección deja de coincidir tras editar, marcar el anclaje como huérfano y exigir recolocarlo o enviarlo claramente sin ancla. No incluir ruta local absoluta ni metadatos personales. El diff se deriva de `base_text` y `edited_text`, así que se omite del mensaje para reservar el límite al contenido y comentarios. Antes de llamar a `sendMessage`, construir el cuerpo final y medirlo con `TextEncoder` en UTF-8: si supera 256 KiB, rechazar localmente, explicar el límite y conservar intacto el borrador sin enviar. No truncar silenciosamente textos ni comentarios. La respuesta debe identificar una propuesta de texto completa; ante respuesta inválida, conservar el borrador y mostrar error, sin sobrescribirlo.

### Aceptación y comprobación

- Crear un documento Markdown en la sesión de prueba, editar un párrafo y anclar comentarios a dos fragmentos diferentes.
- Mientras se edita, comprobar que no se genera mensaje ni llamada de red.
- Al pulsar «Enviar cambios al chat», se observa exactamente un mensaje del usuario con versión de contrato, textos y los dos comentarios anclados; el diff puede reconstruirse desde los textos y la conversación destino es la que abrió el documento.
- Si el cuerpo UTF-8 queda exactamente en 256 KiB se envía una vez; si excede el límite por un byte, se muestra el error local, se conserva el borrador y no se llama a `sendMessage`.
- Con `OMABOT_ENGINE=fake`, simular una respuesta con texto revisado y verificar que aparece separada del borrador original, con diferencias resaltadas, y que «Descartar» deja intacto el original. En corte 1 se acepta o descarta la propuesta entera.
- Pruebas automáticas del modelo: rangos Unicode/acento y emoji, comentario sin selección, anclaje invalidado por edición, diff vacío reconstruible, serialización, guardia contra duplicar el envío y límite UTF-8 (límite exacto aceptado y un byte más rechazado sin envío ni pérdida del borrador); prueba de integración fake que comprueba el mensaje único y la respuesta.
- Teclado: recorrer controles con Tab/Mayús+Tab, seleccionar texto en el editor, crear comentario sin ratón usando selección y atajo documentado o botón accesible, enviar con botón (sin interceptar Enter mientras se escribe), y aceptar/descartar con foco y anuncio accesibles. Sin trampas de foco.
- Web: misma vista Svelte y mismos tests bajo modo web; probar selección, pegado, redimensionamiento y foco en navegador. No añadir una ruta de red o almacenamiento web alternativo.

## Corte 2: propuesta con decisiones parciales e historial

Sobre el contrato y el editor del corte 1, dividir la propuesta en cambios identificables con contexto estable. Permitir aceptar/rechazar cada cambio y todos, mantener comentario de decisión y una lista de revisiones locales con restauración como nueva revisión. No modificar la base del documento hasta una acción explícita. Mantener el contrato de un mensaje por envío; puede versionarse como `/2` si el bot necesita devolver identificadores de cambios, documentando compatibilidad.

Archivos previstos: ampliar `DocumentEditor.svelte` con controles por cambio y revisión; `document-editor.ts` con aplicación determinista de decisiones, conflictos de rangos e historial; sus tests de unidad/UI y fixture del motor fake. Revisar `Chat.svelte` solo si hace falta estado de navegación para reabrir el mismo documento. Sin cambios en generadores DOCX/XLSX/PPTX ni nuevas dependencias.

Criterios: aceptar A y rechazar B solo cambia A; aceptar todo y rechazar todo producen resultados deterministas; restaurar una versión no borra el historial ni altera la copia de origen; las propuestas solapadas o sobre texto cambiado se presentan como conflicto para resolver, nunca se aplican silenciosamente. Repetir el recorrido completo por teclado y en web.

## Corte 3: apertura y persistencia de documentos de tarea

Completar selección/creación/guardado local para Markdown de la carpeta de trabajo de la tarea, con una lista explícita de archivos elegibles y validaciones en el daemon. El cliente no debe formar rutas confiando en el nombre recibido. Guardar borrador y revisiones en el directorio autorizado de la tarea; no sobrescribir el original al aceptar propuesta: crear una versión nueva o pedir confirmación explícita de destino. Resolver estado modificado externamente mediante aviso y elección de recargar o conservar copia.

Archivos previstos (sujeto a confirmar las capacidades existentes antes de implementar): `crates/omabot-proto` para solicitudes/respuestas tipadas de lista/lectura/guardado si no existe capacidad equivalente; `crates/omabotd` para validar raíz, ruta relativa, extensión Markdown, límites de tamaño y escritura atómica; pruebas del daemon con directorio temporal; `apps/desktop/src/lib/api.ts` para el cliente y `DocumentEditor.svelte` para navegación/estado de guardado; tests fake/integración. Documentar compatibilidad de protocolo en `docs/nucleo.md` si se añade una operación.

Criterios: no se lee ni escribe fuera de la raíz permitida ante `..`, enlaces simbólicos o rutas absolutas; errores y desconexiones no pierden el borrador local; conflicto externo no sobrescribe; funcionan creación, reapertura y guardado desde escritorio y web. La única salida a servicios sigue siendo el mensaje único al chat al solicitarlo.

## Separación de DOCX, XLSX y PPTX

Este plan no cambia generadores ni formatos de exportación. #923 (DOCX/PDF), #924 (XLSX) y #925 (PPTX) conservan sus propios exportadores, formatos, pruebas y entregables. El editor de los cortes 1–3 opera solo sobre texto Markdown y un modelo neutral de revisión; no importa, transforma ni vuelve a guardar archivos DOCX/XLSX/PPTX. Si posteriormente se conectan esos formatos, debe ser otra decisión/tarea que use sus interfaces ya publicadas, sin duplicar la lógica de exportación ni asumir que dichos PR están fusionados.

## Asignación sugerida

El corte 1 es una pieza acotada para un programador con experiencia Svelte y pruebas de escritorio/web. Coordi indica que Fragua y Yunque están libres en este momento; recomendar **Yunque** para el corte 1 por continuidad con el flujo de documentos, dejando a Coordi la asignación final y sin asumir disponibilidad futura. La recomendación no atribuye a esa persona trabajo de DOCX/XLSX/PPTX.
