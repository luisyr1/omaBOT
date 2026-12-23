//! Referencias locales a entradas de gestores: solo IDs opacos y metadatos elegidos.

use omabot_proto::vault::PasswordManagerLink;
use rusqlite::params;
use uuid::Uuid;

use crate::{Result, Store};

impl Store {
    /// Vincula una entrada ya seleccionada por la persona; no consulta ni copia sus campos.
    pub fn link_password_manager_item(
        &self,
        account_id: &str,
        vault_id: &str,
        item_id: &str,
        site: &str,
        alias: &str,
        created_at_ms: i64,
    ) -> Result<(PasswordManagerLink, bool)> {
        let id = Uuid::now_v7().to_string();
        let inserted = self.conn.execute(
            "INSERT INTO password_manager_links
             (id, provider, account_id, vault_id, item_id, site, alias, created_at_ms)
             VALUES (?1, '1password', ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(provider, account_id, vault_id, item_id, site) DO NOTHING",
            params![
                id,
                account_id,
                vault_id,
                item_id,
                site,
                alias,
                created_at_ms
            ],
        )?;
        self.conn.query_row(
            "SELECT id, site, alias, created_at_ms FROM password_manager_links
             WHERE provider='1password' AND account_id=?1 AND vault_id=?2 AND item_id=?3 AND site=?4",
            params![account_id, vault_id, item_id, site],
            |r| Ok(PasswordManagerLink { id: r.get(0)?, site: r.get(1)?, alias: r.get(2)?, created_at_ms: r.get(3)? }),
        ).map(|link| (link, inserted == 1)).map_err(Into::into)
    }

    /// Comprueba la referencia completa sin exponer los identificadores al cliente.
    pub fn matches_password_manager_link(
        &self,
        id: &str,
        site: &str,
        profile: &str,
        vault: &str,
        item: &str,
    ) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM password_manager_links WHERE id=?1 AND site=?2
             AND provider='1password' AND account_id=?3 AND vault_id=?4 AND item_id=?5)",
            params![id, site, profile, vault, item],
            |row| row.get(0),
        )?)
    }

    /// Lista solo alias y sitio, en orden estable.
    pub fn password_manager_links(&self) -> Result<Vec<PasswordManagerLink>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, site, alias, created_at_ms FROM password_manager_links ORDER BY site, alias, id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(PasswordManagerLink {
                id: r.get(0)?,
                site: r.get(1)?,
                alias: r.get(2)?,
                created_at_ms: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Desvincula por ID opaco; nunca elimina ni modifica la entrada original.
    pub fn unlink_password_manager_item(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM password_manager_links WHERE id=?1", [id])?
            > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_survive_reopening_without_changing_legacy_vault() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        db.put_setting("credential_vault", "[]").unwrap();
        let add = |account| {
            db.link_password_manager_item(account, "vault", "item", "portal.example", "Portal", 42)
                .unwrap()
                .0
                .id
        };
        let first = add("a");
        assert_eq!(first, add("a"));
        let second = add("b");
        assert_ne!(first, second);
        drop(db);
        let db = Store::open(dir.path()).unwrap();
        assert_eq!(db.password_manager_links().unwrap().len(), 2);
        assert!(db.unlink_password_manager_item(&first).unwrap());
        assert!(!db.unlink_password_manager_item(&first).unwrap());
        assert_eq!(db.password_manager_links().unwrap()[0].id, second);
        assert_eq!(
            db.get_setting("credential_vault").unwrap().as_deref(),
            Some("[]")
        );
    }
}
