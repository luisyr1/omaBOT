-- El autor histórico se conserva aunque se retire el bot del equipo.
CREATE TABLE channel_page_versions (
    id          TEXT    NOT NULL,
    version     INTEGER NOT NULL CHECK (version > 0),
    channel_id  TEXT    NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    author_id   TEXT    NOT NULL,
    title       TEXT    NOT NULL,
    markdown    TEXT    NOT NULL,
    PRIMARY KEY (id, version)
) WITHOUT ROWID;

-- Una entrada por página para listar sin recorrer su historial.
CREATE INDEX channel_pages_first ON channel_page_versions (channel_id, id) WHERE version = 1;
