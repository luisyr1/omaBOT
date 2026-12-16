-- Conversación (#379, #381).
--
-- `reactions`: emojis de la persona sobre un mensaje o sobre la tarjeta de una pregunta
-- (`target_kind`). Una fila por objetivo y emoji. `delivered_at_ms`: cuándo se le contó al bot
-- (con el siguiente mensaje de la persona, o en un turno propio si el daemon lo tiene
-- configurado); las de las preguntas nacen entregadas, porque responden la pregunta.
--
-- `channel_snoozes`: chats pospuestos (`snoozed`, con hora o sin ella) o archivados
-- (`archived`), comunes a todos los clientes. `seen_keys` guarda las claves de la bandeja que
-- el chat ya tenía al posponerlo (JSON): solo lo que aparezca después lo hace volver.
CREATE TABLE reactions (
    target_id        TEXT NOT NULL,
    target_kind      TEXT NOT NULL,
    channel_id       TEXT NOT NULL REFERENCES channels (id),
    emoji            TEXT NOT NULL,
    created_at_ms    INTEGER NOT NULL,
    delivered_at_ms  INTEGER,
    PRIMARY KEY (target_id, emoji)
);

CREATE INDEX reactions_by_channel ON reactions (channel_id, created_at_ms);

CREATE TABLE channel_snoozes (
    channel_id  TEXT PRIMARY KEY NOT NULL REFERENCES channels (id),
    kind        TEXT NOT NULL,
    until_ms    INTEGER,
    since_ms    INTEGER NOT NULL,
    seen_keys   TEXT NOT NULL DEFAULT '[]'
);
