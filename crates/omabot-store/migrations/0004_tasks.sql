-- Tareas del equipo: el estado persistente del flujo issue → worktree → PR → revisión → merge.
-- Los estados válidos y sus transiciones los decide `omabot_proto::TaskState`; el CHECK solo
-- impide guardar valores desconocidos.

CREATE TABLE tasks (
    id                 TEXT PRIMARY KEY NOT NULL,
    title              TEXT NOT NULL,
    description        TEXT,
    state              TEXT NOT NULL CHECK (state IN (
                           'pending', 'assigned', 'in_progress', 'pr_open', 'in_review',
                           'changes_requested', 'awaiting_merge', 'merged', 'cancelled', 'failed')),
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
CREATE INDEX tasks_state ON tasks (state);
CREATE INDEX tasks_assigned ON tasks (assigned_bot_id);
