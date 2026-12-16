-- La cabecera se actualiza en la misma transacción que el recibo y permite
-- detectar la pérdida del sufijo, incluso si se borran todos los recibos.
CREATE TABLE action_receipts (
    seq INTEGER PRIMARY KEY CHECK (seq > 0),
    content TEXT NOT NULL,
    previous_hash TEXT NOT NULL,
    hash TEXT NOT NULL
) STRICT;

CREATE TABLE action_receipt_head (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    hash TEXT NOT NULL
) STRICT;

INSERT INTO action_receipt_head VALUES
    (1, 0, '0000000000000000000000000000000000000000000000000000000000000000');
