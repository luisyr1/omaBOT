# Borrador y exportación de presentaciones

En **Canales → Páginas del canal → Herramientas → Probar borrador de presentación** se abre un ejemplo ficticio de cinco diapositivas. Se pueden reordenar, editar los títulos, textos y notas, ver una muestra 16:9 y descargar `resultados-campana-ejemplo.pptx`. El PPTX contiene formas de texto y notas editables, y un gráfico de columnas OOXML nativo en Resultados. El gráfico compara CTR (4 %) y conversión por clic (10 %) y se vincula a una hoja de datos incrustada con numeradores, denominadores y cifras de origen. La tabla se incluye para abrirla con **Editar datos** en PowerPoint o LibreOffice; todavía no se ha verificado allí que editar una celda actualice el gráfico.

## Cobertura automatizada de #925

La cobertura descrita aquí corresponde al exportador PPTX del daemon. Las pruebas inspeccionan contenido OOXML y datos ZIP; no demuestran cómo renderiza un programa de presentaciones ni la vista previa de la aplicación.

Las 14 pruebas citadas existen: `ajusta_titulos_largos_y_conserva_acentos_y_valores_ausentes` y `exporta_pptx_valido_a_biblioteca_y_conserva_versiones_anteriores` están en `crates/omabotd/tests/pptx_export.rs`; las otras doce están en `crates/omabotd/tests/pptx_parts.rs`.

| Criterio de aceptación | Evidencia automatizada | Pendiente |
| --- | --- | --- |
| Cifras, unidades y notas reproducen datos y procedencia; hipótesis identificadas | `exporta_pptx_valido_a_biblioteca_y_conserva_versiones_anteriores` (`crates/omabotd/tests/pptx_export.rs`) verifica cifras numéricas `12.5` y `8.25` del gráfico y del libro incrustado. `el_grafico_nativo_incluye_datos_y_libro_editable` (`crates/omabotd/tests/pptx_parts.rs`) comprueba cifras, fuente y periodo en el libro. `la_diapo_resultados_tiene_una_tabla_unica_con_fuente_y_periodo` (`crates/omabotd/tests/pptx_parts.rs`) comprueba valores con unidades y fuente/periodo en la diapositiva. `exporta_cinco_secciones_editables_con_notas_fuentes_y_formato_16_9` (`crates/omabotd/tests/pptx_parts.rs`) verifica en las notas la fuente, periodo e hipótesis. | No se contrasta el ejemplo real de #917 (impresiones, clics, conversiones, gasto e ingresos) ni se demuestra una asociación cifra por cifra con ese conjunto y periodo. Las pruebas usan datos ficticios. |
| Títulos, texto y datos del gráfico editables en una aplicación compatible; no una sola imagen | `exporta_cinco_secciones_editables_con_notas_fuentes_y_formato_16_9` (`crates/omabotd/tests/pptx_parts.rs`) comprueba elementos de forma `<p:sp>` en las cinco diapositivas. `el_grafico_nativo_incluye_datos_y_libro_editable` (`crates/omabotd/tests/pptx_parts.rs`) comprueba gráfico OOXML, relación al libro incrustado y celdas del libro. | No se abre el archivo en PowerPoint/LibreOffice para verificar edición efectiva de títulos, texto o datos. La inspección estructural no demuestra compatibilidad de interfaz. |
| Renderizado 16:9 con títulos largos, acentos y ausentes; contraste, fuentes sustitutas, lienzo y solapes | `exporta_cinco_secciones_editables_con_notas_fuentes_y_formato_16_9` (`crates/omabotd/tests/pptx_parts.rs`) comprueba dimensiones 16:9. `ajusta_titulos_largos_y_conserva_acentos_y_valores_ausentes` (`crates/omabotd/tests/pptx_export.rs`) comprueba texto acentuado, ajuste de un título largo y valor ausente. `el_grafico_queda_bajo_la_tabla_en_su_altura_maxima` (`crates/omabotd/tests/pptx_parts.rs`) comprueba posiciones OOXML del gráfico con ocho métricas. `la_cabecera_de_tabla_fija_texto_oscuro_legible` (`crates/omabotd/tests/pptx_parts.rs`) comprueba el color de texto especificado para las cabeceras. | No hay prueba del renderizado visual, contraste percibido, sustitución de fuentes, elementos fuera del lienzo ni solapes reales. Las coordenadas/cadenas OOXML no acreditan esos resultados en una aplicación. |
| Regeneración por sección conserva diapositivas aprobadas; sin imágenes remotas ni mezcla de marca | `exporta_pptx_valido_a_biblioteca_y_conserva_versiones_anteriores` (`crates/omabotd/tests/pptx_export.rs`) comprueba que una segunda exportación guarda otra versión y conserva intactos los bytes de la primera. `exporta_cinco_secciones_editables_con_notas_fuentes_y_formato_16_9` (`crates/omabotd/tests/pptx_parts.rs`) comprueba que el contenido de diapositivas no incluye URLs HTTPS. | En el exportador del daemon, el test solo cubre versiones completas; la conservación de lo aprobado vive en el borrador de la aplicación (abajo). No se verifica ausencia de mezcla de marca ni se prueba el uso de material autorizado para un canal. |

Otros casos cubiertos en `crates/omabotd/tests/pptx_parts.rs`: `respeta_el_guion_reordenado_y_escapa_texto_xml` comprueba orden y escape XML; `rechaza_guiones_duplicados_o_incompletos` rechaza guiones inválidos; `relaciones_de_presentacion_tienen_un_solo_elemento_raiz_cerrado` comprueba el cierre de relaciones; `elimina_caracteres_no_permitidos_por_xml_10_sin_perder_acentos`, `un_valor_ausente_muestra_sin_dato_sin_unidad` y `convierte_numeros_localizados_y_omite_metricas_textuales` cubren saneamiento, ausentes y conversión numérica; `la_serie_del_grafico_tiene_relleno_explicito_para_barras_y_leyenda` comprueba el relleno explícito de la serie.

Estas pruebas no son evidencia de revisión visual. La revisión manual en Impress sigue pendiente.

## Diapositivas aprobadas

El borrador de la aplicación guarda, por identificador de diapositiva, una copia de lo aprobado
(`apps/desktop/src/lib/slide-approval.ts`; decisión en
[aprobacion-secciones-presentacion.md](aprobacion-secciones-presentacion.md)). «Exportar lo aprobado» pasa
esas copias al constructor de siempre y descarga `resultados-campana-ejemplo-aprobada.pptx`; se niega si falta
alguna. Conserva texto, datos y notas; ni el aspecto ni los bytes están garantizados.

Lo comprueban `apps/desktop/tests/slide-approval.test.ts` (incluidas 400 secuencias al azar de editar,
reordenar, proponer, aceptar, deshacer y reabrir, también con la versión anterior de la aplicación) y
`apps/desktop/tests/slide-approval.browser.ts`, con el componente real.

## Revisión manual

Para revisar la interfaz, abre una página de canal en la aplicación de escritorio y, en **Herramientas**, pulsa **Probar borrador de presentación**. Comprueba en la pantalla la vista del gráfico, sus tasas, la unidad y la fuente; después descarga el PPTX y revisa la diapositiva **Resultados**, sus notas y **Editar datos** del gráfico en PowerPoint o LibreOffice. La muestra mantiene el lienzo 16:9 y usa datos sintéticos, sin datos personales ni imágenes remotas.

La regresión `el ejemplo #917 vincula cada tasa con cifras, unidad, fuente y periodo en gráfico, hoja y notas` (`apps/desktop/tests/presentation-draft.test.ts`) comprueba que las dos categorías y porcentajes del gráfico enlazan con filas del libro incrustado; verifica por fila numeradores, denominadores, las cinco cifras de origen y la fuente/periodo, y contrasta esos datos con las notas y el texto de Resultados. Es una comprobación OOXML; no afirma que Impress permita editar el gráfico ni que el diseño se vea bien.

El gráfico de muestra reutiliza las cifras de aceptación sintéticas de #917: 1.000 impresiones, 40 clics y 4 conversiones (CTR 4 % y conversión por clic 10 %). La tabla también conserva 80 EUR de gasto y 240 EUR de ingresos. Esta muestra de escritorio identifica su propia fuente como `CSV sintético #917`, fila 2, periodo abril de 2026; no comparte el periodo del ejemplo de la CLI de #917, que usa `ventas.csv`, campaña Invierno, fila 2 y fecha 2026-01-01. El libro editable incrustado conserva por fila el resultado, el valor numérico (si existe), la fuente y el periodo; así la procedencia sigue junto al dato cuando se abre **Editar datos**. No importa ni queda vinculado a un informe real, a una fuente externa o a cambios posteriores; tampoco ofrece estilos de marca ni permite editar sus datos desde el borrador antes de exportar. La hipótesis se declara en las notas. El borrador local y sus controles de comentarios siguen su flujo existente de #1302; editar no envía cambios al chat. El paquete incrusta una hoja de cálculo mediante el ZIP sin compresión compartido; no añade dependencias.

### Intentos de render headless en LibreOffice

La primera conversión, documentada en #1712, usó `--convert-to pdf` desde `apps/desktop` y un perfil aislado. Terminó con código 1 sin PDF. Se repitió por una ruta distinta: Node exportó el borrador de ejemplo a un directorio temporal privado; LibreOffice se ejecutó desde ese directorio, con filtro explícito `pdf:impress_pdf_Export`, `--headless` y un perfil nuevo. En LibreOffice 26.8.3.1 la conversión volvió a terminar con código 1 y no creó salida. `unzip -t` sí confirmó la integridad del PPTX. El fallo no permite concluir que el render sea correcto ni defectuoso; deja pendiente la revisión visual en Impress.

Reproducción desde la raíz del repositorio (Node 26.13.1; no abre una sesión de escritorio). El título de Resultados se alarga con acentos y el texto secundario incluye un valor ausente; las demás cifras corresponden a la muestra sintética #917. No se guarda ningún archivo del intento en el repositorio.

```sh
set -eu
evidence_dir="$(mktemp -d /tmp/omabot-impress-925-XXXXXX)"
printf 'Evidencia temporal: %s\n' "$evidence_dir"
export EVIDENCE_DIR="$evidence_dir"
node --input-type=module -e "import { createPresentationDraft } from './apps/desktop/src/lib/presentation-draft.ts'; import { serializePptx } from './apps/desktop/src/lib/presentation-pptx.ts'; import { writeFileSync, mkdirSync } from 'node:fs'; const d=createPresentationDraft(); d.slides[1].title='Resultados de campaña con títulos largos y acentos: conversión y revisión'; d.slides[1].elements[1].text='Visitas únicas: Sin dato'; const out=process.env.EVIDENCE_DIR; for (const dir of ['entrada','perfil','salida']) mkdirSync(out+'/'+dir,{mode:0o700}); writeFileSync(out+'/entrada/muestra-real-925.pptx',serializePptx(d),{flag:'wx',mode:0o600});"
unzip -t "$evidence_dir/entrada/muestra-real-925.pptx"
pdf="$evidence_dir/salida/muestra-real-925.pdf"
if (cd "$evidence_dir" && libreoffice -env:UserInstallation="file://$evidence_dir/perfil" --headless --convert-to pdf:impress_pdf_Export --outdir "$evidence_dir/salida" "$evidence_dir/entrada/muestra-real-925.pptx"); then
  libreoffice_status=0
else
  libreoffice_status=$?
fi
printf 'libreoffice_exit=%s\n' "$libreoffice_status"
if [ -s "$pdf" ]; then
  printf 'PDF generado: %s (%s bytes)\n' "$pdf" "$(stat -c '%s' "$pdf")"
else
  printf 'No se generó un PDF con contenido: %s\n' "$pdf"
fi
```

La salida estática puede inspeccionarse separadamente con `unzip -p`: `ppt/presentation.xml` declara `cx="12192000" cy="6858000" type="screen16x9"`; `ppt/slides/slide2.xml` conserva el título acentuado, «Visitas únicas: Sin dato» y el marco `c:chart`; el libro incrustado está en `ppt/embeddings/workbook.xlsx`. Esto demuestra contenido, dimensiones declaradas y estructura OOXML, no el render, la ausencia de recortes/solapes ni la edición efectiva. Editar una celda y comprobar que el gráfico se actualiza sigue sin verificarse: sin conversión o apertura de Impress no hay evidencia de esa interacción. Una comprobación manual futura debe cambiar una celda sintética en **Editar datos**, observar el cambio de la gráfica y cerrar descartando cambios.
