-- Bots que otro bot ha diseñado hablando con la persona (#1771). Como mucho uno sin crear por
-- autor: otro lo sustituye. Los creados se quedan, para que repetir la petición no cree dos.
-- `content` (JSON): el borrador, sus pruebas y si se había leído algo de fuera.
CREATE TABLE bot_designs (
    id TEXT PRIMARY KEY NOT NULL,
    bot_id TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    channel_id TEXT NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    content TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    created_bot_id TEXT
);
CREATE UNIQUE INDEX bot_designs_open ON bot_designs (bot_id) WHERE created_bot_id IS NULL;
CREATE INDEX bot_designs_channel ON bot_designs (channel_id);
