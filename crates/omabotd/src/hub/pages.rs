use omabot_proto::{Bot, Channel, ErrorCode, MAX_PAGE_MARKDOWN_BYTES, MAX_PAGE_TITLE_BYTES};
use uuid::Uuid;

use super::{Failure, Hub, bad, not_found};

impl Hub {
    pub(super) fn resolve_page_channel(&self, reference: &str) -> Result<Channel, Failure> {
        self.dbx(|s| s.find_channel(reference))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))
    }

    pub(crate) fn publish_channel_page(
        &self,
        bot: &Bot,
        channel_ref: &str,
        page_id: Option<Uuid>,
        title: &str,
        markdown: &str,
    ) -> Result<(Uuid, u32), Failure> {
        let title = title.trim();
        if title.is_empty()
            || title.len() > MAX_PAGE_TITLE_BYTES
            || title.chars().any(char::is_control)
        {
            return Err(bad(format!(
                "el título debe estar en una línea y ocupar entre 1 y {MAX_PAGE_TITLE_BYTES} bytes"
            )));
        }
        if markdown.len() > MAX_PAGE_MARKDOWN_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                format!(
                    "la página ocupa más de {} KiB",
                    MAX_PAGE_MARKDOWN_BYTES / 1024
                ),
            ));
        }
        if markdown.trim().is_empty() {
            return Err(bad("la página no puede estar vacía"));
        }
        let channel = self.resolve_page_channel(channel_ref)?;
        if channel.archived {
            return Err(bad("no se puede publicar en un canal archivado"));
        }
        let member = if let Some(owner) = channel.bot_id {
            owner == bot.id
        } else {
            channel.members.is_empty() || channel.members.contains(&bot.id)
        };
        if !member {
            return Err((
                ErrorCode::Forbidden,
                "el bot no pertenece a ese canal".into(),
            ));
        }
        self.check_bot_publication(title)?;
        self.check_bot_publication(markdown)?;
        if let Some(id) = page_id {
            let version = self
                .dbx(|s| s.revise_channel_page(channel.id, bot.id, id, title, markdown))?
                .ok_or_else(|| not_found("no existe una página tuya con ese ID en el canal"))?;
            Ok((id, version))
        } else {
            let id = self.dbx(|s| s.create_channel_page(channel.id, bot.id, title, markdown))?;
            Ok((id, 1))
        }
    }
}
