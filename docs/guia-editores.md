# Guía de documentos, hojas, presentaciones y campañas

Todo empieza en el mismo sitio: abre un canal y pulsa el icono «Páginas», arriba en la
conversación. Verás lo que los bots han publicado en ese canal. Nada de lo que edites o
comentes sale de ahí hasta que pulses un botón que diga «Enviar».

Todo se puede usar solo con el teclado: Tab avanza, Mayús+Tab retrocede e Intro o Espacio
activan el botón. Los editores caben en una ventana de 480 px.

## Revisar un documento

1. En «Páginas», abre el documento y pulsa «Revisar». Para empezar uno desde cero, pulsa
   «Crear borrador Markdown».
2. Edita el texto: ves los títulos, la negrita, las listas y las tablas ya con su forma. Los
   signos de Markdown (`#`, `**`) solo asoman en la línea donde escribes. «Leer» enseña el
   documento limpio y «Escribir» vuelve a editarlo.
3. Al seleccionar un texto aparece un menú: «Comentar» lo anota al margen y «Pedir un cambio al
   bot» deja tu petición escrita en el chat, sin enviarla. También puedes escribir la nota en el
   margen y pulsar «Comentar selección». Cuando hayas enviado una petición y el bot conteste,
   vuelve al documento y pulsa «Traer la respuesta». Si ese fragmento ha cambiado entretanto, te
   lo dice y no lo aplica. No borres la referencia del mensaje: sirve para encontrar la respuesta.
4. Pulsa «Enviar cambios al chat». El bot recibe un solo mensaje con tus cambios y comentarios.
5. Cuando conteste, pulsa «Traer la respuesta del bot a esta revisión». Cada cambio se ve en su
   sitio, con lo viejo tachado y lo nuevo resaltado: decide con «Aceptar» o «Rechazar».
6. Si te arrepientes, en «Historial del borrador» pulsa «Volver a esta versión». Ctrl+Z deshace lo
   que escribes, pero no un cambio aceptado.

El borrador se guarda solo en este equipo. Si el bot publica una versión nueva de la página, el tuyo
no se pierde: puedes seguir con él, ver la nueva o descartarlo. Si lo tienes abierto en dos ventanas y
escribes en ambas, te pregunta con cuál te quedas y guarda el otro en el historial. Y si no cabe más,
quita versiones antiguas del historial y te lo dice.

| Atajo | Qué hace |
| --- | --- |
| Ctrl+B, Ctrl+I | Negrita, cursiva |
| Ctrl+Alt+1, 2 o 3; Ctrl+Alt+0 | Título; texto normal |
| Ctrl+Mayús+8 | Lista |
| Ctrl+Mayús+K | Enlace (solo `http` o `https`) |
| Ctrl+Alt+M, Ctrl+Alt+P | Comentar la selección, pedir un cambio al bot |
| F8, Mayús+F8 | Cambio propuesto siguiente, anterior |
| Ctrl+F | Buscar en el documento |
| Ctrl+Z, Ctrl+Mayús+Z | Deshacer, rehacer |
| Mayús+Intro | Salto sin seguir la lista |

## Exportar a Word y PDF

En el canal directo con un bot, dentro de la revisión del documento, puedes exportar a PDF
con «Exportar revisión a PDF», o pulsar «Exportar con plantilla…», elegir «Informe» o
«Resumen ejecutivo» y pulsar «Exportar DOCX y PDF». Los archivos se guardan en la Biblioteca.

- Las tablas llevan bordes y sus títulos se repiten en cada página.
- La negrita, la cursiva y el código se ven igual en Word y en PDF.
- Tus comentarios de revisión van en el Word, pero no en el PDF.

## Hojas de cálculo

1. En «Páginas», abre una página que tenga una tabla CSV y pulsa «Revisar hoja».
2. Cambia las celdas. Para comentar, escribe la celda o el rango en «Celda o rango», por
   ejemplo `A1:B3`, añade tu nota y pulsa «Anclar comentario».
3. Pulsa «Enviar cambios al chat» y, cuando el bot conteste, «Traer respuesta del bot a esta
   revisión». También puedes pegar una tabla y pulsar «Revisar propuesta»; lo que pegas no
   se borra aunque no se entienda.
4. Cada cambio se ve en su sitio: la celda enseña lo de antes tachado y debajo lo nuevo; las
   filas que se añaden llevan un `+` y las que se quitan salen tachadas. Decide con ✓ (aceptar)
   o ✕ (rechazar), y pasas al siguiente. La barra de arriba dice por cuál vas («1 de 5»).
   - «Aceptar todo» y «Rechazar todo» enseñan antes la lista de lo que va a cambiar y te piden
     confirmarlo. Antes de aceptar se guarda la hoja en «Historial local».
   - Si has cambiado una celda o una fila después de pedir la propuesta, sale como conflicto: lo
     tuyo no se toca. «Dejar lo mío» lo quita de en medio.
   - Una fórmula se ve como fórmula y, si es sencilla, con su resultado. Si no se puede saber con
     seguridad, lo dice. Nada se ejecuta: un texto que parece una fórmula es solo texto.
   - Si una fila se mueve, las fórmulas que la miran no se ajustan solas; se avisa de cuántas son.
5. «Restaurar revisión» recupera una versión anterior y «Descargar XLSX» crea una copia para
   Excel o LibreOffice. Las celdas que empiezan por `=` se guardan como texto, salvo que
   actives «Guardar fórmulas».

| Atajo | Qué hace |
| --- | --- |
| F8, Mayús+F8 | Cambio propuesto siguiente, anterior (también en las presentaciones) |
| Tab, y luego Intro | Del cambio a su ✓ o su ✕, y decidir |
| Escape | Del cambio a su celda; en «Aceptar todo», cancelar |
| Intro, Mayús+Intro | Celda de abajo, de arriba |

En una hoja de más de 150 filas solo se dibujan las que se ven, para que vaya ligera. Lo que decidas
queda en el borrador; una propuesta a medio decidir se pierde al cerrar la revisión, y puedes volver a
traerla o pegarla. Lo que enviaste sí se recuerda en este equipo hasta que lo decides todo, para saber qué
has cambiado tú después. Si no se sabe qué versión leyó el bot (no la enviaste desde aquí, o enviaste
varias distintas), se avisa y los cambios se aceptan de uno en uno. Vale también para las presentaciones.

## Presentaciones

> Esta pantalla trabaja por ahora con una presentación de ejemplo y cifras ficticias.

En «Páginas», abre «Herramientas» y pulsa «Probar borrador de presentación». Puedes editar títulos, textos y notas,
cambiar el orden con «Reordenar diapositivas» y comentar: elige el texto en «Elemento para
comentar», escribe y pulsa «Añadir comentario».

Si cambias un texto que tenía un comentario, aparece como «Referencia obsoleta» y no se puede
enviar hasta resolverlo: elige un «Nuevo anclaje» o pulsa «Eliminar comentario». «Enviar
revisión al chat» se lo manda al bot y «Descargar PPTX editable» crea el archivo.

**Revisar lo que propone el bot.** Cuando conteste, pulsa «Traer respuesta del bot a esta revisión»
o pega su respuesta y pulsa «Revisar propuesta». El cambio se ve sobre la propia diapositiva
(título, puntos y, debajo, notas), con lo de antes tachado, y se decide igual que en las hojas. La
tira de diapositivas marca cuáles tienen cambios y cuántos; al pulsar una, vas al primero. Las
presentaciones no guardan historial, pero «Deshacer» devuelve la última decisión mientras no cambies
nada más. Si el bot propone otro orden, se avisa y no se aplica.

**Aprobar diapositivas.** Debajo de cada una, «Aprobar» guarda su texto, sus datos y sus notas tal
como están en ese momento. La tira dice cuáles están aprobadas, cuáles no y cuáles cambiaron después.

- Si una aprobada cambia, porque la editas o porque aceptas algo del bot, lo aprobado no se pierde. Ves
  tachado lo aprobado y debajo lo de ahora, y eliges «Aprobar la nueva» o «Volver a la aprobada».
- Los cambios del bot que tocan una aprobada lo dicen antes de aceptarlos, y «Aceptar todo» las nombra.
- Al reordenar, cada aprobación va con su diapositiva. Si se quita una aprobada, puedes recuperarla o
  quitarla también de lo aprobado.
- «Deshacer» devuelve la última decisión mientras no cambies nada más.

«Exportar lo aprobado» crea el archivo solo con las versiones aprobadas, en el orden actual. Si falta
alguna por aprobar, no lo crea: te dice cuáles y te lleva a ellas. «Descargar PPTX editable» sigue
dando el borrador completo, aprobado o no.

Se conserva lo que dice cada diapositiva, no su aspecto exacto: el archivo se dibuja de nuevo al
exportar. Si el diseño de las presentaciones ha cambiado desde que aprobaste, se avisa y la aprobación sigue valiendo.

## Campañas

> Esta pantalla trabaja por ahora con marcas de ejemplo.

En «Páginas», abre «Herramientas» y pulsa «Revisar campaña multicanal». Verás la página, el correo y la publicación
de una misma campaña, y puedes editar cada pieza.

**Cambiar una oferta, un precio o una fecha.** En «Cambio de oferta, precio o fecha», escribe
el valor de «Ahora» tal como aparece en los textos y el «Nuevo», y pulsa «Proponer cambios de
oferta». Se te propone texto solo en las piezas que lo mencionan. En cada una, pulsa «Usar
propuesta» o «Mantener mi texto». Si sigues escribiendo con una propuesta pendiente, se retira
para que no pierdas nada; vuelve a pedirla cuando termines.

**Avisos de revisión.** Cada pieza avisa si escribes una cifra que no viene de la ficha de la
marca, si usas una palabra prohibida o si falta la audiencia, la llamada a la acción o un
enlace válido. Son avisos: no cambian tu texto ni te impiden copiarlo.
