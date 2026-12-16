use std::io::{self, IsTerminal};

use omabot_proto::{Reply, Request};

use crate::{Conn, Res};

pub(crate) fn run(args: &[String]) -> Res<()> {
    match args {
        [action, channel] if action == "listar" => {
            let mut conn = Conn::open()?;
            let mut before = None;
            loop {
                let Reply::ChannelPages { pages, next_before } =
                    conn.request(Request::ListChannelPages {
                        channel: channel.clone(),
                        before,
                    })?
                else {
                    return Err("respuesta inesperada al listar las páginas".into());
                };
                if before.is_none() && pages.is_empty() {
                    println!("No hay páginas en este canal.");
                }
                for page in pages {
                    println!("{}  v{}  {}", page.id, page.version, page.title);
                }
                if next_before.is_none() {
                    return Ok(());
                }
                before = next_before;
            }
        }
        [action, channel, id] if action == "leer" => {
            let page_id = id
                .parse()
                .map_err(|_| "el ID de la página debe ser un UUID")?;
            let Reply::ChannelPage { page } = Conn::open()?.request(Request::GetChannelPage {
                channel: channel.clone(),
                page_id,
            })?
            else {
                return Err("respuesta inesperada al leer la página".into());
            };
            // El Markdown proviene del bot. En un terminal no se interpretan sus controles.
            let mut markdown = page.markdown;
            if io::stdout().is_terminal() {
                markdown.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
            }
            print!("{markdown}");
            Ok(())
        }
        _ => Err("uso: omabot paginas listar CANAL | omabot paginas leer CANAL ID".into()),
    }
}
