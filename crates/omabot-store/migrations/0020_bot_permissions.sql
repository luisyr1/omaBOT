-- Motor de permisos por bot (#69).
--
-- `bots.permissions`: las reglas `allow`/`ask`/`deny` del bot, en orden, como lista JSON
-- (`[{"tool":"Bash","scope":"git status*","effect":"allow"}, …]`). Los bots que ya existían
-- empiezan sin reglas, es decir, como hasta ahora: todo lo que pide el motor se pregunta.
--
-- `bot_versions.source` admite además `approval`: la versión que registra una regla creada al
-- responder «siempre» a una petición de permiso. SQLite no deja cambiar un CHECK, así que la
-- tabla se reconstruye con los mismos datos.

ALTER TABLE bots ADD COLUMN permissions TEXT NOT NULL DEFAULT '[]';

CREATE TABLE bot_versions_new (
    bot_id          TEXT NOT NULL REFERENCES bots (id),
    version         INTEGER NOT NULL,
    config          TEXT NOT NULL,
    source          TEXT NOT NULL
                    CHECK (source IN ('initial', 'manual', 'proposal', 'revert', 'approval')),
    proposal_id     TEXT,
    reverted_to     INTEGER,
    created_at_ms   INTEGER NOT NULL,
    PRIMARY KEY (bot_id, version)
);
INSERT INTO bot_versions_new (bot_id, version, config, source, proposal_id, reverted_to,
                              created_at_ms)
    SELECT bot_id, version, config, source, proposal_id, reverted_to, created_at_ms
    FROM bot_versions;
DROP TABLE bot_versions;
ALTER TABLE bot_versions_new RENAME TO bot_versions;
