-- Ordenado periódico de la memoria de los bots (#374).
--
-- `bot_memory_tidy`: configuración del ordenado de cada bot (NULL: la de fábrica) y cómo fue
-- la última pasada. `last_hash` es la huella del `MEMORY.md` de la última pasada que terminó:
-- si no ha cambiado, no se vuelve a lanzar. `since_ms` es desde cuándo cuenta el plazo del
-- primero. `expired_day` es el último día local en que el daemon pasó al archivo las entradas
-- caducadas (`hasta`), sin modelo.
--
-- `suggestions` admite el tipo `memory`: la propuesta de ordenado va en `payload`. Se
-- reconstruye la tabla para cambiar el CHECK de `kind`.

CREATE TABLE bot_memory_tidy (
    bot_id          TEXT PRIMARY KEY NOT NULL REFERENCES bots (id),
    config          TEXT,
    since_ms        INTEGER,
    last_hash       TEXT,
    last_run_ms     INTEGER,
    last_outcome    TEXT,
    last_note       TEXT,
    expired_day     TEXT
);

CREATE TABLE suggestions_new (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    kind            TEXT NOT NULL CHECK (kind IN ('task', 'nudge', 'follow_up', 'skill', 'memory')),
    title           TEXT NOT NULL,
    detail          TEXT NOT NULL,
    target_bot_id   TEXT REFERENCES bots (id),
    task_id         TEXT,
    dedupe_key      TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected', 'expired')),
    from_round      INTEGER NOT NULL DEFAULT 0,
    result          TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER,
    payload         TEXT
);
INSERT INTO suggestions_new (id, bot_id, kind, title, detail, target_bot_id, task_id,
                             dedupe_key, state, from_round, result, created_at_ms,
                             decided_at_ms, payload)
    SELECT id, bot_id, kind, title, detail, target_bot_id, task_id, dedupe_key, state,
           from_round, result, created_at_ms, decided_at_ms, payload
    FROM suggestions;
DROP TABLE suggestions;
ALTER TABLE suggestions_new RENAME TO suggestions;
CREATE INDEX suggestions_by_key ON suggestions (bot_id, dedupe_key, created_at_ms);
CREATE INDEX suggestions_pending ON suggestions (bot_id) WHERE state = 'pending';
