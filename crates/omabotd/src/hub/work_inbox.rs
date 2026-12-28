use omabot_proto::{
    Bot, ErrorCode,
    work_inbox::{
        Item, MAX_BYTES, MAX_DATE_BYTES, MAX_DETAIL_BYTES, MAX_GROUP_BYTES, MAX_ID_BYTES,
        MAX_ITEMS, MAX_TITLE_BYTES, MAX_URL_BYTES,
    },
};

use super::{Failure, Hub, bad};

impl Hub {
    pub(crate) fn publish_work_inbox(
        &self,
        bot: &Bot,
        items: &[Item],
    ) -> Result<(i64, usize), Failure> {
        if items.len() > MAX_ITEMS {
            return Err(bad(format!(
                "la bandeja admite como máximo {MAX_ITEMS} tareas"
            )));
        }
        let bytes = serde_json::to_vec(items).map_err(|error| bad(error.to_string()))?;
        if bytes.len() > MAX_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                format!("la bandeja supera el límite de {} KiB", MAX_BYTES / 1024),
            ));
        }
        for item in items {
            if item.id.trim().is_empty()
                || item.id.len() > MAX_ID_BYTES
                || item.id.chars().any(char::is_control)
            {
                return Err(bad(format!(
                    "cada id debe ocupar entre 1 y {MAX_ID_BYTES} bytes"
                )));
            }
            if item.title.trim().is_empty()
                || item.title.len() > MAX_TITLE_BYTES
                || item.title.chars().any(char::is_control)
            {
                return Err(bad(format!(
                    "cada título debe ocupar entre 1 y {MAX_TITLE_BYTES} bytes y una línea"
                )));
            }
            check_optional_text(item.group.as_deref(), MAX_GROUP_BYTES, "grupo")?;
            check_optional_text(item.detail.as_deref(), MAX_DETAIL_BYTES, "detalle")?;
            check_optional_text(item.date.as_deref(), MAX_DATE_BYTES, "fecha")?;
            if let Some(url) = item.url.as_deref() {
                if url.len() > MAX_URL_BYTES {
                    return Err(bad(format!(
                        "cada enlace admite como máximo {MAX_URL_BYTES} bytes"
                    )));
                }
                if url.chars().any(char::is_control) {
                    return Err(bad("el enlace contiene caracteres de control"));
                }
                let parsed = reqwest::Url::parse(url)
                    .map_err(|_| bad("el enlace debe ser una URL http(s) válida"))?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                    return Err(bad("el enlace debe ser una URL http(s) válida"));
                }
                if !parsed.username().is_empty() || parsed.password().is_some() {
                    return Err(bad("el enlace no puede llevar usuario ni contraseña"));
                }
            }
            self.check_bot_publication(&item.id)?;
            self.check_bot_publication(&item.title)?;
            for value in [
                item.group.as_deref(),
                item.detail.as_deref(),
                item.url.as_deref(),
                item.date.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                self.check_bot_publication(value)?;
            }
        }

        let now = omabot_proto::now_ms();
        let (revision, changed) = self.dbx(|store| store.replace_work_inbox(bot.id, items, now))?;
        if changed {
            self.emit(omabot_proto::Event::WorkInboxUpdated {
                bot_id: bot.id,
                revision,
                count: items.len(),
            });
        }
        Ok((revision, items.len()))
    }
}

fn check_optional_text(value: Option<&str>, max: usize, label: &str) -> Result<(), Failure> {
    if let Some(value) = value
        && (value.len() > max || value.chars().any(char::is_control))
    {
        return Err(bad(format!(
            "el {label} supera el límite de {max} bytes o contiene controles"
        )));
    }
    Ok(())
}
