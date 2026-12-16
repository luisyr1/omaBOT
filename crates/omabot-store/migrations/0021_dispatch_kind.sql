-- Intentos de revisión (#51): un intento puede ser el trabajo de la tarea (`work`, en su bot
-- asignado) o la revisión de su PR (`review`, en un bot revisor distinto del autor). Los de
-- revisión no cuentan para el cortacircuitos ni cierran el intento de trabajo de la tarea.
-- Los intentos de antes son todos de trabajo.

ALTER TABLE dispatches ADD COLUMN kind TEXT NOT NULL DEFAULT 'work'
    CHECK (kind IN ('work', 'review'));
