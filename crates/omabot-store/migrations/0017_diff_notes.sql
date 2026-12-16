-- Notas por línea sobre el diff de una tarea (#311).
--
-- La persona las escribe sobre el diff del worktree de la tarea y las manda juntas al bot
-- programador (`send_diff_notes`), que las recibe en un aviso de sistema. `side` dice si la
-- línea es del lado nuevo (el worktree) o del viejo (la base). Cada nota se ancla al `HEAD`
-- (`commit_sha`) y al árbol de todo el worktree (`diff_id`) de cuando se escribió, y guarda
-- el texto de su línea (`line_text`) para marcarla como desfasada si cambia. `sent_at_ms`
-- falta mientras está pendiente.
CREATE TABLE diff_notes (
    id             TEXT PRIMARY KEY NOT NULL,
    task_id        TEXT NOT NULL REFERENCES tasks (id),
    path           TEXT NOT NULL,
    line           INTEGER NOT NULL CHECK (line > 0),
    side           TEXT NOT NULL DEFAULT 'new' CHECK (side IN ('new', 'old')),
    body           TEXT NOT NULL,
    line_text      TEXT NOT NULL DEFAULT '',
    commit_sha     TEXT NOT NULL,
    diff_id        TEXT NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    sent_at_ms     INTEGER
);
CREATE INDEX diff_notes_by_task ON diff_notes (task_id, created_at_ms);
