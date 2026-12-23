# Revisión de libros XLSX de campaña

Para validar la exportación con una hoja de cálculo, usa datos ficticios con columnas
`Impresiones,Clics,Conversiones,Gasto,Ingresos` y la fila `1000,40,4,80,240`.

1. Genera un libro nuevo con la operación `export_csv_xlsx` y abre o descarga la
   versión XLSX creada en Biblioteca.
2. Ábrela en LibreOffice Calc y permite el recálculo si se solicita. **Cálculos**
   contiene las fórmulas de las métricas; **Resumen** muestra esas métricas mediante
   referencias a Cálculos. El XLSX lleva valores iniciales guardados para ambas hojas,
   pero esos valores no demuestran que Calc haya recalculado. Tras recalcular, comprueba
   en Cálculos y Resumen CTR `4 %`, CPA `20 €` y ROAS `3x`.
3. En **Origen**, cambia Gasto de `80` a `100`. Comprueba que CPA pasa a `25 €` y
   ROAS a `2,4x`; CTR sigue en `4 %`.
4. Guarda una copia de revisión, cierra y vuelve a abrirla para confirmar que los
   valores recalculados se conservan. El CSV usado como entrada no se modifica.

Si el denominador de una métrica es cero, la fórmula devuelve una celda vacía en
Cálculos y Resumen. La prueba `synthetic_campaign_formulas_reference_source_ranges_and_match_examples`
calcula en Rust los valores de ejemplo y comprueba las fórmulas y rangos de origen
exportados; no evalúa los resultados del XLSX. La prueba
`exports_csv_as_inert_xlsx_and_saves_each_export_as_a_library_version` comprueba la
estructura exportada y sus hojas, pero tampoco calcula fórmulas. No se adjunta una captura visual; el
recálculo real, la disposición y el ajuste de impresión se revisan siguiendo estos
pasos en Calc.

La prueba de integración opcional `libreoffice_recalculates_metrics_in_the_generated_xlsx`
genera un libro con gasto 80, lo abre con LibreOffice y comprueba en un PDF que aparecen
CTR `4,00 %`, CPA `20,00 €` y ROAS `3,00x`. Después edita `Origen!D2` a 100 mediante
LibreOffice UNO, guarda el mismo libro y comprueba que CPA pasa a `25,00 €` y ROAS a
`2,40x`, mientras CTR se mantiene en `4,00 %`.

Para ejecutarla hacen falta LibreOffice, el módulo Python UNO disponible para `python3`
y `pdftotext` en `PATH`:

Último resultado: superada el 22 de diciembre de 2026 en local, con LibreOffice sin ventana y un
perfil temporal. No comprueba el aspecto de la vista de impresión, que se revisa a mano.

```sh
cargo test -p omabotd --test office_export libreoffice_recalculates_metrics_in_the_generated_xlsx -- --ignored --nocapture
```
