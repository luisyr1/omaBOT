//! Cuentas conectadas (#1654): metadatos y la referencia opaca al llavero, nunca un token.

use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConnectionState {
    Active,
    /// El proveedor ya no acepta el permiso guardado.
    NeedsReconnect,
    /// Tampoco reconoce la llave de la persona.
    NeedsKey,
}

impl ConnectionState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::NeedsReconnect => "needs_reconnect",
            Self::NeedsKey => "needs_key",
        }
    }
}

/// Sin `Debug`: la cuenta es un dato de la persona.
#[derive(Clone)]
pub struct Connection {
    pub id: String,
    pub account: String,
    pub scopes: String,
    pub credential_ref: String,
    pub state: ConnectionState,
    /// Número del proyecto de su llave, o vacío si no se reconoce.
    pub project: String,
    /// La persona ha dicho que es suya.
    pub confirmed: bool,
    pub created_at_ms: i64,
}

impl Store {
    /// La cuenta de `provider`. De momento, como mucho una.
    pub fn connection(&self, provider: &str) -> Result<Option<Connection>> {
        self.conn
            .query_row(
                "SELECT id, account, scopes, credential_ref, state, created_at_ms,
                        project, confirmed
                 FROM connections WHERE provider=?1",
                [provider],
                |r| {
                    Ok(Connection {
                        id: r.get(0)?,
                        account: r.get(1)?,
                        scopes: r.get(2)?,
                        credential_ref: r.get(3)?,
                        state: match r.get::<_, String>(4)?.as_str() {
                            "active" => ConnectionState::Active,
                            "needs_key" => ConnectionState::NeedsKey,
                            _ => ConnectionState::NeedsReconnect,
                        },
                        created_at_ms: r.get(5)?,
                        project: r.get(6)?,
                        confirmed: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Guarda la cuenta de `provider` en el sitio de la que hubiera.
    pub fn put_connection(&self, provider: &str, connection: &Connection, now: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM connections WHERE provider=?1", [provider])?;
        tx.execute(
            "INSERT INTO connections
             (id, provider, account, scopes, credential_ref, state, created_at_ms, updated_at_ms,
              project, confirmed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                connection.id,
                provider,
                connection.account,
                connection.scopes,
                connection.credential_ref,
                connection.state.as_str(),
                connection.created_at_ms,
                now,
                connection.project,
                connection.confirmed
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// `false` si esa credencial ya no es la de la cuenta: quien la leyó llega tarde.
    pub fn set_connection_state(
        &self,
        credential_ref: &str,
        state: ConnectionState,
        now: i64,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE connections SET state=?2, updated_at_ms=?3 WHERE credential_ref=?1",
            params![credential_ref, state.as_str(), now],
        )? > 0)
    }

    /// La persona reconoce `account`. `false` si la conectada ya es otra.
    pub fn confirm_connection(&self, provider: &str, account: &str, now: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE connections SET confirmed=1, updated_at_ms=?3 WHERE provider=?1 AND account=?2",
            params![provider, account, now],
        )? > 0)
    }

    /// Cambia la referencia al llavero cuando el proveedor renueva el permiso.
    pub fn swap_connection_credential(&self, old: &str, new: &str, now: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE connections SET credential_ref=?2, updated_at_ms=?3 WHERE credential_ref=?1",
            params![old, new, now],
        )? > 0)
    }

    pub fn delete_connection(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM connections WHERE id=?1", [id])?
            > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_account_per_provider_survives_reopening_and_late_writers_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        assert!(db.connection("google").unwrap().is_none());
        let mut one = Connection {
            id: "uno".into(),
            account: "vega@ejemplo.test".into(),
            scopes: "a b".into(),
            credential_ref: "ref-1".into(),
            state: ConnectionState::Active,
            project: "482100".into(),
            confirmed: false,
            created_at_ms: 1,
        };
        db.put_connection("google", &one, 1).unwrap();
        one.credential_ref = "ref-2".into();
        db.put_connection("google", &one, 2).unwrap();
        drop(db);
        let db = Store::open(dir.path()).unwrap();
        let late = ConnectionState::NeedsReconnect;
        assert!(!db.set_connection_state("ref-1", late, 3).unwrap());
        let saved = db.connection("google").unwrap().unwrap();
        assert_eq!(saved.credential_ref, "ref-2");
        assert_eq!(saved.state, ConnectionState::Active);
        assert_eq!((saved.project.as_str(), saved.confirmed), ("482100", false));
        assert!(
            !db.confirm_connection("google", "otra@ejemplo.test", 3)
                .unwrap()
        );
        assert!(!db.connection("google").unwrap().unwrap().confirmed);
        assert!(
            db.confirm_connection("google", "vega@ejemplo.test", 3)
                .unwrap()
        );
        assert!(db.connection("google").unwrap().unwrap().confirmed);
        assert!(db.swap_connection_credential("ref-2", "ref-3", 4).unwrap());
        assert!(!db.swap_connection_credential("ref-2", "ref-4", 5).unwrap());
        for state in [ConnectionState::NeedsKey, ConnectionState::NeedsReconnect] {
            assert!(db.set_connection_state("ref-3", state, 6).unwrap());
            assert_eq!(db.connection("google").unwrap().unwrap().state, state);
        }
        assert!(db.delete_connection("uno").unwrap());
        assert!(db.connection("google").unwrap().is_none());
    }
}
