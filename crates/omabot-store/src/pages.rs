use omabot_proto::{BotId, CHANNEL_PAGES_BATCH, ChannelId, ChannelPage, ChannelPageSummary};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Result, Store, parse_uuid};

impl Store {
    pub fn create_channel_page(
        &self,
        channel: ChannelId,
        author: BotId,
        title: &str,
        markdown: &str,
    ) -> Result<Uuid> {
        let id = crate::new_id();
        self.conn.execute(
            "INSERT INTO channel_page_versions (id, version, channel_id, author_id, title, markdown)
             VALUES (?1, 1, ?2, ?3, ?4, ?5)",
            params![id.to_string(), channel.to_string(), author.to_string(), title, markdown],
        )?;
        Ok(id)
    }

    /// Añade una revisión de forma atómica; nunca modifica una anterior. Devuelve None
    /// si el ID no identifica una página del canal que pertenezca a ese bot.
    pub fn revise_channel_page(
        &self,
        channel: ChannelId,
        author: BotId,
        id: Uuid,
        title: &str,
        markdown: &str,
    ) -> Result<Option<u32>> {
        Ok(self.conn.query_row(
            "INSERT INTO channel_page_versions (id, version, channel_id, author_id, title, markdown)
             SELECT id, version + 1, channel_id, author_id, ?4, ?5
             FROM channel_page_versions WHERE id = ?1 AND channel_id = ?2 AND author_id = ?3
             ORDER BY version DESC LIMIT 1 RETURNING version",
            params![id.to_string(), channel.to_string(), author.to_string(), title, markdown],
            |r| r.get(0),
        ).optional()?)
    }

    pub fn channel_pages(
        &self,
        channel: ChannelId,
        before: Option<Uuid>,
    ) -> Result<(Vec<ChannelPageSummary>, Option<Uuid>)> {
        // «g» nunca es parte de un UUID canónico y ordena después de todos ellos.
        let before = before.map_or_else(|| "g".to_owned(), |id| id.to_string());
        let mut stmt = self.conn.prepare(
            "SELECT page.id, latest.title, latest.version
             FROM channel_page_versions page
             JOIN channel_page_versions latest
               ON latest.id = page.id AND latest.version =
                 (SELECT MAX(version) FROM channel_page_versions WHERE id = page.id)
             WHERE page.channel_id = ?1 AND page.version = 1 AND page.id < ?2
             ORDER BY page.id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![
                channel.to_string(),
                before,
                (CHANNEL_PAGES_BATCH + 1) as i64
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut pages = Vec::new();
        let mut next_before = None;
        for row in rows {
            let (id, title, version) = row?;
            if pages.len() == CHANNEL_PAGES_BATCH {
                next_before = pages.last().map(|p: &ChannelPageSummary| p.id);
                break;
            }
            pages.push(ChannelPageSummary {
                id: parse_uuid(&id)?,
                title,
                version,
            });
        }
        Ok((pages, next_before))
    }

    pub fn channel_page(&self, channel: ChannelId, id: Uuid) -> Result<Option<ChannelPage>> {
        Ok(self
            .conn
            .query_row(
                "SELECT title, version, markdown FROM channel_page_versions
             WHERE id = ?1 AND channel_id = ?2 ORDER BY version DESC LIMIT 1",
                params![id.to_string(), channel.to_string()],
                |r| {
                    Ok(ChannelPage {
                        summary: ChannelPageSummary {
                            id,
                            title: r.get(0)?,
                            version: r.get(1)?,
                        },
                        markdown: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_latest_revision_is_visible_and_history_is_preserved() {
        let s = Store::open_in_memory().unwrap();
        let channel = s.create_channel("taller").unwrap().id;
        let other_channel = s.create_channel("patio").unwrap().id;
        let bot = Uuid::now_v7();
        let id = s
            .create_channel_page(channel, bot, "Informe", "Antes")
            .unwrap();
        for (target, author) in [(other_channel, bot), (channel, Uuid::now_v7())] {
            assert_eq!(
                s.revise_channel_page(target, author, id, "Ajeno", "No")
                    .unwrap(),
                None
            );
        }
        assert_eq!(
            s.revise_channel_page(channel, bot, id, "Nuevo título", "Después")
                .unwrap(),
            Some(2)
        );
        let page = s.channel_page(channel, id).unwrap().unwrap();
        assert_eq!(
            page.summary,
            ChannelPageSummary {
                id,
                title: "Nuevo título".into(),
                version: 2
            }
        );
        assert_eq!(page.markdown, "Después");
        assert_eq!(
            s.channel_pages(channel, None).unwrap(),
            (vec![page.summary], None)
        );
        assert!(s.channel_page(other_channel, id).unwrap().is_none());
        assert!(s.channel_pages(other_channel, None).unwrap().0.is_empty());
        let old: (String, String) = s
            .conn
            .query_row(
                "SELECT title, markdown FROM channel_page_versions WHERE id = ?1 AND version = 1",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(old, ("Informe".into(), "Antes".into()));
    }

    #[test]
    fn listing_paginates_without_duplicates_when_a_page_is_revised() {
        let s = Store::open_in_memory().unwrap();
        let channel = s.create_channel("taller").unwrap().id;
        let bot = Uuid::now_v7();
        let mut ids: Vec<_> = (0..=CHANNEL_PAGES_BATCH)
            .map(|_| {
                s.create_channel_page(channel, bot, "Informe", "Texto")
                    .unwrap()
            })
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let (first, next) = s.channel_pages(channel, None).unwrap();
        assert_eq!(next, Some(ids[CHANNEL_PAGES_BATCH - 1]));
        let oldest = ids[CHANNEL_PAGES_BATCH];
        s.revise_channel_page(channel, bot, oldest, "Otro título", "Cambio")
            .unwrap();
        let (second, next) = s.channel_pages(channel, next).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].version, 2);
        assert_eq!(next, None);
        assert_eq!(
            first
                .into_iter()
                .chain(second)
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            ids
        );
    }
}
