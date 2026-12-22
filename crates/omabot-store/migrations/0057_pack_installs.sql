CREATE TABLE pack_installs (
    id            TEXT PRIMARY KEY NOT NULL,
    pack          TEXT NOT NULL,
    version       INTEGER NOT NULL CHECK (version >= 1),
    content_hash  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE pack_items (
    install_id    TEXT NOT NULL REFERENCES pack_installs (id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK (kind IN ('bot', 'channel', 'skill')),
    ref           TEXT NOT NULL,
    installed_hash TEXT NOT NULL,
    PRIMARY KEY (install_id, kind, ref)
);

-- Los bots no se borran: se retiran con deleted_at_ms.
CREATE TRIGGER pack_items_bot_deleted
AFTER UPDATE OF deleted_at_ms ON bots
WHEN NEW.deleted_at_ms IS NOT NULL
BEGIN
    DELETE FROM pack_items WHERE kind = 'bot' AND ref = OLD.id;
END;

CREATE TRIGGER pack_items_channel_deleted
AFTER DELETE ON channels
BEGIN
    DELETE FROM pack_items WHERE kind = 'channel' AND ref = OLD.id;
END;
