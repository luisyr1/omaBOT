-- Nota de progreso de las tareas (#363) y esquema del informe de los intentos (#364).
--
-- `tasks.note`: última nota de progreso que dejó un bot con `task_note` (JSON de `TaskNote`:
-- texto, bot y cuándo). No lanza turnos; la tarjeta de la tarea la muestra. Nula si no hay.
--
-- `dispatches.report_schema`: JSON Schema (subconjunto) que el Coordinador exige al informe
-- del intento (`bot_send` con `report_schema`). `report_result`: el JSON que el trabajador
-- entregó en `task_report` (`result`). `schema_errors`: lista JSON de los errores del último
-- informe que no cumplía el esquema; se rechaza una vez (con un turno de corrección) y, si
-- vuelve a fallar, se acepta marcado con esos errores. Nulas en los intentos sin esquema.

ALTER TABLE tasks ADD COLUMN note TEXT;

ALTER TABLE dispatches ADD COLUMN report_schema TEXT;
ALTER TABLE dispatches ADD COLUMN report_result TEXT;
ALTER TABLE dispatches ADD COLUMN schema_errors TEXT;
