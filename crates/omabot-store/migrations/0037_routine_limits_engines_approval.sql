-- Rutinas con topes, motor propio y aprobación ligada a su definición (#352, #354, #355).
--
-- `routines`:
-- - `max_runs`: ejecuciones con turno, como mucho; al llegar, se desactiva sola (#352).
-- - `engine`, `model`, `tools` (JSON, lista): motor, modelo y herramientas propios de la
--   rutina, que solo estrechan los del bot (#354).
-- - `approved_hash`: huella de la definición aprobada (#355). NULL en las rutinas de antes:
--   el daemon la rellena al arrancar con la definición que tienen (ya estaban aprobadas).
--
-- `routine_proposals`:
-- - `replaces`: rutina que cambia la propuesta (#355); NULL, una rutina nueva.
-- - `base_spec`: su definición cuando se propuso el cambio (para el diff).
--
-- `routine_runs` se reconstruye para admitir los estados `skipped_limit` (topes por hora,
-- #352) y `skipped_unapproved` (definición sin aprobar, #355), y gana `engine` y `model`: con
-- qué corrió el turno (#354).

ALTER TABLE routines ADD COLUMN max_runs INTEGER;
ALTER TABLE routines ADD COLUMN engine TEXT;
ALTER TABLE routines ADD COLUMN model TEXT;
ALTER TABLE routines ADD COLUMN tools TEXT;
ALTER TABLE routines ADD COLUMN approved_hash TEXT;

ALTER TABLE routine_proposals ADD COLUMN replaces TEXT;
ALTER TABLE routine_proposals ADD COLUMN base_spec TEXT;

CREATE TABLE routine_runs_new (
    id              TEXT PRIMARY KEY NOT NULL,
    routine_id      TEXT NOT NULL REFERENCES routines (id) ON DELETE CASCADE,
    bot_id          TEXT NOT NULL,
    reason          TEXT NOT NULL CHECK (reason IN (
                        'schedule', 'catch_up', 'event', 'deadline', 'manual')),
    status          TEXT NOT NULL CHECK (status IN (
                        'running', 'ok', 'silent', 'failed', 'cancelled', 'skipped_precheck',
                        'skipped_unchanged', 'skipped_overlap', 'skipped_missed',
                        'interrupted', 'skipped_limit', 'skipped_unapproved')),
    event_key       TEXT,
    turn_id         TEXT,
    note            TEXT,
    started_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER,
    report          TEXT,
    engine          TEXT,
    model           TEXT
);
INSERT INTO routine_runs_new (id, routine_id, bot_id, reason, status, event_key, turn_id, note,
                              started_at_ms, ended_at_ms, report)
    SELECT id, routine_id, bot_id, reason, status, event_key, turn_id, note, started_at_ms,
           ended_at_ms, report
    FROM routine_runs;
DROP TABLE routine_runs;
ALTER TABLE routine_runs_new RENAME TO routine_runs;
CREATE INDEX routine_runs_by_routine ON routine_runs (routine_id, started_at_ms);
