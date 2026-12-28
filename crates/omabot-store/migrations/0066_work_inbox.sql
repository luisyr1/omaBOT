CREATE TABLE work_inbox (
    bot_id TEXT PRIMARY KEY NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    items_json TEXT NOT NULL,
    revision INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
