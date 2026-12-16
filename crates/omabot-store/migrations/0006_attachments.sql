-- Adjuntos de los mensajes. El fichero vive en `<data>/attachments/<id>/<name>`; aquí solo
-- va su ficha. `message_id` es NULL mientras el adjunto está subido pero sin enviar.

CREATE TABLE attachments (
    id             TEXT PRIMARY KEY NOT NULL,
    message_id     TEXT REFERENCES messages (id),
    name           TEXT NOT NULL,
    mime           TEXT NOT NULL,
    size           INTEGER NOT NULL CHECK (size >= 0),
    sha256         TEXT,
    kind           TEXT NOT NULL CHECK (kind IN ('image', 'file')),
    -- Orden dentro del mensaje.
    position       INTEGER NOT NULL DEFAULT 0,
    created_at_ms  INTEGER NOT NULL
);
CREATE INDEX attachments_message ON attachments (message_id, position);
