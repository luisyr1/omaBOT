CREATE TABLE pack_removals (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    pack          TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('bot', 'channel', 'skill')),
    ref           TEXT NOT NULL,
    preview_id    TEXT NOT NULL,
    removed_at_ms INTEGER NOT NULL
);

CREATE INDEX pack_removals_by_pack ON pack_removals (pack, id);
