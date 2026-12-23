-- Referencias opacas y metadatos mínimos; no almacena catálogo ni valores del gestor.
CREATE TABLE password_manager_links (
    id TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL CHECK (provider = '1password'),
    account_id TEXT NOT NULL,
    vault_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    site TEXT NOT NULL,
    alias TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (provider, account_id, vault_id, item_id, site)
);
CREATE INDEX password_manager_links_site ON password_manager_links(site, alias);
