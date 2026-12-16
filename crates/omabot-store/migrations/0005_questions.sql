-- Preguntas de los bots a la persona (`ask_human`). Persisten para sobrevivir a reinicios.

CREATE TABLE questions (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    channel_id      TEXT REFERENCES channels (id),
    question        TEXT NOT NULL,
    -- JSON: lista de opciones sugeridas.
    options         TEXT NOT NULL DEFAULT '[]',
    urgency         TEXT NOT NULL CHECK (urgency IN ('low', 'normal', 'high')),
    state           TEXT NOT NULL CHECK (state IN ('pending', 'answered')),
    answer          TEXT,
    created_at_ms   INTEGER NOT NULL,
    answered_at_ms  INTEGER
);
CREATE INDEX questions_pending ON questions (state) WHERE state = 'pending';
