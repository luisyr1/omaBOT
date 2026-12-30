-- Lo que la persona ha pedido a un bot sobre una tarea de su bandeja (#1777). Como mucho uno por
-- tarea; se borra cuando el bot publica la lista después de atenderlo. `failure`: por qué terminó
-- sin actualizarla (nulo: sigue pedido). `action` y `failure` van en JSON, como en el protocolo.
CREATE TABLE work_inbox_requests (
    bot_id TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    action TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    requested_at_ms INTEGER NOT NULL,
    failure TEXT,
    PRIMARY KEY (bot_id, item_id)
);
