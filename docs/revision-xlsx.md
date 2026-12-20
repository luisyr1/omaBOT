# Revisión de libros XLSX de campaña

Para validar la exportación con una hoja de cálculo, usa datos ficticios con columnas
`Impresiones,Clics,Conversiones,Gasto,Ingresos` y la fila `1000,40,4,80,240`.

1. Genera un libro nuevo con la operación `export_csv_xlsx` y abre o descarga la
   versión XLSX creada en Biblioteca.
2. Ábrela en LibreOffice Calc y permite el recálculo si se solicita. En **Cálculos**
   comprueba CTR `4 %`, CPA `20 €` y ROAS `3x`.
3. En **Origen**, cambia Gasto de `80` a `100`. Comprueba que CPA pasa a `25 €` y
   ROAS a `2,4x`; CTR sigue en `4 %`.
4. Guarda una copia de revisión, cierra y vuelve a abrirla para confirmar que los
   valores recalculados se conservan. El CSV usado como entrada no se modifica.

La prueba `synthetic_campaign_formulas_reference_source_ranges_and_match_examples`
calcula en Rust los valores de ejemplo y comprueba las fórmulas y rangos de origen
exportados; no evalúa los resultados del XLSX. No se adjunta una captura visual; el
recálculo real, la disposición y el ajuste de impresión se revisan siguiendo estos
pasos en Calc.
