-- #914-2: cada importación es idempotente y conserva la procedencia de las tareas creadas.
CREATE TABLE minutes_imports (
    id             INTEGER PRIMARY KEY,
    source         TEXT NOT NULL,
    version        TEXT NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    UNIQUE (source, version)
);

CREATE TABLE minutes_task_links (
    source         TEXT NOT NULL,
    version        TEXT NOT NULL,
    fragment       TEXT NOT NULL,
    excerpt        TEXT NOT NULL,
    location       TEXT NOT NULL,
    task_id        TEXT NOT NULL REFERENCES tasks (id),
    title          TEXT NOT NULL,
    description    TEXT,
    PRIMARY KEY (source, version, fragment),
    FOREIGN KEY (source, version) REFERENCES minutes_imports (source, version)
);
CREATE INDEX minutes_task_links_task ON minutes_task_links (task_id);
