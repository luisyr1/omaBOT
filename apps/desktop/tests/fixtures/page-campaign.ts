// Ejemplo Invierno de #917 y variantes ficticias para las revisiones posteriores.
export function campaignPage(impressions = '1.000', clicks = '40', rate = '4,00', metadata = 'Fuente: ventas.csv, fila 2. Fecha: 2026-01-01. Unidad: impresiones y clics.') {
  return [
    '# Campaña Invierno',
    metadata,
    '',
    '| Métrica | Valor | Unidad |',
    '| --- | ---: | --- |',
    `| Impresiones | ${impressions} | impresiones |`,
    `| Clics | ${clicks} | clics |`,
    `| Tasa de clics | ${rate} | % |`,
    '| Dato hostil | <img src=x onerror=alert(1)> | texto |',
    '',
    '<script>alert(1)</script>',
  ].join('\n');
}
