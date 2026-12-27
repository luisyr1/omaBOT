//! Todo lo que la base dice de un bot, resumido por tabla (#1604).
//!
//! Sirve para saber si un bot sigue tal como lo dejó una importación. Se mira al revés que una
//! lista de casos: cualquier tabla que lo nombre cuenta, también las que se añadan después.

use std::collections::BTreeMap;

use omabot_proto::BotId;
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};

use crate::{Result, Store};

/// Registros de lo que pasa, que no son trabajo ni configuración del bot, o que tienen su propia
/// comprobación al retirar un paquete.
const SKIPPED: &[&str] = &[
    "action_receipts",
    "engine_usage",
    "events",
    "messages",
    "pack_installs",
    "pack_items",
    "pack_removals",
    "profile_proposals",
    "search_docs",
    "timeline",
];

/// De estas solo cuenta lo que se ha elegido: lo demás lo apunta el daemon en cada repaso.
const CONFIG_ONLY: &[&str] = &["bot_memory_tidy", "bot_rounds"];

impl Store {
    /// Huella por tabla de las filas que nombran a `bot`. Las tablas sin ninguna no salen.
    pub fn bot_footprint(&self, bot: BotId) -> Result<BTreeMap<String, String>> {
        let id = bot.to_string();
        let tables: Vec<String> = self
            .conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table'
                 AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'search_fts%' ORDER BY name",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = BTreeMap::new();
        for table in tables {
            if SKIPPED.contains(&table.as_str()) {
                continue;
            }
            let columns: Vec<String> = self
                .conn
                .prepare("SELECT name FROM pragma_table_info(?1)")?
                .query_map([&table], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let quoted: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
            let named = quoted
                .iter()
                .map(|c| format!("instr(coalesce({c}, ''), ?1) > 0"))
                .collect::<Vec<_>>()
                .join(" OR ");
            let (what, extra) = if CONFIG_ONLY.contains(&table.as_str()) {
                ("\"config\"".to_owned(), " AND \"config\" IS NOT NULL")
            } else {
                (quoted.join(", "), "")
            };
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {what} FROM \"{table}\" WHERE ({named}){extra}"
            ))?;
            let width = stmt.column_count();
            let mut rows = stmt.query([&id])?;
            let mut prints: Vec<[u8; 32]> = Vec::new();
            while let Some(row) = rows.next()? {
                let mut hash = Sha256::new();
                for i in 0..width {
                    let (kind, bytes): (u8, Vec<u8>) = match row.get_ref(i)? {
                        ValueRef::Null => (0, Vec::new()),
                        ValueRef::Integer(n) => (1, n.to_le_bytes().to_vec()),
                        ValueRef::Real(n) => (2, n.to_le_bytes().to_vec()),
                        ValueRef::Text(t) => (3, t.to_vec()),
                        ValueRef::Blob(b) => (4, b.to_vec()),
                    };
                    hash.update([kind]);
                    hash.update((bytes.len() as u64).to_le_bytes());
                    hash.update(&bytes);
                }
                prints.push(hash.finalize().into());
            }
            if prints.is_empty() {
                continue;
            }
            prints.sort_unstable();
            out.insert(table, format!("{:x}", Sha256::digest(prints.concat())));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use omabot_proto::BotSpec;

    use crate::Store;

    #[test]
    fn any_row_that_names_the_bot_counts() {
        let store = Store::open_in_memory().unwrap();
        let (bot, _) = store
            .create_bot_with_channel(&BotSpec::new("Lola"))
            .unwrap();
        let (other, _) = store
            .create_bot_with_channel(&BotSpec::new("Vera"))
            .unwrap();
        let before = store.bot_footprint(bot.id).unwrap();
        assert!(before.contains_key("bots") && before.contains_key("channels"));

        // Lo de otro bot no cambia nada, ni los apuntes de un repaso.
        store.put_setting("otro", &other.id.to_string()).unwrap();
        store
            .put_round(bot.id, &crate::StoredRound::default())
            .unwrap();
        assert_eq!(store.bot_footprint(bot.id).unwrap(), before);

        store
            .put_setting(&format!("cualquiera.{}", bot.id), "x")
            .unwrap();
        let after = store.bot_footprint(bot.id).unwrap();
        assert_ne!(after, before);
        assert!(after.contains_key("daemon_settings"));
    }
}
