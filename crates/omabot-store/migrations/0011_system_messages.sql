-- Mensajes de sistema (#306): avisos automáticos del daemon con autor `system`, que no es la
-- persona ni un bot. SQLite no deja cambiar un CHECK, así que se reconstruye la tabla con los
-- mismos datos e índice. Las claves foráneas (las de `attachments`) siguen apuntando a
-- `messages`: el nombre no cambia.

CREATE TABLE messages_new (
    id             TEXT PRIMARY KEY NOT NULL,
    channel_id     TEXT NOT NULL REFERENCES channels (id),
    author_kind    TEXT NOT NULL CHECK (author_kind IN ('human', 'bot', 'system')),
    bot_id         TEXT REFERENCES bots (id),
    text           TEXT NOT NULL,
    in_reply_to    TEXT,
    created_at_ms  INTEGER NOT NULL
);
INSERT INTO messages_new (id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms)
    SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms FROM messages;
DROP TABLE messages;
ALTER TABLE messages_new RENAME TO messages;
CREATE INDEX messages_by_channel ON messages (channel_id, id);
