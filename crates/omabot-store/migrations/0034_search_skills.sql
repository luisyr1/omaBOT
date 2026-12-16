-- Skills en la búsqueda de texto completo (#412): `search_docs` admite `kind = 'skill'`
-- (`ref_id` = nombre de la skill; título = nombre; cuerpo = descripción y `SKILL.md`). Las
-- indexa el daemon, como la memoria: la fuente de verdad son las carpetas de la biblioteca.
--
-- SQLite no deja cambiar un CHECK, así que se reconstruye `search_docs`. Antes se quitan los
-- disparadores que la usan (los de mensajes, tareas y rutinas, de 0025 y 0032) y el índice
-- FTS5, y después se vuelven a crear tal cual y se rellena el índice con lo copiado.

DROP TRIGGER IF EXISTS messages_search_ai;
DROP TRIGGER IF EXISTS messages_search_au;
DROP TRIGGER IF EXISTS messages_search_ad;
DROP TRIGGER IF EXISTS tasks_search_ai;
DROP TRIGGER IF EXISTS tasks_search_au;
DROP TRIGGER IF EXISTS tasks_search_ad;
DROP TRIGGER IF EXISTS routines_search_ai;
DROP TRIGGER IF EXISTS routines_search_au;
DROP TRIGGER IF EXISTS routines_search_ad;
DROP TRIGGER IF EXISTS search_docs_ai;
DROP TRIGGER IF EXISTS search_docs_ad;
DROP TRIGGER IF EXISTS search_docs_au;
DROP TABLE search_fts;

CREATE TABLE search_docs_new (
    id             INTEGER PRIMARY KEY,
    kind           TEXT NOT NULL CHECK (kind IN ('message', 'memory', 'task', 'routine', 'skill')),
    ref_id         TEXT NOT NULL,
    channel_id     TEXT,
    -- Mensajes: el bot autor. Memoria y rutinas: su bot. Tareas: el bot asignado. Skills:
    -- ninguno (son de la biblioteca).
    bot_id         TEXT,
    -- Mensajes: `human`, `bot` o `system`.
    author         TEXT,
    title          TEXT NOT NULL DEFAULT '',
    body           TEXT NOT NULL DEFAULT '',
    created_at_ms  INTEGER NOT NULL,
    UNIQUE (kind, ref_id)
);
INSERT INTO search_docs_new (id, kind, ref_id, channel_id, bot_id, author, title, body,
                             created_at_ms)
    SELECT id, kind, ref_id, channel_id, bot_id, author, title, body, created_at_ms
    FROM search_docs;
DROP TABLE search_docs;
ALTER TABLE search_docs_new RENAME TO search_docs;
CREATE INDEX search_docs_by_bot ON search_docs (kind, bot_id);

CREATE VIRTUAL TABLE search_fts USING fts5(
    title,
    body,
    content = 'search_docs',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);
INSERT INTO search_fts (search_fts) VALUES ('rebuild');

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

-- Los mismos disparadores que en 0025 (mensajes y rutinas) y 0032 (tareas).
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
