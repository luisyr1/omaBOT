-- Línea de tiempo de los bots y de las tareas (#54).
-- No es append-only como `events`: la entrada de una herramienta se completa con su
-- resultado y las antiguas se podan (retención). Los textos llegan ya redactados.
CREATE TABLE timeline (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_ms          INTEGER NOT NULL,
    bot_id         TEXT,
    task_id        TEXT,
    turn_id        TEXT,
    kind           TEXT NOT NULL,
    payload        TEXT NOT NULL
);
CREATE INDEX timeline_by_bot ON timeline (bot_id, id);
CREATE INDEX timeline_by_task ON timeline (task_id, id) WHERE task_id IS NOT NULL;
CREATE INDEX timeline_by_ts ON timeline (ts_ms);
