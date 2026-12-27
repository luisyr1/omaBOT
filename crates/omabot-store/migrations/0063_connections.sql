-- Cuentas conectadas (#1654). Los tokens y la llave viven en el llavero: aquí, su referencia opaca.
CREATE TABLE connections (
    id TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    account TEXT NOT NULL,
    scopes TEXT NOT NULL,
    credential_ref TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK (state IN ('active', 'needs_reconnect', 'needs_key')),
    -- Número del proyecto de la llave: el principio del ID de cliente, que no es secreto.
    project TEXT NOT NULL,
    -- La persona ha dicho que la cuenta es suya. Hasta entonces no se lee nada.
    confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX connections_provider ON connections(provider);
