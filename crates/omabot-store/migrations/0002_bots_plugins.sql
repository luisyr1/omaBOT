-- Bots configurables, canales directos, configuración de motores y complementos.
-- Se aplica con las claves foráneas desactivadas (ver migrations.rs): `bots` se reconstruye
-- para ampliar el CHECK de `role` (SQLite no deja cambiarlo con ALTER TABLE).

CREATE TABLE bots_new (
    id             TEXT PRIMARY KEY NOT NULL,
    name           TEXT NOT NULL,
    role           TEXT NOT NULL CHECK (role IN ('coordinator', 'dev', 'reviewer', 'planner', 'custom')),
    engine         TEXT NOT NULL,
    model          TEXT,
    personality    TEXT,
    workdir        TEXT,
    -- JSON de MascotLook, o NULL.
    mascot         TEXT,
    -- JSON: lista de ids de complementos permitidos.
    plugins        TEXT NOT NULL DEFAULT '[]',
    -- Canal directo con el bot.
    channel_id     TEXT REFERENCES channels (id),
    mascot_seed    INTEGER NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    -- Bot retirado: deja de listarse, su historial se conserva.
    deleted_at_ms  INTEGER
);
INSERT INTO bots_new (id, name, role, engine, mascot_seed, created_at_ms)
    SELECT id, name, role, engine, mascot_seed, created_at_ms FROM bots;
DROP TABLE bots;
ALTER TABLE bots_new RENAME TO bots;
-- El nombre es único entre los bots activos; el de uno retirado se puede reutilizar.
CREATE UNIQUE INDEX bots_live_name ON bots (name) WHERE deleted_at_ms IS NULL;

-- El Coordinador sembrado pasa a llamarse Coordi y su conversación es #general.
UPDATE bots SET name = 'Coordi' WHERE role = 'coordinator' AND name = 'Coordinador';
UPDATE bots SET channel_id = (SELECT id FROM channels WHERE name = 'general')
    WHERE role = 'coordinator';

-- Canal directo: el bot con el que se habla en él.
ALTER TABLE channels ADD COLUMN bot_id TEXT REFERENCES bots (id);

-- Configuración no secreta de los motores de API. `secret_ref` apunta al llavero del sistema.
CREATE TABLE engine_configs (
    engine_id      TEXT PRIMARY KEY NOT NULL,
    base_url       TEXT,
    secret_ref     TEXT,
    updated_at_ms  INTEGER NOT NULL
);

-- Complementos (integraciones). `config`: JSON no secreto. `secret_refs`: JSON
-- {nombre: referencia en el llavero}; los valores nunca están aquí.
CREATE TABLE plugins (
    id             TEXT PRIMARY KEY NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('github', 'gitea')),
    display_name   TEXT NOT NULL,
    enabled        INTEGER NOT NULL DEFAULT 1,
    config         TEXT NOT NULL DEFAULT '{}',
    secret_refs    TEXT NOT NULL DEFAULT '{}',
    identity       TEXT,
    created_at_ms  INTEGER NOT NULL,
    updated_at_ms  INTEGER NOT NULL
);
