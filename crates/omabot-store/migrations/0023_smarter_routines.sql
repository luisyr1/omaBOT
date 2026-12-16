-- Rutinas más listas (#348, #349, #350, #351, #352).
--
-- `routines`:
-- - `session`: sesión del motor del turno, `continue` (la del canal del bot, como hasta
--   ahora) o `fresh` (una nueva que no se guarda) (#350).
-- - `until_ms`: fecha de fin; a partir de ella la rutina se desactiva sola (#352).
-- - `fail_streak`: ejecuciones seguidas en `failed`; con cinco se pausa (#351).
-- - `precheck_hash` y `precheck_output`: huella y salida (redactada y recortada) de la última
--   precomprobación `on_change` de una ejecución que terminó bien (#349).
--
-- `routine_runs` se reconstruye para admitir los estados `silent` (respondió `NO_REPLY`: no
-- se publicó nada, #348) y `skipped_unchanged` (la salida de la precomprobación no cambió,
-- #349), y gana `report`: lo que respondió el bot, para la siguiente ejecución (#350).

ALTER TABLE routines ADD COLUMN session TEXT NOT NULL DEFAULT 'continue';
ALTER TABLE routines ADD COLUMN until_ms INTEGER;
ALTER TABLE routines ADD COLUMN fail_streak INTEGER NOT NULL DEFAULT 0;
ALTER TABLE routines ADD COLUMN precheck_hash TEXT;
ALTER TABLE routines ADD COLUMN precheck_output TEXT;

CREATE TABLE routine_runs_new (
    id              TEXT PRIMARY KEY NOT NULL,
    routine_id      TEXT NOT NULL REFERENCES routines (id) ON DELETE CASCADE,
    bot_id          TEXT NOT NULL,
    reason          TEXT NOT NULL CHECK (reason IN (
                        'schedule', 'catch_up', 'event', 'deadline', 'manual')),
    status          TEXT NOT NULL CHECK (status IN (
                        'running', 'ok', 'silent', 'failed', 'cancelled', 'skipped_precheck',
                        'skipped_unchanged', 'skipped_overlap', 'skipped_missed',
                        'interrupted')),
    event_key       TEXT,
    turn_id         TEXT,
    note            TEXT,
    started_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER,
    report          TEXT
);
INSERT INTO routine_runs_new (id, routine_id, bot_id, reason, status, event_key, turn_id, note,
                              started_at_ms, ended_at_ms)
    SELECT id, routine_id, bot_id, reason, status, event_key, turn_id, note, started_at_ms,
           ended_at_ms
    FROM routine_runs;
DROP TABLE routine_runs;
ALTER TABLE routine_runs_new RENAME TO routine_runs;
CREATE INDEX routine_runs_by_routine ON routine_runs (routine_id, started_at_ms);
