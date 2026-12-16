-- Caducidad de las preguntas y aprobaciones repetibles (#210).
--
-- Una pregunta pendiente caduca en `expires_at_ms` y se resuelve sola con `on_expiry` (la
-- respuesta segura: denegar o «no»), con el estado nuevo `expired`. `approval_action` y
-- `approval_scope` dicen qué aprueba (para «permitir para esta sesión») y `grantable` si
-- admite esa concesión, y `granted_by`, la concesión que la
-- respondió sola. SQLite no deja cambiar un CHECK, así que se reconstruye la tabla.
-- Las pendientes de antes se quedan sin plazo aquí: el daemon les pone uno al arrancar.

CREATE TABLE questions_new (
    id              TEXT PRIMARY KEY NOT NULL,
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    channel_id      TEXT REFERENCES channels (id),
    question        TEXT NOT NULL,
    -- JSON: lista de opciones sugeridas.
    options         TEXT NOT NULL DEFAULT '[]',
    urgency         TEXT NOT NULL CHECK (urgency IN ('low', 'normal', 'high')),
    state           TEXT NOT NULL CHECK (state IN ('pending', 'answered', 'expired')),
    answer          TEXT,
    created_at_ms   INTEGER NOT NULL,
    answered_at_ms  INTEGER,
    expires_at_ms   INTEGER,
    on_expiry       TEXT,
    approval_action TEXT,
    approval_scope  TEXT,
    grantable       INTEGER NOT NULL DEFAULT 0,
    -- Concesión que la respondió sola, sin preguntar (solo vive en memoria del daemon).
    granted_by      TEXT
);
INSERT INTO questions_new (id, bot_id, channel_id, question, options, urgency, state, answer,
                           created_at_ms, answered_at_ms)
    SELECT id, bot_id, channel_id, question, options, urgency, state, answer,
           created_at_ms, answered_at_ms
    FROM questions;
DROP TABLE questions;
ALTER TABLE questions_new RENAME TO questions;
CREATE INDEX questions_pending ON questions (state) WHERE state = 'pending';
