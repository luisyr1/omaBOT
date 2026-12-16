-- Búsqueda de texto completo (#129): FTS5 sobre los mensajes, la memoria de los bots y los
-- títulos de tareas y rutinas, sin LLM.
--
-- `search_docs` guarda un documento por cosa buscable, con lo necesario para saltar a ella
-- (`kind` + `ref_id`, canal, bot) y el texto **ya redactado**: todo lo que entra pasa por la
-- función `omabot_index_text`, que el store registra en la conexión y el daemon apunta a su
-- redacción de secretos. Así ni el índice ni los fragmentos que devuelve guardan un secreto.
-- `search_fts` es el índice FTS5 (contenido externo: lee el texto de `search_docs`).
--
-- Quién lo mantiene al día:
-- - mensajes, tareas y rutinas: los disparadores de abajo;
-- - memoria (`MEMORY.md`, la fuente de verdad está en disco): el daemon, al cambiarla y antes
--   de cada búsqueda si el fichero cambió por fuera (`ref_id` = `<bot>:<entrada>`).
--
-- Tokenizador `unicode61` con `remove_diacritics 2`: «canción», «CANCION» y «cancion» son la
-- misma palabra. Prefijos de 2 y 3 letras indexados para las búsquedas mientras se escribe.
--
-- Si una migración futura reconstruye `messages`, `tasks` o `routines` (DROP + RENAME), tiene
-- que volver a crear sus disparadores de búsqueda.

CREATE TABLE search_docs (
    id             INTEGER PRIMARY KEY,
    kind           TEXT NOT NULL CHECK (kind IN ('message', 'memory', 'task', 'routine')),
    ref_id         TEXT NOT NULL,
    channel_id     TEXT,
    -- Mensajes: el bot autor. Memoria y rutinas: su bot. Tareas: el bot asignado.
    bot_id         TEXT,
    -- Mensajes: `human`, `bot` o `system`.
    author         TEXT,
    title          TEXT NOT NULL DEFAULT '',
    body           TEXT NOT NULL DEFAULT '',
    created_at_ms  INTEGER NOT NULL,
    UNIQUE (kind, ref_id)
);
CREATE INDEX search_docs_by_bot ON search_docs (kind, bot_id);

CREATE VIRTUAL TABLE search_fts USING fts5(
    title,
    body,
    content = 'search_docs',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER search_docs_ai AFTER INSERT ON search_docs BEGIN
    INSERT INTO search_fts (rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER search_docs_ad AFTER DELETE ON search_docs BEGIN
    INSERT INTO search_fts (search_fts, rowid, title, body)
        VALUES ('delete', old.id, old.title, old.body);
END;
CREATE TRIGGER search_docs_au AFTER UPDATE ON search_docs BEGIN
    INSERT INTO search_fts (search_fts, rowid, title, body)
        VALUES ('delete', old.id, old.title, old.body);
    INSERT INTO search_fts (rowid, title, body) VALUES (new.id, new.title, new.body);
END;

-- Mensajes (los que solo llevan adjuntos no tienen texto que buscar).
CREATE TRIGGER messages_search_ai AFTER INSERT ON messages WHEN new.text <> '' BEGIN
    DELETE FROM search_docs WHERE kind = 'message' AND ref_id = new.id;
    INSERT INTO search_docs (kind, ref_id, channel_id, bot_id, author, body, created_at_ms)
        VALUES ('message', new.id, new.channel_id, new.bot_id, new.author_kind,
                omabot_index_text(new.text), new.created_at_ms);
END;
CREATE TRIGGER messages_search_au AFTER UPDATE OF text ON messages
    WHEN old.text IS NOT new.text BEGIN
    UPDATE search_docs SET body = omabot_index_text(new.text)
        WHERE kind = 'message' AND ref_id = new.id;
END;
CREATE TRIGGER messages_search_ad AFTER DELETE ON messages BEGIN
    DELETE FROM search_docs WHERE kind = 'message' AND ref_id = old.id;
END;

-- Tareas: título y descripción; el bot es el asignado.
CREATE TRIGGER tasks_search_ai AFTER INSERT ON tasks BEGIN
    DELETE FROM search_docs WHERE kind = 'task' AND ref_id = new.id;
    INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
        VALUES ('task', new.id, new.assigned_bot_id, omabot_index_text(new.title),
                omabot_index_text(COALESCE(new.description, '')), new.created_at_ms);
END;
CREATE TRIGGER tasks_search_au AFTER UPDATE ON tasks
    WHEN old.title IS NOT new.title OR old.description IS NOT new.description
        OR old.assigned_bot_id IS NOT new.assigned_bot_id BEGIN
    UPDATE search_docs SET bot_id = new.assigned_bot_id, title = omabot_index_text(new.title),
            body = omabot_index_text(COALESCE(new.description, ''))
        WHERE kind = 'task' AND ref_id = new.id;
END;
CREATE TRIGGER tasks_search_ad AFTER DELETE ON tasks BEGIN
    DELETE FROM search_docs WHERE kind = 'task' AND ref_id = old.id;
END;

-- Rutinas: nombre e instrucción.
CREATE TRIGGER routines_search_ai AFTER INSERT ON routines BEGIN
    DELETE FROM search_docs WHERE kind = 'routine' AND ref_id = new.id;
    INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
        VALUES ('routine', new.id, new.bot_id, omabot_index_text(new.name),
                omabot_index_text(new.instruction), new.created_at_ms);
END;
CREATE TRIGGER routines_search_au AFTER UPDATE ON routines
    WHEN old.name IS NOT new.name OR old.instruction IS NOT new.instruction
        OR old.bot_id IS NOT new.bot_id BEGIN
    UPDATE search_docs SET bot_id = new.bot_id, title = omabot_index_text(new.name),
            body = omabot_index_text(new.instruction)
        WHERE kind = 'routine' AND ref_id = new.id;
END;
CREATE TRIGGER routines_search_ad AFTER DELETE ON routines BEGIN
    DELETE FROM search_docs WHERE kind = 'routine' AND ref_id = old.id;
END;

-- Lo que ya había.
INSERT INTO search_docs (kind, ref_id, channel_id, bot_id, author, body, created_at_ms)
    SELECT 'message', id, channel_id, bot_id, author_kind, omabot_index_text(text), created_at_ms
    FROM messages WHERE text <> '';
INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
    SELECT 'task', id, assigned_bot_id, omabot_index_text(title),
           omabot_index_text(COALESCE(description, '')), created_at_ms
    FROM tasks;
INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
    SELECT 'routine', id, bot_id, omabot_index_text(name), omabot_index_text(instruction),
           created_at_ms
    FROM routines;
