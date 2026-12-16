-- Rondas y sugerencias (#219).
--
-- `bot_rounds`: configuración de las rondas de un bot (JSON de `RoundConfig`; sin fila, la de
-- fábrica: encendida solo para el bot principal) y cómo fue la última: cuándo se miraron las
-- señales, las claves de las señales vistas (JSON, para saber cuáles son nuevas), cuándo hubo
-- turno y con qué resultado.
--
-- `suggestions`: tarjetas que proponen los bots (`suggestion_propose`) y decide la persona.
-- `dedupe_key` identifica «la misma propuesta» para no repetirla en 24 h ni volver a ofrecer
-- una descartada durante unos días.

CREATE TABLE bot_rounds (
    bot_id          TEXT PRIMARY KEY NOT NULL REFERENCES bots (id),
    config          TEXT,
    signal_keys     TEXT,
    last_check_ms   INTEGER,
    last_run_ms     INTEGER,
    last_outcome    TEXT,
    last_note       TEXT
);

CREATE TABLE suggestions (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    kind            TEXT NOT NULL CHECK (kind IN ('task', 'nudge', 'follow_up')),
    title           TEXT NOT NULL,
    detail          TEXT NOT NULL,
    target_bot_id   TEXT REFERENCES bots (id),
    task_id         TEXT,
    dedupe_key      TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected', 'expired')),
    from_round      INTEGER NOT NULL DEFAULT 0,
    result          TEXT,
    created_at_ms   INTEGER NOT NULL,
    decided_at_ms   INTEGER
);
CREATE INDEX suggestions_by_key ON suggestions (bot_id, dedupe_key, created_at_ms);
CREATE INDEX suggestions_pending ON suggestions (bot_id) WHERE state = 'pending';
