# Guardado concurrente de la ficha e identidad del bot

El guardado compuesto de una ficha envía al daemon la ficha esperada, las instantáneas
esperadas de `SOUL.md` y `AGENTS.md`, y los textos nuevos. El daemon coordina la operación
con su cerrojo de configuración: comprueba la ficha y los dos archivos antes de preparar
los reemplazos y vuelve a comprobar los archivos antes de instalarlos. Si una de esas
comprobaciones detecta una diferencia, responde con conflicto; el borrador de la app sigue
disponible para que la persona revise el cambio. Si un archivo cambia después de la primera
comprobación y durante su preparación, esa ruta puede devolver un error de entrada en vez
de un conflicto; el borrador también se conserva.

El daemon prepara archivos temporales y, para cada archivo que ya existía, intenta preparar
una copia previa antes de instalar los cambios. Solo después de instalarlos aplica la ficha
en SQLite. Si esa aplicación falla, intenta restaurar los archivos y devuelve el fallo. Si
la restauración falla, informa del fallo; una copia de recuperación puede quedar disponible
solo si se pudo conservar y localizar. No se garantiza que exista una copia recuperable.
Antes de volver a guardar hay que inspeccionar el estado de ambos archivos y de la ficha.

## Compatibilidad y alcance

El guardado compuesto es la petición `update_bot_composite`, anunciada con la capacidad
`bot_update_composite`. Un cliente debe usarla cuando guarda a la vez campos persistidos de
la ficha y cualquiera de los dos archivos de identidad. La app comprueba esa capacidad y
mantiene el borrador abierto con un aviso si el daemon no la anuncia; no degrada a una
actualización ciega ni a escrituras separadas de archivos. Un daemon antiguo que no anuncie
la capacidad no puede ofrecer este guardado coordinado.

El control de concurrencia cubre cambios realizados a través del mismo daemon y los
cambios en los archivos que se detectan en las comprobaciones de instantánea. El cerrojo
no coordina procesos externos que escriban directamente en el directorio de datos. Una
escritura externa que ocurra después de la última comprobación puede intercalarse con la
instalación; no se afirma que quede bloqueada ni que el guardado sea atómico frente a ella.

Los reemplazos usan archivos preparados y renombres. El rollback ante un error comunicado
se intenta mientras el proceso sigue ejecutándose. Esto no es una transacción durable entre
SQLite y el sistema de archivos: una caída abrupta entre pasos puede dejar un estado parcial,
y tampoco se garantiza recuperación automática si falla la restauración. En esos casos hay
que inspeccionar el estado de la ficha y los dos archivos antes de volver a guardar. No se
afirma atomicidad ante caída abrupta.

## Evidencia y trabajo pendiente

Las pruebas existentes en `crates/omabotd/src/hub/botversions.rs` cubren el rechazo de una
retirada de capacidad hecha mientras el guardado espera el cerrojo, el rechazo al detectar
un archivo cambiado antes del guardado y la restauración de ambos archivos ante un fallo
de aplicación de la ficha. También cubren el aviso cuando falla la restauración. Estas
pruebas ya están en la cabecera de este PR y no se modifican aquí. El archivo que las
contiene también aparece entre las rutas con cambios locales sin publicar de #1733; por
eso este PR no lo edita.

Queda por añadir cobertura determinista de escrituras intercaladas durante la instalación,
fallo de cada reemplazo y recuperación tras caída abrupta. Esas pruebas requieren puntos de
fallo controlables en el código de coordinación y deben ir en un cambio posterior que pueda
editar las rutas solapadas sin alterar el worktree de #1733. Hasta entonces, este documento
describe los límites observados y no completa por sí solo todos los criterios de #1747.
