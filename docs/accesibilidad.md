# Accesibilidad: teclado y permisos

Esta guía describe lo que permiten los componentes en el código consultado. No sustituye una comprobación con la app abierta y un lector de pantalla.

## Enviar un mensaje con el teclado

1. Pulsa `Tab` hasta el campo «Mensaje para …». Su etiqueta está asociada al `textarea` mediante `label for="msg"`, aunque se oculta visualmente con la clase `sr`; el campo conserva un borrador al escribir. (`apps/desktop/src/lib/Chat.svelte`, líneas 1292–1317.)
2. Escribe el mensaje. Si aparece la lista de menciones, el `textarea` la referencia con `aria-controls` y expone la opción activa con `aria-activedescendant`; ambas referencias solo aparecen mientras hay opciones. No usa `aria-expanded`. Usa `Flecha abajo` o `Flecha arriba` para moverte y `Enter` o `Tab` para insertar la mención. `Escape` cierra la lista. (`Chat.svelte`, líneas 620–637 y 1326–1336.)
3. Sin una mención abierta, pulsa `Enter` para enviar. `Mayús+Enter` deja una línea nueva; si el método de composición del teclado (IME) está componiendo texto, `Enter` no envía. (`Chat.svelte`, líneas 649–653.)
4. Cuando `chooseMode` está activo, el botón del formulario se llama «Encolar»; en los demás casos se llama «Enviar». No depende simplemente de que haya otro turno ocupado. Ambos botones de icono de adjuntar y parar también tienen nombre accesible. (`Chat.svelte`, líneas 1345–1387.)

## Aprobar una petición de permiso con el teclado

1. Pulsa `Tab` hasta la lista «Pendientes». Es una lista con nombre y foco de teclado. (`apps/desktop/src/lib/InboxView.svelte`, líneas 380–385.)
2. Pulsa `Flecha abajo` o `Flecha arriba` para cambiar la petición seleccionada. El foco permanece en la lista y una región `aria-live` anuncia la posición y el resumen del elemento seleccionado. (`InboxView.svelte`, líneas 263–277 y 382–397.)
3. Comprueba si la acción corresponde a una petición o a un grupo. Para una petición individual, pulsa `a` para aprobar; el botón de la tarjeta puede llamarse «Aprobar» o «Aprobar esta», según la petición. En una agrupación aprobable también aparece «Aprobar las N», que actúa sobre el grupo. Si el foco está en el botón adecuado, usa `Enter` o `Espacio` para activarlo. (`InboxView.svelte`, líneas 280–318 y 484–509.)
4. Para una concesión temporal que la petición permita, el botón «Permitir para esta sesión» aparece aparte; la tecla `s` la aplica a la selección. (`InboxView.svelte`, líneas 298–305 y 507–509.)

Entre una decisión y la siguiente hay medio segundo de margen, con ratón y con teclado, y también cuando
una petición aparece justo bajo el puntero. No depende del doble clic del sistema. Si una pulsación no
cuenta por eso, un aviso breve lo dice sin mover el foco (`decision-guard.ts`).

## Comprobado leyendo el código

- El campo del chat tiene una etiqueta asociada accesible, oculta visualmente, y el envío no depende solo de pulsar un icono.
- Las menciones se pueden recorrer con flechas; `Enter` y `Tab` insertan la opción activa. El textbox relaciona por atributos la lista y la opción activa solo cuando la lista está abierta; esa relación no demuestra que un lector de pantalla la anuncie. Si no hay una mención abierta, `Enter` envía y `Mayús+Enter` conserva el uso habitual de salto de línea.
- La lista de pendientes se puede enfocar, recorrer y activar con teclado. El código mantiene una selección y anuncia los cambios mediante una región viva.
- Los estados de la mascota proceden del tipo `BotState`; `STATE_LABELS` los traduce y `Mascot.svelte` incluye la etiqueta del estado en el nombre del SVG. La nueva prueba comprueba que no haya etiquetas vacías o repetidas y que los botones de icono del formulario tengan `aria-label`.
- La prueba es estática y no monta Svelte en un navegador: comprueba las etiquetas y el marcado fuente, no el árbol de accesibilidad que expone una combinación real de app, sistema operativo y lector.

## Pendiente de probar con la app abierta

- Recorrer el chat solo con `Tab`, escribir y enviar con `Enter`; verificar con un lector de pantalla que se anuncian el campo, el botón encolado/enviar y el resultado del envío.
- Escribir una mención, recorrerla con flechas y confirmar que el lector anuncia la opción seleccionada antes de insertarla.
- Recorrer «Pendientes», aprobar una petición ficticia con `a` y con el botón; comprobar que el foco se mantiene y que se anuncia el cambio de la lista.
- Repetir con una petición que permita «Permitir para esta sesión» y confirmar que se entiende la diferencia frente a una aprobación normal.
- Revisar orden de foco y visibilidad del foco con aumento de texto, contraste alto y los lectores de pantalla disponibles en los sistemas compatibles.

Los hallazgos de marcado están corregidos: el compositor relaciona el estado y la opción activa del autocompletado, y las instrucciones de teclado se conservan en un nodo oculto usado como descripción de «Pendientes», mientras que la copia visual queda fuera del árbol accesible. Esto evita que el nodo descriptivo se recorra por separado; las pruebas inspeccionan el marcado fuente y no demuestran cómo lo anuncia un lector de pantalla ni que el texto se lea una sola vez.

La validación con la app abierta y un lector de pantalla real sigue pendiente, incluida la comprobación de las menciones y de las instrucciones al enfocar «Pendientes».
