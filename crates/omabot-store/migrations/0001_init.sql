-- Esquema inicial de omaBOT.
-- Ids: UUID v7 en texto (ordenables por fecha). Tiempos: milisegundos Unix.

CREATE TABLE bots (
    id             TEXT PRIMARY KEY NOT NULL,
    name           TEXT NOT NULL UNIQUE,
    role           TEXT NOT NULL CHECK (role IN ('coordinator', 'dev', 'reviewer', 'custom')),
    engine         TEXT NOT NULL,
    mascot_seed    INTEGER NOT NULL,
    created_at_ms  INTEGER NOT NULL
);

CREATE TABLE channels (
    id             TEXT PRIMARY KEY NOT NULL,
    name           TEXT NOT NULL UNIQUE,
    created_at_ms  INTEGER NOT NULL
);

CREATE TABLE messages (
    id             TEXT PRIMARY KEY NOT NULL,
    channel_id     TEXT NOT NULL REFERENCES channels (id),
    author_kind    TEXT NOT NULL CHECK (author_kind IN ('human', 'bot')),
    bot_id         TEXT REFERENCES bots (id),
    text           TEXT NOT NULL,
    in_reply_to    TEXT,
    created_at_ms  INTEGER NOT NULL
);
CREATE INDEX messages_by_channel ON messages (channel_id, id);

-- Log de eventos append-only: los triggers impiden modificar o borrar filas.
CREATE TABLE events (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_ms          INTEGER NOT NULL,
    kind           TEXT NOT NULL,
    payload        TEXT NOT NULL
);
CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events es append-only'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events es append-only'); END;

-- Sesión de cada motor por bot y canal (p. ej. session_id de Claude Code para --resume).
CREATE TABLE engine_sessions (
    bot_id         TEXT NOT NULL REFERENCES bots (id),
    channel_id     TEXT NOT NULL REFERENCES channels (id),
    engine         TEXT NOT NULL,
    session_id     TEXT NOT NULL,
    updated_at_ms  INTEGER NOT NULL,
    PRIMARY KEY (bot_id, channel_id, engine)
);
