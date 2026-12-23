# Diseño acotado: conservar diapositivas aprobadas

## Decisión tomada (22 de diciembre de 2026)

Se hace la **opción A**, en el borrador de la aplicación de escritorio:

1. Basta con conservar el contenido: texto, datos y notas. No se promete identidad visual ni binaria.
2. «Exportar lo aprobado» se niega si alguna diapositiva no tiene versión aprobada, y dice cuáles. El borrador
   completo se sigue exportando aparte, sin presentarse como aprobado.
3. Un cambio de diseño no invalida aprobaciones; se avisa de que el aspecto cambia.
4. El PPTX se genera entero con el constructor actual. No se copian fragmentos OOXML.

Cómo queda, y en qué se aparta de la propuesta de abajo:

- `PresentationDraft.approved` es opcional: una copia por identificador de diapositiva con su contenido, los datos del
  gráfico si lo lleva, las que iban delante y el diseño con que se aprobó (`DECK_LOOK`). Sin aprobaciones, lo guardado
  tiene la misma forma que antes.
- No hay número de revisión ni huella: que una diapositiva esté aprobada o haya cambiado se calcula comparando con su
  copia. Si vuelve a decir lo mismo, vuelve a estar aprobada.
- Una diapositiva con cambios posteriores se exporta en su versión aprobada, y se dice. Una aprobada que se quita del
  borrador bloquea la exportación hasta que la persona la recupera o la quita también de lo aprobado.
- La versión anterior de la aplicación abre el borrador, pero al guardarlo omite `approved`. Por eso hay una copia en
  `<clave>:aprobadas`, que solo se usa si el borrador guardado ha perdido lo suyo. El borrador va primero: si no cabe, la
  copia le cede el sitio, salvo que sea lo único que queda de lo aprobado.
- Si dos ventanas chocan y la persona elige una, se queda también con las aprobaciones de esa; las de la otra se
  pierden con ella, como dice el aviso.
- Al enviar una revisión, el mensaje dice al bot qué diapositivas están aprobadas (`approved_slides`). Es una petición, no
  una garantía: lo que las protege es la copia.

Fuera de este corte: manifiesto en la Biblioteca y aprobación en el exportador del daemon. El editor tampoco tiene botones para
duplicar, añadir o quitar diapositivas; hoy eso solo llega por propuestas del bot. Una copia con otro identificador no nace aprobada.

Lo que sigue es el análisis previo, tal como se escribió.

## Alcance y evidencia actual

Este documento describe opciones para la pendiente de #925. No cambia el modelo ni el protocolo. Los hechos siguientes se comprobaron en `main` (`562a0e8a`), que ya integra los PR #1252, #1267, #1272, #1302, #1308, #1311, #1327 y #1403.

- `apps/desktop/src/lib/presentation-draft.ts` representa un borrador de cinco diapositivas con IDs de ejemplo, comentarios ligados a diapositiva y elemento y detección de comentarios obsoletos. No tiene secciones versionadas ni aprobación persistente.
- `crates/omabot-proto::PptxPresentation` transporta el contenido completo por campos, sin ID de sección, revisión o aprobación. `crates/omabotd/src/hub/pptx_export.rs` transforma ese objeto y el orden en una presentación completa.
- `crates/omabotd/src/hub/pptx.rs` genera las partes OOXML desde cero. El paquete contiene relaciones, diapositivas, notas y, para Resultados, gráfico y libro incrustado.
- `office_export::save_version` crea nombres nuevos (`-v2`, etc.) en la Biblioteca. Conserva los archivos anteriores, pero no registra relación semántica entre sus diapositivas ni decide qué contenido está aprobado.
- Las pruebas existentes (`apps/desktop/tests/presentation-draft.test.ts`, `crates/omabotd/tests/pptx_parts.rs`, `pptx_export.rs`) verifican estructura ZIP/OOXML, datos, relaciones y versiones completas; aún no verifican aprobación por sección ni ensamblado mixto.

Por tanto, “versión” hoy significa archivo completo e inmutable de Biblioteca; no una colección de revisiones aprobadas por sección. La propuesta siguiente es diseño, no comportamiento existente.

## Modelo mínimo propuesto

Una presentación lógica tiene un ID estable. Cada sección tiene un ID estable, una revisión entera creciente y una referencia a su última revisión aprobada. Aprobar fija una instantánea inmutable de contenido y notas de esa sección, más la revisión de origen y una huella de contenido. Regenerar una sección crea una revisión nueva en borrador y no altera la aprobación previa; solo una aprobación explícita mueve su referencia aprobada. Cambios globales de tema o diseño deben declararse como cambio de todas las secciones afectadas, no sobrescribirlas silenciosamente.

El ensamblado recibe un manifiesto ordenado de IDs y revisiones aprobadas. Rechaza referencias inexistentes, duplicadas o ya no vigentes. Produce un PPTX completo nuevo en Biblioteca con su manifiesto de origen; las versiones publicadas nunca se editan. Si una sección no tiene aprobación, la exportación debe fallar o marcarla claramente como no aprobada según decisión humana; recomendación: fallar en el ensamblado de “aprobadas” y permitir un borrador completo por el flujo actual.

## Opciones

| Opción | Ensamblado | Coste | Impacto y riesgos |
| --- | --- | --- | --- |
| A. Instantáneas de contenido y regeneración completa | Guardar por sección contenido tipado aprobado; al exportar, combinar instantáneas y volver a generar todo OOXML desde el constructor actual. | Bajo a medio: persistencia/metadatos y selección de revisiones; mantiene un solo escritor OOXML. | Compatible con Biblioteca y el formato actual; cada exportación es un archivo completo nuevo. “Conservar” significa conservar semánticamente texto/datos/notas; geometría y objetos se recrean y pueden cambiar. Tema o cambios del generador pueden alterar la apariencia de diapositivas aprobadas. No satisface conservación binaria/visual estricta.
| B. Fragmentos OOXML aprobados y ensamblado selectivo | Guardar el XML de diapositiva y notas, o un subpaquete de las partes requeridas; al exportar, copiar las partes aprobadas y reconstruir relaciones, índices y partes globales. | Alto: persistencia de fragmentos, grafo de relaciones y migración/versionado del esquema OOXML. | Mayor fidelidad para la diapositiva aprobada, pero relaciones `rId`, gráficos, libros incrustados, temas, layouts, medios y notas pueden colisionar o quedar huérfanos. Aumenta el riesgo de archivos incompatibles con PowerPoint/LibreOffice y el coste de mantenimiento. Biblioteca sigue recibiendo un PPTX final versionado. |
| C. PPTX aprobado completo como artefacto fuente | Conservar el PPTX entero aprobado; para modificar una sección, importar/editar y combinar paquetes. | Muy alto: importar y editar OOXML arbitrario además de combinar paquetes. | Preserva mejor un artefacto completo, pero supera el alcance actual del generador y complica compatibilidad, seguridad de entradas y manejo de objetos externos. No recomendado para este corte. |

## Verificación OOXML propuesta

1. Aprobar A y B, regenerar solo B y ensamblar. Comparar `ppt/slides/slideA.xml` y sus notas con la instantánea aprobada (igualdad byte a byte solo exigible en opción B); verificar que A conserva texto, notas y datos, y B muestra la revisión nueva.
2. Leer el manifiesto del ensamblado: orden, IDs, revisiones y huellas corresponden a las aprobaciones elegidas; guardar dos veces crea dos nombres de Biblioteca y no modifica el primer archivo.
3. Regenerar B sin aprobar: el ensamblado conserva la revisión aprobada previa o rechaza explícitamente la revisión borrador; nunca incorpora el borrador por accidente.
4. Rechazar manifiestos con sección/revisión inexistente, referencia reemplazada, duplicados, orden inválido o huella distinta. Asegurar que un fallo no deja un archivo parcial en Biblioteca.
5. Validar integridad ZIP/CRC y OOXML: cada `r:id` resuelve, cada parte relacionada existe, tipos de contenido concuerdan, IDs de diapositiva son únicos y no quedan partes huérfanas. Para Resultados, comprobar relaciones de chart y workbook, fórmulas/cachés, notas y que los datos sigan alineados.
6. Abrir los casos representativos en PowerPoint y LibreOffice Impress. Las comprobaciones de XML no detectan todos los cambios de renderizado, sustituciones de fuente o diferencias de edición entre aplicaciones.

## Recomendación y decisión pendiente

Recomiendo la opción A para una primera implementación acotada: modelo tipado de aprobación por sección, manifiesto explícito y generación completa mediante el constructor actual. Es compatible con la Biblioteca actual y evita convertir omaBOT en editor OOXML genérico. Debe describirse como conservación de contenido aprobado, no como identidad visual o binaria exacta.

Resuelto arriba. Antes de implementar, la persona debía decidir: (1) si basta conservar contenido/notas o se exige fidelidad visual exacta; (2) qué hacer con una sección sin aprobación; (3) si un cambio de tema invalida todas las aprobaciones; y (4) si aprueba A o acepta el coste OOXML de B.
