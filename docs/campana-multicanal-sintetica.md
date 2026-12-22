# Campaña multicanal sintética (corte de #915)

Primer corte de la issue #915. Es una función local de la app,
`buildBrandCampaign` en `apps/desktop/src/lib/brand-campaign.ts`. Parte de una ficha de marca
versionada y de un lanzamiento, y devuelve tres borradores (página, correo y publicación)
que comparten un identificador de campaña. Todo pasa en memoria, con datos ficticios: no
hay red, credenciales ni proveedores, y no se publica ni envía nada.

## Qué hace

- **Ficha de marca**: público, tono (`formal` o `cercano`), ejemplos aprobados, términos
  excluidos, fuentes, cifras, objetivo, llamada a la acción y enlace de destino. Lleva
  `id` y `version`, y el resultado dice qué ficha y qué versión se usaron.
- **Calendario**: la página sale el día de inicio, el correo al día siguiente y la
  publicación dos días después. Fechas ISO en UTC.
- **Piezas**: cada una lleva canal, fecha propuesta, audiencia, llamada a la acción,
  enlace de destino, título, texto y avisos de revisión.
- **Identificador compartido**: `cmp-<marca>-v<versión>-<lanzamiento>-<fecha>`. El mismo
  lanzamiento con dos marcas, o con dos versiones de la ficha, da identificadores distintos.
- **Cifras sin fuente**: una cifra solo aparece en el texto si su fuente está en la misma
  ficha, y entonces se cita. Si no tiene fuente, o la fuente es de otra marca, no se
  afirma: queda como aviso `unsourced_fact`.
- **Cifras escritas a mano**: cualquier cifra del texto vigente (generado o editado) que
  no sea una cifra con fuente de la ficha, citada tal cual, da un aviso
  `unsourced_figure` con la cifra («500», «30 %»). No cuentan los enlaces, las fechas
  («15 de abril», `2027-04-30`, `15/04`) ni los importes («10 €»): precio y fecha los
  lleva el cambio de oferta. Tampoco cuentan el lanzamiento del encargo vigente ni el
  nombre de la marca, solo si aparecen completos tal cual («Primavera 2027», «Norte 360»):
  una cifra suelta igual («2027 clientes») sigue avisando. Es una regla deliberadamente amplia: prefiere avisar de más
  (un año suelto, por ejemplo) a dejar pasar una cifra como hecho.
- **Metadatos completos**: si la pieza no tiene audiencia, llamada a la acción o un
  destino web válido (`http` o `https`), se añade un aviso `missing_metadata` con el campo.
- **Procedencia**: `citedSources` devuelve las fuentes de la ficha cuya cifra cita el texto
  vigente de la pieza; si la persona borra la cifra, la fuente deja de figurar.
- **Términos excluidos**: si algún campo visible de la pieza (título, texto, audiencia,
  llamada a la acción o enlace) contiene uno, se añade un aviso `banned_term`. El texto
  no se cambia.
- **Aislamiento**: la función solo lee la ficha que recibe. Las pruebas comprueban que
  dos marcas de tonos opuestos (`sampleBrandProfiles`) no comparten nombres, enlaces,
  fuentes ni cifras.

## Resultado esperado

La pantalla `CampaignReview.svelte` muestra la ficha y la versión usadas (por ejemplo,
«Norte Legal (ficticia) · versión 3») y el identificador de campaña. Cada pieza lleva
una tabla de datos: canal, fecha propuesta, audiencia, llamada a la acción, destino
(«Falta» si está vacío) y procedencia («Ficha Norte Legal (ficticia) · versión 3 ·
fuentes citadas: Encuesta interna ficticia 2026»). Al lado van los avisos. Con las fichas
de ejemplo, Norte muestra en las tres piezas «Más de 500 despachos lo usan» como cifra sin
fuente, y Sur no muestra ninguno. Si la persona escribe «Ya lo usan más de 500
despachos», aparece además «Cifra sin fuente en el texto: «500»». Al copiar esa pieza,
el estado recuerda «Pendiente de revisión antes de publicar: cifras sin fuente «500»». El
texto copiado no lleva avisos, y nada se envía ni se publica.

## Qué falta para cerrar #915

- Instalarlo como habilidad del equipo y elegir un canal de trabajo (#190, #213).
- Una pantalla para abrir, editar y exportar una pieza, y volver a la campaña.
- Un revisor de ofertas caducadas. Que los cambios propuestos no sustituyan el original
  y que, al cambiar la oferta o el precio, se marquen solo las piezas afectadas sin perder
  las ediciones manuales (#918, #922).
- Recursos de marca: logotipo de prueba, versiones de la fecha de cierre, imagen sin texto
  alternativo, variante de vídeo y requisitos pendientes por destino (#939, #940).
- Guardar las fichas versionadas fuera de la memoria global.

Pruebas: `node --test apps/desktop/tests/brand-campaign.test.ts apps/desktop/tests/campaign-review.test.ts`.
