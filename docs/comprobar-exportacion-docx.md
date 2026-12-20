# Comprobar el formato DOCX en LibreOffice Writer

## Revisar la pareja DOCX/PDF

1. En un canal directo con un bot, abre una página ficticia en revisión. Usa un título
   largo con acentos, una tabla que ocupe dos páginas y tres citas a orígenes permitidos.
2. Pulsa **Exportar revisión a DOCX y PDF**. La confirmación debe indicar la misma
   revisión para ambos formatos y mostrar los dos nombres guardados en la Biblioteca.
3. Abre el DOCX en Writer, edita una celda y guarda. Confirma que las citas y el texto
   seleccionable siguen presentes. Abre el PDF emparejado y comprueba visualmente la
   paginación, la tabla, los importes y que no haya texto solapado.
4. Si necesitas evidencias compartibles, usa datos ficticios y sanea la captura para
   que no incluya rutas locales ni datos personales.

La prueba automatizada `la interfaz prepara exportaciones con orígenes permitidos,
comentarios solo para DOCX` verifica que los datos preparados para ambas exportaciones
comparten título, revisión, Markdown, citas y orígenes permitidos. La inspección del
aspecto, la paginación y la edición de una celda requiere el recorrido visual en
LibreOffice descrito arriba.

1. Genera un DOCX de un informe con texto como `**negrita**`, `*cursiva*`,
   texto entre acentos graves (código), un enlace Markdown a un origen permitido, una lista con guiones
   y otra numerada.
2. Abre el archivo en LibreOffice Writer.
3. Comprueba visualmente que negrita, cursiva y código se distinguen, que el enlace
   aparece como vínculo y que las listas tienen viñetas y numeración nativas.
4. Guarda una captura saneada si se comparte evidencia; usa un informe ficticio y
   evita nombres, rutas y otros datos personales.

La prueba unitaria `docx_preserves_inline_markdown_and_uses_ooxml_numbering_for_lists`
comprueba las propiedades OOXML, el empaquetado `numbering.xml` y la relación del
enlace permitido.
