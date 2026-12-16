-- Marcas de lectura por canal (#83): hasta qué mensaje ha leído la persona cada canal. Son
-- comunes a todos los clientes (app, barra, CLI), así que el contador de no leídos es el mismo
-- en todos. `last_read_id` es el id (UUID v7, ordenable por fecha) del último mensaje leído y
-- nunca retrocede.
CREATE TABLE read_marks (
    channel_id     TEXT PRIMARY KEY NOT NULL REFERENCES channels (id),
    last_read_id   TEXT NOT NULL,
    updated_at_ms  INTEGER NOT NULL
);

-- Lo anterior a esta migración cuenta como leído: si no, cada canal empezaría con todo su
-- historial sin leer.
INSERT INTO read_marks (channel_id, last_read_id, updated_at_ms)
SELECT channel_id, MAX(id), CAST(strftime('%s', 'now') AS INTEGER) * 1000
FROM messages GROUP BY channel_id;
