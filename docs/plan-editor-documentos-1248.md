# Plan de cortes 1–5 del editor de documentos (#1248)

## Objetivo y límites

Entregar primero un flujo Markdown local, visible y comprobable en escritorio y web: abrir y editar un documento, anclar comentarios a selecciones, enviar un único mensaje estructurado al chat de la conversación, y revisar la propuesta del bot antes de incorporarla. Los borradores y comentarios permanecen en el equipo hasta que la persona elige «Enviar cambios al chat»; el único envío externo de este flujo es ese mensaje al bot de esa conversación.

Los tres cortes son incrementales. No añaden dependencias. Se apoyan inicialmente en un `textarea` accesible y controles HTML nativos; cualquier cambio a un editor enriquecido requiere aprobación previa de la persona, con opciones, licencias y tamaño documentados.

## Corte 1 recomendado: Markdown, comentarios locales y envío único

Un recorrido pequeño, cerrado y demostrable que incluye abrir un Markdown existente o crear un borrador, editarlo, comentar dos fragmentos y mandar una sola solicitud al chat. El bot fake devuelve una propuesta y la interfaz la presenta como una versión aparte para aceptar o descartar completa. Se aplaza la aceptación parcial e historial al corte 2.

### Archivos y responsabilidades

- `apps/desktop/src/lib/DocumentDraft.svelte`: vista del borrador Markdown, comentarios, historial, revisión y exportación. El envío al chat se limita al canal de origen.
- `apps/desktop/src/lib/document-draft.ts`: modelo del borrador, anclajes, serialización y transiciones de propuesta, sin acceso directo al daemon ni a la red.
- `apps/desktop/src/lib/api.ts`: reutilizar `sendMessage`; no modificar el protocolo para el primer corte. La carga estructurada se envía en el cuerpo de un mensaje de usuario, con un prefijo/versionado estable y JSON delimitado, para que el bot lo interprete como una sola petición. No enviar un mensaje por comentario ni cambios incrementales.
- `apps/desktop/src/lib/Chat.svelte`: añadir la acción «Abrir en editor» para un documento adjunto/elegible y montar el editor asociado al `channel_id` actual. No cambiar el comportamiento del compositor ordinario.
- `apps/desktop/tests/document-draft.test.ts`: pruebas del modelo y serialización, incluyendo un único mensaje por envío.
- `apps/desktop/tests/document-draft.browser.ts`: recorrido de interfaz, persistencia local, teclado y exportación.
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

Archivos: `DocumentDraft.svelte` y `document-draft.ts` implementan las decisiones e historial; `document-draft.test.ts` y `document-draft.browser.ts` cubren el modelo y el recorrido de interfaz. Sin cambios en generadores DOCX/XLSX/PPTX ni nuevas dependencias.

Criterios: aceptar A y rechazar B solo cambia A; aceptar todo y rechazar todo producen resultados deterministas; restaurar una versión no borra el historial ni altera la copia de origen; las propuestas solapadas o sobre texto cambiado se presentan como conflicto para resolver, nunca se aplican silenciosamente. Repetir el recorrido completo por teclado y en web.

## Corte 3: apertura y persistencia de documentos de tarea

Completar selección/creación/guardado local para Markdown de la carpeta de trabajo de la tarea, con una lista explícita de archivos elegibles y validaciones en el daemon. El cliente no debe formar rutas confiando en el nombre recibido. Guardar borrador y revisiones en el directorio autorizado de la tarea; no sobrescribir el original al aceptar propuesta: crear una versión nueva o pedir confirmación explícita de destino. Resolver estado modificado externamente mediante aviso y elección de recargar o conservar copia.

El alcance comprobable del editor actual está en `DocumentDraft.svelte`, `document-draft.ts` y sus pruebas `document-draft.test.ts` y `document-draft.browser.ts`. No se da por implementado el contrato más amplio de selección arbitraria de archivos de tarea descrito en este corte; falta acreditar validación de rutas, enlaces simbólicos y escritura segura en daemon, además de las garantías enumeradas en los criterios de abajo.

Criterios: no se lee ni escribe fuera de la raíz permitida ante `..`, enlaces simbólicos o rutas absolutas; errores y desconexiones no pierden el borrador local; conflicto externo no sobrescribe; funcionan creación, reapertura y guardado desde escritorio y web. La única salida a servicios sigue siendo el mensaje único al chat al solicitarlo.

## Separación de DOCX, XLSX y PPTX

Este plan no cambia generadores ni formatos de exportación. #923 (DOCX/PDF), #924 (XLSX) y #925 (PPTX) conservan sus propios exportadores, formatos, pruebas y entregables. El editor de los cortes 1–3 opera solo sobre texto Markdown y un modelo neutral de revisión; no importa, transforma ni vuelve a guardar archivos DOCX/XLSX/PPTX. Si posteriormente se conectan esos formatos, debe ser otra decisión/tarea que use sus interfaces ya publicadas, sin duplicar la lógica de exportación ni asumir que dichos PR están fusionados.

## Corte 4: hojas de cálculo (estado comprobado en `main`)

Este corte ya tiene un editor local de CSV/TSV en `SpreadsheetDraft.svelte`, conectado a las páginas de canal. Permite editar celdas, anclar comentarios, conservar el borrador e historial local y restaurar una revisión como un estado nuevo. El envío al chat es una acción explícita y única. También se puede descargar el borrador como XLSX; las fórmulas son optativas y el gráfico XLSX usa el rango tabular solicitado. La implementación y sus ampliaciones constan en los PR fusionados #1294, #1299, #1431, #1451, #1458 y #1506 (commits de merge presentes en esta base).

**Pruebas verificables:** `apps/desktop/tests/spreadsheet-draft.test.ts` cubre lectura CSV/TSV, edición y comentarios, idempotencia del mensaje único, historial y restauración, persistencia, límites y serialización XLSX/gráficos. `apps/desktop/tests/spreadsheet-draft.browser.ts` comprueba la aceptación por celda añadida en el PR #1518, ya integrado en `main`. #1431 documenta el flujo y #1451 añade cobertura del desborde horizontal. Las pruebas de navegador las ejecuta el integrador en local, porque la CI no tiene navegador. #1589 integra que las propuestas se aplican en su sitio tanto en hojas como en presentaciones; sus recorridos están en `apps/desktop/tests/spreadsheet-draft.browser.ts` y `apps/desktop/tests/presentation-draft.browser.ts`.

**Pendiente:** no se documentan aquí otros pendientes del corte de hojas.

## Corte 5: exportación (estado comprobado en `main`)

El editor Markdown sí exporta la revisión actual desde `DocumentDraft.svelte`. Ofrece exportar DOCX y PDF por separado, exportarlos juntos o aplicar una plantilla de informe a ambos desde la misma revisión. Guarda los resultados en la Biblioteca y, cuando la pareja está completa, ofrece abrir DOCX y PDF. La plantilla produce ambas salidas desde la revisión indicada; no es correcto describir esta función como ausente o afirmar que el editor no convierte Markdown. Además, `main` incluye la creación de XLSX desde CSV (`export_csv_xlsx`, #1249), mejoras de manejo de fallos DOCX/PDF (#1477) y exportación PPTX mediante `PresentationDraft`.

**Pruebas verificables:** `apps/desktop/tests/document-draft.test.ts` verifica que las entradas DOCX/PDF parten de la misma revisión y Markdown, y que solo DOCX recibe comentarios. `apps/desktop/tests/document-draft.browser.ts` verifica exportación emparejada, plantilla seleccionada, revisión y Markdown fuente, guardado en Biblioteca y acciones para abrir ambos formatos. `apps/desktop/tests/document-editor-web.browser.ts` (#1527) verifica el recorrido completo del editor de textos (crear, dos comentarios, editar, un solo envío, aceptar en parte y volver atrás); comprueba además que solo se envía el mensaje al canal y que no se solicita nada a otros orígenes. `apps/desktop/tests/presentation-draft.browser.ts` cubre el flujo de presentación por teclado a 480 px incorporado en #1530. Las pruebas de navegador las ejecuta el integrador en local, porque la CI no tiene navegador. `crates/omabotd/tests/office_export.rs` cubre exportación DOCX/PDF, XLSX y plantillas. Para PPTX, `apps/desktop/tests/presentation-draft.test.ts` verifica dimensiones, diapositivas, notas y relaciones/partes OOXML; `docs/presentaciones.md` indica que no se pudo abrir Impress en el entorno, por lo que no acredita renderizado visual real.

**Pendiente / límites de evidencia:** estas pruebas no demuestran interoperabilidad visual en todas las aplicaciones de oficina. En XLSX, el recálculo y la disposición en Calc requieren la comprobación manual indicada en `docs/revision-xlsx.md`; no se presenta esa comprobación como ejecutada. En PPTX falta evidencia de apertura visual en Impress según la propia guía. Los PR originales #923–#925 no se usan como prueba por sí solos de que cada alcance original esté terminado.

## Documento con formato mientras se escribe

`DocumentEditor.svelte` sustituye al `textarea` por un editor propio, sin dependencias, sobre `contenteditable`. El riesgo de estos editores es convertir Markdown en HTML y volver; aquí no se convierte nada:

- **El Markdown es la única fuente de verdad.** `document-format.ts` solo dice qué tramos son título, negrita o signo, con posiciones sobre el texto. En pantalla están todas las letras, signos incluidos, ocultos por estilo salvo en la línea del cursor: el `textContent` del editor es el Markdown, byte a byte. Comentarios, propuestas, historial y exportación usan las posiciones de siempre.
- **Los cambios los hace el modelo.** `document-editor.ts` intercepta `beforeinput` y lo traduce a «sustituir este tramo». El navegador pone el cursor, la selección, el corrector y la composición; al terminar una composición se aplica dónde empezó y lo que se confirmó, porque los motores se llevan saltos de línea al componer en líneas vacías.
- **Las propuestas del bot se ven en el texto sin ser texto.** `document-suggestion.ts` las pinta en elementos con «shadow DOM», que no cuentan en `textContent`. Se enseñan con su formato y sin signos; lo que así no se nota (pasar a negrita, cambiar de nivel, a dónde lleva un enlace, otros signos, letras ocultas) lo dice una nota junto a los botones (`format-changes.ts`).
- **La respuesta a «Pedir un cambio al bot» vuelve como propuesta.** El mensaje lleva una referencia; se busca el último mensaje de la persona que la contiene y la respuesta que el daemon enlaza a él (`in_reply_to`). Traerla, enviarla y aceptarla son siempre acciones de la persona.
- **Se descartó pintar formato bajo un `textarea`:** todas sus líneas miden lo mismo, así que no admite títulos grandes ni tablas.

Pruebas: `document-format.test.ts` (textos difíciles y al azar, y las mismas reglas de énfasis y enlaces que `markdown.ts`) y `document-formatted.browser.ts` (teclas al azar con un `textarea` como árbitro, IME, pegar, deshacer y menú de la selección).

## Criterios de aceptación de #1248

| Criterio | Estado | Evidencia comprobable / pendiente |
| --- | --- | --- |
| Cortes 1–3: crear un documento, comentar dos fragmentos, editar un párrafo y enviar una propuesta; el bot recibe un mensaje único estructurado; la propuesta se marca y se puede aceptar parcialmente; pruebas con motor `fake`. | hecho | `apps/desktop/tests/document-editor-web.browser.ts` (#1527) comprueba el recorrido completo: crear, dos comentarios, editar, un solo envío, aceptar en parte y volver atrás. |
| Nada sale del equipo salvo el mensaje al bot de la propia conversación. | hecho | `apps/desktop/tests/document-editor-web.browser.ts` (#1527) comprueba que solo se envía el mensaje al canal de origen y que no se pide nada a otros orígenes. |
| Funciona con teclado. | hecho | `apps/desktop/tests/document-editor-web.browser.ts` (#1527) cubre el recorrido completo del editor con teclado. |
| Funciona en la versión web. | hecho | `apps/desktop/tests/document-editor-web.browser.ts` (#1527) ejecuta el recorrido completo en la versión web. |
| Corte 4: hojas editables con comentarios por celda o rango y guardado XLSX con fórmulas. | hecho | `apps/desktop/tests/spreadsheet-draft.test.ts` cubre edición, comentarios, serialización XLSX y gráficos. `apps/desktop/tests/spreadsheet-draft.browser.ts` (#1518) acredita la aceptación por celda. |
| Corte 5: exportar el documento revisado a DOCX/PDF y presentaciones. | hecho | La exportación DOCX/PDF y PPTX tiene la evidencia descrita arriba. `apps/desktop/tests/presentation-draft.browser.ts` cubre navegación por teclado y disposición a 480 px, ya integrada en #1530. |

El trabajo de este documento enlaza la issue paraguas como **Refs: #1248**; no declara cerrado el plan ni la issue.

## Asignación sugerida

El corte 1 es una pieza acotada para un programador con experiencia Svelte y pruebas de escritorio/web. Coordi indica que Fragua y Yunque están libres en este momento; recomendar **Yunque** para el corte 1 por continuidad con el flujo de documentos, dejando a Coordi la asignación final y sin asumir disponibilidad futura. La recomendación no atribuye a esa persona trabajo de DOCX/XLSX/PPTX.
