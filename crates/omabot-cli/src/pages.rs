use std::io::{self, IsTerminal};

use omabot_proto::{Reply, Request};

use crate::{Conn, Res};

pub(crate) fn run(args: &[String]) -> Res<()> {
    let english = crate::help_is_english(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_MESSAGES").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    );
    let mut conn = None;
    run_with(
        args,
        english,
        io::stdout().is_terminal(),
        |request| {
            let connection = match &mut conn {
                Some(connection) => connection,
                None => conn.insert(Conn::open()?),
            };
            connection.request(request)
        },
        |text| print!("{text}"),
    )
}

fn run_with(
    args: &[String],
    english: bool,
    terminal: bool,
    mut request: impl FnMut(Request) -> Res<Reply>,
    mut output: impl FnMut(&str),
) -> Res<()> {
    let message = |es, en| if english { en } else { es };
    match args {
        [action, channel] if action == "listar" => {
            let mut before = None;
            loop {
                let Reply::ChannelPages { pages, next_before } =
                    request(Request::ListChannelPages {
                        channel: channel.clone(),
                        before,
                    })?
                else {
                    return Err(message(
                        "respuesta inesperada al listar las páginas",
                        "unexpected response when listing pages",
                    )
                    .into());
                };
                if before.is_none() && pages.is_empty() {
                    output(message(
                        "No hay páginas en este canal.\n",
                        "There are no pages in this channel.\n",
                    ));
                }
                for page in pages {
                    output(&format!("{}  v{}  {}\n", page.id, page.version, page.title));
                }
                if next_before.is_none() {
                    return Ok(());
                }
                before = next_before;
            }
        }
        [action, channel, id] if action == "leer" => {
            let page_id = id.parse().map_err(|_| {
                message(
                    "el ID de la página debe ser un UUID",
                    "the page ID must be a UUID",
                )
            })?;
            let Reply::ChannelPage { page } = request(Request::GetChannelPage {
                channel: channel.clone(),
                page_id,
            })?
            else {
                return Err(message(
                    "respuesta inesperada al leer la página",
                    "unexpected response when reading the page",
                )
                .into());
            };
            // El Markdown proviene del bot. En un terminal no se interpretan sus controles.
            let mut markdown = page.markdown;
            if terminal {
                markdown.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
            }
            output(&markdown);
            Ok(())
        }
        _ => Err(message(
            "uso: omabot paginas listar CANAL | omabot paginas leer CANAL ID",
            "usage: omabot paginas listar CHANNEL | omabot paginas leer CHANNEL ID",
        )
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{ChannelPage, ChannelPageSummary};

    const ID: &str = "00000000-0000-0000-0000-000000000001";

    fn simulate(
        args: &[&str],
        english: bool,
        terminal: bool,
        request: impl FnMut(Request) -> Res<Reply>,
    ) -> Res<String> {
        let args: Vec<_> = args.iter().map(|arg| arg.to_string()).collect();
        let mut output = String::new();
        run_with(&args, english, terminal, request, |s| output.push_str(s))?;
        Ok(output)
    }

    #[test]
    fn localized_messages() {
        for english in [false, true] {
            let check = |args: &[&str], es: &str, en: &str| {
                let error = simulate(args, english, false, |_| panic!()).unwrap_err();
                assert_eq!(error, if english { en } else { es });
            };
            check(
                &[],
                "uso: omabot paginas listar CANAL | omabot paginas leer CANAL ID",
                "usage: omabot paginas listar CHANNEL | omabot paginas leer CHANNEL ID",
            );
            check(
                &["leer", "demo", "x"],
                "el ID de la página debe ser un UUID",
                "the page ID must be a UUID",
            );
            let list = ["listar", "demo"];
            let empty = simulate(&list, english, false, |_| {
                Ok(Reply::ChannelPages {
                    pages: vec![],
                    next_before: None,
                })
            })
            .unwrap();
            assert_eq!(
                empty,
                if english {
                    "There are no pages in this channel.\n"
                } else {
                    "No hay páginas en este canal.\n"
                }
            );
            let unexpected =
                |args: &[&str]| simulate(args, english, false, |_| Ok(Reply::Done)).unwrap_err();
            assert_eq!(
                unexpected(&list),
                if english {
                    "unexpected response when listing pages"
                } else {
                    "respuesta inesperada al listar las páginas"
                }
            );
            assert_eq!(
                unexpected(&["leer", "demo", ID]),
                if english {
                    "unexpected response when reading the page"
                } else {
                    "respuesta inesperada al leer la página"
                }
            );
        }
    }

    #[test]
    fn preserves_page_content_and_cursor() {
        let summary = ChannelPageSummary {
            id: ID.parse().unwrap(),
            title: "Índice".into(),
            version: 3,
        };
        let mut calls = 0;
        let list = simulate(&["listar", "demo"], true, false, |request| {
            let Request::ListChannelPages { before, .. } = request else {
                panic!()
            };
            calls += 1;
            assert_eq!(before, (calls == 2).then_some(summary.id));
            Ok(Reply::ChannelPages {
                pages: if calls == 1 {
                    vec![summary.clone()]
                } else {
                    vec![]
                },
                next_before: (calls == 1).then_some(summary.id),
            })
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(list, format!("{ID}  v3  Índice\n"));

        let markdown = "# Índice\n\tTexto\x1b";
        for (terminal, expected) in [(false, markdown), (true, "# Índice\n\tTexto")] {
            let read = simulate(&["leer", "demo", ID], true, terminal, |_| {
                Ok(Reply::ChannelPage {
                    page: ChannelPage {
                        summary: summary.clone(),
                        markdown: markdown.into(),
                    },
                })
            })
            .unwrap();
            assert_eq!(read, expected);
        }
    }
}
