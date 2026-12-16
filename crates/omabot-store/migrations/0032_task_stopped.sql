-- Tareas paradas (#358): la persona para el turno que movía una tarea y esta queda `stopped`,
-- con su worktree y su rama intactos, hasta que se retoma. SQLite no deja cambiar un CHECK,
-- así que se reconstruye la tabla (con las claves foráneas desactivadas por el aplicador) y
-- se vuelven a crear sus índices y los disparadores de búsqueda de 0025.

CREATE TABLE tasks_new (
    id                 TEXT PRIMARY KEY NOT NULL,
    title              TEXT NOT NULL,
    description        TEXT,
    state              TEXT NOT NULL CHECK (state IN (
                           'pending', 'assigned', 'in_progress', 'pr_open', 'in_review',
                           'changes_requested', 'awaiting_merge', 'stopped', 'merged',
                           'cancelled', 'failed')),
    -- `propietario/nombre`.
    repo               TEXT,
    issue_number       INTEGER,
    assigned_bot_id    TEXT REFERENCES bots (id),
    worktree_path      TEXT,
    branch             TEXT,
    pr_number          INTEGER,
    head_sha           TEXT,
    created_by_bot_id  TEXT REFERENCES bots (id),
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);
INSERT INTO tasks_new (id, title, description, state, repo, issue_number, assigned_bot_id,
                       worktree_path, branch, pr_number, head_sha, created_by_bot_id,
                       created_at_ms, updated_at_ms)
    SELECT id, title, description, state, repo, issue_number, assigned_bot_id, worktree_path,
           branch, pr_number, head_sha, created_by_bot_id, created_at_ms, updated_at_ms
    FROM tasks;
DROP TABLE tasks;
ALTER TABLE tasks_new RENAME TO tasks;
CREATE INDEX tasks_state ON tasks (state);
CREATE INDEX tasks_assigned ON tasks (assigned_bot_id);

-- Los mismos disparadores de búsqueda que en 0025 (se fueron con la tabla vieja).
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
