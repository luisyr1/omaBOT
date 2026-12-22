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

## Revisar la selección de plantilla

En la pantalla **Revisión del documento**, pulsa **Exportar con plantilla…**. El diálogo
muestra el título, la revisión, una muestra del borrador y las secciones/pie de la
plantilla elegida. Cambiar entre **Informe** y **Resumen ejecutivo** actualiza esa
vista previa. **Cancelar** cierra el diálogo sin exportar ni crear archivos. En éxito,
la pantalla confirma que DOCX y PDF se guardaron y ofrece **Abrir DOCX** y **Abrir PDF**.
Si falla la conversión PDF o su guardado, el DOCX queda en la Biblioteca, la pantalla
muestra «DOCX de la revisión N guardado con «plantilla» en la Biblioteca; no se generó
el PDF.» y ofrece **Abrir DOCX**; no presenta la exportación como pareja completa.
La vista previa es una previsualización textual de estructura, no una imagen paginada
de los documentos finales. No se incluye captura: para la comprobación visual hay que
mirar **Revisión del documento** y verificar el aviso anterior y el botón **Abrir DOCX**.

Pruebas automáticas:

- `docx_is_a_valid_stored_zip_with_expected_report_content` comprueba en DOCX el título
  con revisión, el encabezado largo, acentos, importes, las 60 filas de la tabla y los
  tres enlaces de cita permitidos.
- `pdf_keeps_long_report_table_and_three_allowed_citations_across_pages` comprueba en
  PDF el mismo tipo de muestra, que llega a dos páginas, conserva las citas y que las
  líneas quedan dentro de los márgenes imprimibles.
- `la interfaz prepara exportaciones con orígenes permitidos, comentarios solo para DOCX`
  comprueba que DOCX y PDF se preparan desde el mismo título, revisión, Markdown, citas
  y orígenes permitidos.
- `DocumentDraft: edición, ancla, envío único y eco fake con teclado en web` verifica
  que la vista previa cambia al elegir plantilla, que cancelar no exporta y que la
  confirmación usa la misma revisión y contenido del borrador para el par.

La edición y guardado de una celda en Writer, así como la inspección visual de la
paginación y los solapes del PDF, son comprobaciones manuales. No quedan verificadas
por las pruebas automáticas; hay que completar el recorrido descrito arriba en un
escritorio con LibreOffice.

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
