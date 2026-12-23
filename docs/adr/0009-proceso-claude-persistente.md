# ADR 0009: Proceso persistente de Claude Code por ámbito de tarea

- Estado: propuesta
- Fecha de registro: 2026-12-19
- Sustituye a / sustituida por: —

## Contexto

Claude Code arranca hoy para cada turno y recibe el prompt por stdin en formato
`stream-json`. Conservar la CLI entre turnos podría ahorrar el arranque, pero un
proceso conserva el entorno, el directorio, los permisos y el aislamiento con que
se inició. El motor actual prepara una ejecución y un grupo de procesos por turno;
las opciones, los servidores MCP, las herramientas permitidas y el entorno pueden
cambiar entre turnos. El identificador de sesión no acredita por sí solo el bot,
el canal ni la tarea.

## Decisión

Se propone mantener un proceso persistente únicamente para una clave explícita
compuesta por bot, canal y tarea. `Turn` o el contrato de ejecución deberá aportar
esa identidad; no se inferirá solo de `session_id`. La sesión de Claude seguirá
siendo estado conversacional separado de la clave de propiedad del proceso.

Para cada clave solo podrá haber un turno activo. El acceso a la sesión será
serializado: un turno concurrente con la misma clave esperará en cola hasta que
termine el activo, y solo entonces podrá escribir en stdin o leer su respuesta.
La cancelación del turno activo terminará el grupo del proceso y descartará la
sesión persistente; los turnos en cola no se enviarán a ese proceso y deberán
continuar con un proceso nuevo o con el fallback `--resume`. Cancelar un turno
que aún está en cola lo retirará sin afectar al turno activo. La persistencia
no se habilitará hasta que esta política esté implementada y probada.

Antes de reutilizarlo, se comparará byte a byte una huella determinista de las
opciones efectivas de CLI, el entorno, el cwd, los servidores MCP y su
configuración, y el aislamiento concedido. Cualquier diferencia —incluidos
cambios de permisos— obliga a terminar el proceso anterior y lanzar uno nuevo.
No se relajarán permisos para hacer coincidir huellas.

El proceso conservará su grupo de procesos y el ámbito de seguridad de su
lanzamiento inicial; no se reasignará un grupo ni se fingirá que Landlock puede
ampliarse o reemplazarse en caliente. La propuesta requiere resolver cómo un
ámbito por turno puede vivir mientras el proceso está inactivo sin permitir que
un turno posterior herede acceso indebido. Hasta que esa interacción esté
definida y probada, no se reutilizarán procesos.

La cancelación de un turno en curso terminará el grupo completo conforme a la
gracia vigente entre SIGTERM y SIGKILL y descartará ese proceso de la caché. El
cierre por inactividad será configurable; al vencer, se cerrará stdin, se
esperará un plazo acotado y se terminará el grupo si sigue vivo. La salida
inesperada invalida la entrada y el siguiente turno inicia un proceso nuevo. Si
no se puede reutilizar con seguridad, `--resume <session_id>` seguirá siendo el
fallback; una sesión nueva usará `--session-id`.

## Consecuencias

Se espera reducir el tiempo de arranque de los turnos posteriores. El ahorro
solo se aceptará tras una medición repetible con motor real que compare turnos
equivalentes y documente versión, entorno, número de muestras y distribución de
tiempos, sin registrar credenciales. Reutilizar la misma conversación no debe
duplicar prompts ni costes: se medirán y comprobarán tokens por turno y uso
reportado por Claude frente al fallback `--resume`.

La caché añade consumo de procesos y memoria, estado de ciclo de vida, carreras
entre cancelación e inactividad y riesgo de conservar permisos, credenciales de
MCP o acceso a rutas más tiempo del turno. La igualdad estricta de configuración,
el cierre al cambiar el contexto y las pruebas de aislamiento son requisitos de
seguridad. Si la identidad explícita o un cierre seguro de Landlock no están
disponibles, se desactivará la persistencia para ese caso y se usará `--resume`.

## Evidencia

- `crates/omabot-engines/src/claude.rs`: lanzamiento actual, `stream-json`,
  `--resume` y cancelación del grupo.
- `crates/omabot-engines/src/process.rs`: preparación de ejecuciones y ciclo de
  vida del grupo de procesos.
- No se ha implementado persistencia ni medido el motor real en esta propuesta.

### Pruebas necesarias antes de aceptar

- Dobles de CLI que demuestren dos turnos en un proceso, stdin `stream-json`,
  reinicio tras muerte y cierre por inactividad configurable.
- Cambio individual de cada campo de la huella (opciones, entorno, cwd, MCP,
  permisos y aislamiento) debe forzar terminación y relanzamiento.
- Asegurar que bot, canal y tarea distintos nunca comparten proceso, aunque
  coincidan en `session_id`.
- Cancelar durante un turno debe terminar proceso y descendientes; cancelar o
  vencer inactividad no debe dejar un proceso reutilizable.
- Dos turnos concurrentes con la misma clave deben ejecutarse en serie, sin
  mezclar stdin, eventos ni respuestas; cancelar el turno activo termina el
  proceso sin cancelar ni perder los turnos en cola, y cancelar uno en cola no
  debe interrumpir al activo.
- Comparar eventos, sesión, coste y tokens con `--resume`; comprobar que se
  conserva el contrato de exactamente un final por turno.
- Medir con motor real la latencia de arranque y el tiempo del segundo turno,
  con muestras equivalentes y documentación saneada del procedimiento.
