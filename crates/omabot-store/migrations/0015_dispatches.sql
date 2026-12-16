-- Despacho supervisado (#310): cada intento de una tarea en un bot trabajador.
--
-- `dispatches`: un intento abierto con `bot_send {task_id}` y cerrado con el informe del
-- trabajador (`task_report`) o sin él (`missing`, `cancelled`). `attempt` cuenta desde 1 por
-- tarea. `counts` dice si un fallo cuenta para el cortacircuitos: al devolver una tarea
-- fallida a `pending`, sus fallos anteriores dejan de contar. Un bot tiene como mucho un
-- intento abierto.
--
-- `questions.audience`: a quién va la pregunta (`human` o `coordinator`, de
-- `ask_coordinator`). Las anteriores son de la persona.

CREATE TABLE dispatches (
    id              TEXT PRIMARY KEY NOT NULL,
    task_id         TEXT NOT NULL REFERENCES tasks (id),
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    dispatched_by   TEXT REFERENCES bots (id),
    attempt         INTEGER NOT NULL,
    state           TEXT NOT NULL CHECK (state IN (
                        'running', 'done', 'blocked', 'failed', 'missing', 'cancelled')),
    summary         TEXT,
    next            TEXT,
    turn_id         TEXT,
    reminded        INTEGER NOT NULL DEFAULT 0,
    counts          INTEGER NOT NULL DEFAULT 1,
    started_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER,
    UNIQUE (task_id, attempt)
);
CREATE UNIQUE INDEX dispatches_open_by_bot ON dispatches (bot_id) WHERE state = 'running';

ALTER TABLE questions ADD COLUMN audience TEXT NOT NULL DEFAULT 'human'
    CHECK (audience IN ('human', 'coordinator'));
