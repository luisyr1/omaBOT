//! Skills activas de cada bot (#190). Las skills viven en disco (`<datos>/skills`); aquí solo
//! se guarda qué nombres tiene activos cada bot, en orden.

use omabot_proto::BotId;
use rusqlite::params;

use crate::{Result, Store};

impl Store {
    /// Skills activas de `bot`, en el orden en que se activaron.
    pub fn bot_skills(&self, bot: BotId) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT skill FROM bot_skills WHERE bot_id = ?1 ORDER BY position")?;
        let rows = st.query_map([bot.to_string()], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Detecta incluso asignaciones a skills externas que ya no están en disco.
    pub fn skill_is_assigned(&self, skill: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM bot_skills WHERE skill = ?1)",
            [skill],
            |r| r.get(0),
        )?)
    }

    /// Sustituye las skills activas de `bot` (sin repetir; se queda la primera aparición).
    pub fn set_bot_skills(&self, bot: BotId, skills: &[String]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM bot_skills WHERE bot_id = ?1",
            [bot.to_string()],
        )?;
        let mut seen = std::collections::HashSet::new();
        for (i, s) in skills
            .iter()
            .filter(|s| seen.insert(s.as_str()))
            .enumerate()
        {
            tx.execute(
                "INSERT INTO bot_skills (bot_id, skill, position) VALUES (?1, ?2, ?3)",
                params![bot.to_string(), s, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Activa `skill` en `bot` al final de su lista (si no la tenía ya).
    pub fn add_bot_skill(&self, bot: BotId, skill: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO bot_skills (bot_id, skill, position) \
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position) + 1, 0) FROM bot_skills \
                              WHERE bot_id = ?1))",
            params![bot.to_string(), skill],
        )?;
        Ok(())
    }

    /// Desactiva `skill` en todos los bots (se ha borrado de la biblioteca). Devuelve los bots
    /// que la tenían.
    pub fn remove_skill_everywhere(&self, skill: &str) -> Result<Vec<BotId>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT bot_id FROM bot_skills WHERE skill = ?1")?;
        let bots = st
            .query_map([skill], |r| r.get::<_, String>(0))?
            .map(|r| crate::parse_uuid(&r?))
            .collect::<Result<Vec<_>>>()?;
        self.conn
            .execute("DELETE FROM bot_skills WHERE skill = ?1", [skill])?;
        Ok(bots)
    }
}

#[cfg(test)]
mod tests {
    use crate::{DB_FILE, Store, migrations};
    use rusqlite::Connection;

    #[test]
    fn migration_keeps_suggestions_and_allows_skill_kind() {
        let tmp = crate::tests::tmp_dir("0026");
        let dir = tmp.path().to_path_buf();
        let before = migrations::version_with("CREATE TABLE bot_skills") - 1;
        let bot = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            // Los disparadores de búsqueda (0025) llaman a la función de indexado.
            crate::search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            let bot = s.create_bot("Pixel", "fake").unwrap();
            s.conn
                .execute(
                    "INSERT INTO suggestions (id, bot_id, kind, title, detail, dedupe_key, \
                     state, created_at_ms) VALUES ('s1', ?1, 'task', 't', 'd', 'k', \
                     'pending', 5)",
                    [bot.id.to_string()],
                )
                .unwrap();
            bot
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        let n: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM suggestions WHERE id = 's1' AND payload IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(s.pending_suggestions(bot.id).unwrap(), 1);
    }

    #[test]
    fn bot_skills_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        assert!(s.bot_skills(bot.id).unwrap().is_empty());
        s.set_bot_skills(bot.id, &["b".into(), "a".into(), "b".into()])
            .unwrap();
        assert_eq!(s.bot_skills(bot.id).unwrap(), ["b", "a"]);
        s.add_bot_skill(bot.id, "c").unwrap();
        s.add_bot_skill(bot.id, "a").unwrap();
        assert_eq!(s.bot_skills(bot.id).unwrap(), ["b", "a", "c"]);
        assert_eq!(s.remove_skill_everywhere("a").unwrap(), vec![bot.id]);
        assert_eq!(s.bot_skills(bot.id).unwrap(), ["b", "c"]);
    }
}
