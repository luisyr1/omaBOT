-- #217: bandeja de salida. Los resultados terminales conservan la clave de deduplicación,
-- pero no el cuerpo. Desemparejar elimina la cola y el historial de ese destino.
CREATE TABLE gateway_outbox (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    gateway      TEXT NOT NULL,
    chat_id      TEXT NOT NULL,
    delivery_key TEXT NOT NULL,
    payload      TEXT,
    state        TEXT NOT NULL DEFAULT 'pending'
                  CHECK (state IN ('pending', 'sending', 'sent', 'failed', 'uncertain', 'cancelled')),
    attempts     INTEGER NOT NULL DEFAULT 0,
    next_at_ms   INTEGER NOT NULL,
    message_ref  TEXT,
    UNIQUE (gateway, chat_id, delivery_key),
    FOREIGN KEY (gateway, chat_id) REFERENCES gateway_chats (gateway, chat_id) ON DELETE CASCADE
);

CREATE INDEX gateway_outbox_due ON gateway_outbox (gateway, next_at_ms, id) WHERE state = 'pending';
CREATE INDEX gateway_outbox_chat ON gateway_outbox (gateway, chat_id, id) WHERE state = 'pending';
CREATE INDEX gateway_outbox_state ON gateway_outbox (gateway, state, id)
    WHERE state IN ('sending', 'failed', 'uncertain');
