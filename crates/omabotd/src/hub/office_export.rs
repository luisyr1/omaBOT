//! Modelo seguro de informe citado desde una página Markdown guardada.
//!
//! El Markdown es dato no confiable. Este corte solo reconoce una estructura pequeña y
//! nunca interpreta contenido como instrucciones ni carga recursos externos.
#![allow(dead_code)] // Modelo sin consumidor hasta el siguiente corte de exportación.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    pub title: String,
    pub revision: u32,
    pub sections: Vec<ReportSection>,
    pub footer: Option<String>,
    pub references: Vec<Reference>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportSection {
    pub heading: String,
    pub blocks: Vec<ReportBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReportBlock {
    Paragraph(String),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reference {
    pub number: usize,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Warning {
    LocalPath,
    PersonalMetadata,
    ExternalResource,
    DisallowedCitation,
}

/// Construye el modelo a partir del título y Markdown de la revisión actual de la página.
pub(crate) fn build_report(
    title: &str,
    revision: u32,
    markdown: &str,
    allowed_origins: &[&str],
) -> Report {
    let mut warnings = Vec::new();
    let mut references = Vec::new();
    let markdown = remove_html_comments(markdown, &mut warnings);
    let definitions: Vec<(String, String)> = markdown
        .lines()
        .filter_map(|line| footnote_definition(line.trim()))
        .map(|(label, url)| (label.to_owned(), url.to_owned()))
        .collect();
    let mut section = ReportSection {
        heading: String::new(),
        blocks: Vec::new(),
    };
    let mut sections = Vec::new();
    let mut footer = None;
    let mut lines = markdown.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if footnote_definition(trimmed).is_some() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("## ") {
            if !section.heading.is_empty() || !section.blocks.is_empty() {
                sections.push(section);
            }
            section = ReportSection {
                heading: clean_text(
                    heading.trim(),
                    &definitions,
                    allowed_origins,
                    &mut references,
                    &mut warnings,
                ),
                blocks: Vec::new(),
            };
            continue;
        }
        if trimmed.starts_with("# ") {
            continue;
        }
        if trimmed.starts_with('|') {
            let headers = split_row(trimmed)
                .into_iter()
                .map(|cell| {
                    clean_text(
                        &cell,
                        &definitions,
                        allowed_origins,
                        &mut references,
                        &mut warnings,
                    )
                })
                .collect();
            if lines.peek().is_some_and(|next| is_separator(next.trim())) {
                lines.next();
            }
            let mut rows = Vec::new();
            while lines
                .peek()
                .is_some_and(|next| next.trim().starts_with('|'))
            {
                rows.push(
                    split_row(lines.next().unwrap_or_default().trim())
                        .into_iter()
                        .map(|cell| {
                            clean_text(
                                &cell,
                                &definitions,
                                allowed_origins,
                                &mut references,
                                &mut warnings,
                            )
                        })
                        .collect(),
                );
            }
            section.blocks.push(ReportBlock::Table { headers, rows });
            continue;
        }
        if trimmed.starts_with("<footer>") && trimmed.ends_with("</footer>") {
            footer = Some(clean_text(
                trimmed
                    .trim_start_matches("<footer>")
                    .trim_end_matches("</footer>")
                    .trim(),
                &definitions,
                allowed_origins,
                &mut references,
                &mut warnings,
            ));
            continue;
        }
        let clean = clean_text(
            trimmed,
            &definitions,
            allowed_origins,
            &mut references,
            &mut warnings,
        );
        if !clean.is_empty() {
            section.blocks.push(ReportBlock::Paragraph(clean));
        }
    }
    if !section.heading.is_empty() || !section.blocks.is_empty() {
        sections.push(section);
    }

    let title = clean_text(
        title,
        &definitions,
        allowed_origins,
        &mut references,
        &mut warnings,
    );
    references.sort_by_key(|reference| reference.number);
    Report {
        title: format!("{title} — revisión {revision}"),
        revision,
        sections,
        footer,
        references,
        warnings,
    }
}

fn footnote_definition(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("[^")?;
    let (label, rest) = rest.split_once("]:")?;
    Some((label, rest.trim()))
}

fn is_separator(line: &str) -> bool {
    line.starts_with('|')
        && line
            .trim_matches(|c: char| c == '|' || c == '-' || c == ':' || c.is_whitespace())
            .is_empty()
}

fn split_row(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.trim().chars().collect();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut index = usize::from(chars.first() == Some(&'|'));
    let mut trailing_separator = false;
    while index < chars.len() {
        match chars[index] {
            '\\' if chars.get(index + 1) == Some(&'|') => {
                cell.push('|');
                index += 2;
                trailing_separator = false;
            }
            '\\' if index + 1 < chars.len() => {
                cell.push('\\');
                cell.push(chars[index + 1]);
                index += 2;
                trailing_separator = false;
            }
            '|' => {
                cells.push(cell.trim().to_owned());
                cell.clear();
                trailing_separator = index + 1 == chars.len();
                index += 1;
            }
            character => {
                cell.push(character);
                trailing_separator = false;
                index += 1;
            }
        }
    }
    if !trailing_separator || !cell.is_empty() {
        cells.push(cell.trim().to_owned());
    }
    cells
}

fn remove_html_comments(text: &str, warnings: &mut Vec<Warning>) -> String {
    let mut output = String::new();
    let mut remaining = text;
    while let Some(start) = remaining.find("<!--") {
        output.push_str(&remaining[..start]);
        warnings.push(Warning::PersonalMetadata);
        let comment = &remaining[start + 4..];
        if let Some(end) = comment.find("-->") {
            let removed = &comment[..end + 3];
            output.extend(removed.chars().filter(|ch| *ch == '\n'));
            remaining = &comment[end + 3..];
        } else {
            output.extend(comment.chars().filter(|ch| *ch == '\n'));
            remaining = "";
        }
    }
    output.push_str(remaining);
    output
}

fn clean_text(
    text: &str,
    definitions: &[(String, String)],
    allowed_origins: &[&str],
    references: &mut Vec<Reference>,
    warnings: &mut Vec<Warning>,
) -> String {
    let mut clean = String::new();
    let rest = text;
    let mut i = 0;
    while i < rest.len() {
        let tail = &rest[i..];
        if (tail.starts_with("![") || tail.starts_with('['))
            && let Some(close) = tail.find(']')
            && tail[close..].starts_with("](")
            && let Some(end) = tail[close + 2..].find(')')
        {
            let is_image = tail.starts_with("![");
            let destination = &tail[close + 2..close + 2 + end];
            if is_image {
                warnings.push(Warning::ExternalResource);
            } else {
                clean.push_str(&clean_text(
                    &tail[1..close],
                    definitions,
                    allowed_origins,
                    references,
                    warnings,
                ));
                if is_local_url(destination) {
                    warnings.push(Warning::LocalPath);
                } else {
                    warnings.push(Warning::ExternalResource);
                }
            }
            i += close + 2 + end + 1;
            continue;
        }
        if tail.starts_with("[^")
            && let Some(end) = tail.find(']')
        {
            let label = &tail[2..end];
            if let Ok(number) = label.parse::<usize>() {
                if let Some((_, url)) = definitions.iter().find(|(name, _)| name == label)
                    && allowed_url(url, allowed_origins)
                {
                    if !references
                        .iter()
                        .any(|reference| reference.number == number)
                    {
                        references.push(Reference {
                            number,
                            url: url.clone(),
                        });
                    }
                    clean.push_str(&format!("[{number}]"));
                } else {
                    warnings.push(Warning::DisallowedCitation);
                }
            } else {
                warnings.push(Warning::DisallowedCitation);
            }
            i += end + 1;
            continue;
        }
        if token_boundary(rest, i) && is_external_url_start(tail) {
            warnings.push(Warning::ExternalResource);
            i += sensitive_fragment_length(tail);
            continue;
        }
        if token_boundary(rest, i)
            && (starts_ascii_case_insensitive(tail, "file:")
                || (tail.starts_with("~/") && has_non_whitespace_after(tail, 2))
                || is_absolute_path_fragment(tail))
        {
            warnings.push(Warning::LocalPath);
            i += sensitive_fragment_length(tail);
            continue;
        }
        let ch = tail.chars().next().unwrap_or_default();
        clean.push(ch);
        i += ch.len_utf8();
    }
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_local_url(value: &str) -> bool {
    value.starts_with('/')
        || value.starts_with("~/")
        || starts_ascii_case_insensitive(value, "file:")
}

fn is_absolute_path_fragment(text: &str) -> bool {
    let Some(path) = text.strip_prefix('/') else {
        return false;
    };
    let first_segment = path
        .split(['/', ' ', '\t', '\n', ',', ';', ')', ']', '}'])
        .next()
        .unwrap_or_default();
    matches!(
        first_segment,
        "home" | "tmp" | "var" | "Users" | "private" | "root" | "etc" | "opt" | "mnt" | "srv"
    ) || (path.contains('/') && first_segment.chars().any(char::is_alphabetic))
}

fn token_boundary(text: &str, index: usize) -> bool {
    index == 0
        || text[..index]
            .chars()
            .next_back()
            .is_some_and(|ch| !(ch.is_alphanumeric() || matches!(ch, '/' | '.' | '_')))
}

fn starts_ascii_case_insensitive(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn is_external_url_start(text: &str) -> bool {
    ["https://", "http://", "www."]
        .iter()
        .any(|prefix| starts_ascii_case_insensitive(text, prefix))
}

fn has_non_whitespace_after(text: &str, prefix_len: usize) -> bool {
    text.get(prefix_len..)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|ch| !ch.is_whitespace())
}

fn sensitive_fragment_length(text: &str) -> usize {
    let prefix_len = ["https://", "http://", "www.", "file:"]
        .iter()
        .find(|prefix| starts_ascii_case_insensitive(text, prefix))
        .map_or_else(
            || {
                if text.starts_with("~/") {
                    2
                } else if text.starts_with('/') {
                    1
                } else {
                    0
                }
            },
            |prefix| prefix.len(),
        );
    if prefix_len == 0 {
        return 0;
    }
    let mut fragment_end = prefix_len;
    let mut open_parentheses = 0usize;
    for (index, ch) in text[prefix_len..].char_indices() {
        if ch.is_whitespace() {
            break;
        }
        if ch == '(' {
            open_parentheses += 1;
        } else if ch == ')' {
            if open_parentheses == 0 {
                break;
            }
            open_parentheses -= 1;
        } else if is_closing_delimiter(ch) {
            break;
        }
        fragment_end = prefix_len + index + ch.len_utf8();
    }
    text[..fragment_end]
        .char_indices()
        .rev()
        .find(|(_, ch)| !matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | '_'))
        .map(|(index, ch)| index + ch.len_utf8())
        .unwrap_or(prefix_len)
}

fn is_closing_delimiter(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '`' | '»' | '”' | '’' | '>' | '*' | '|' | ')' | ']' | '}'
    )
}

/// Compara esquema, host y puerto explícitamente; no acepta prefijos de dominio.
fn allowed_url(url: &str, allowed_origins: &[&str]) -> bool {
    let Some(actual_origin) = origin(url) else {
        return false;
    };
    allowed_origins
        .iter()
        .any(|allowed| origin(allowed).as_deref() == Some(actual_origin.as_str()))
}

fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host_port = authority.to_ascii_lowercase();
    let normalized = match (scheme, host_port.as_str()) {
        ("http", h) if h.ends_with(":80") => h.trim_end_matches(":80").to_owned(),
        ("https", h) if h.ends_with(":443") => h.trim_end_matches(":443").to_owned(),
        (_, h) => h.to_owned(),
    };
    Some(format!("{scheme}://{normalized}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_page_revision_tables_and_allowed_citations() {
        let mut markdown = String::from(
            "## Resumen\nBalance [^1], clientes [^2] y notas [^3].\n\n## Una sección extraordinariamente extensa con acentos que supera holgadamente los ciento veinte caracteres y conserva íntegra toda su descripción editorial sin truncamientos\n\n| Concepto | Importe |\n|---|---:|\n",
        );
        for row in 0..60 {
            markdown.push_str(&format!("| Venta {row} | 1.234,56 € |\n"));
        }
        markdown.push_str("\n<footer>Fin del informe</footer>\n\n[^1]: https://ejemplo.test/ventas\n[^2]: https://ejemplo.test/clientes\n[^3]: https://ejemplo.test/notas\n[archivo](file:///tmp/privado)\n/home/ficticio/privado\n![gráfico](https://remoto.test/grafico.png)\n<!-- autor: persona ficticia -->\n");
        let report = build_report(
            "Informe trimestral de Café Imaginario",
            3,
            &markdown,
            &["https://ejemplo.test"],
        );
        assert_eq!(
            report.title,
            "Informe trimestral de Café Imaginario — revisión 3"
        );
        assert_eq!(report.revision, 3);
        assert_eq!(report.sections.len(), 2);
        assert!(report.sections[1].heading.chars().count() > 120);
        let ReportBlock::Table { headers, rows } = &report.sections[1].blocks[0] else {
            panic!("falta la tabla")
        };
        assert_eq!(headers, &["Concepto", "Importe"]);
        assert_eq!(rows.len(), 60);
        assert!(rows.iter().all(|row| row[1] == "1.234,56 €"));
        assert_eq!(report.footer.as_deref(), Some("Fin del informe"));
        assert_eq!(report.references.len(), 3);
        assert!(
            report
                .references
                .iter()
                .all(|reference| reference.url.starts_with("https://ejemplo.test/"))
        );
        assert!(report.warnings.contains(&Warning::LocalPath));
        assert!(report.warnings.contains(&Warning::PersonalMetadata));
        assert!(report.warnings.contains(&Warning::ExternalResource));
    }

    #[test]
    fn keeps_content_before_first_section_and_ordinary_slashes_and_dates() {
        let report = build_report(
            "Informe",
            1,
            "Notas: y/o; fecha 12/03/2026; barra /; ruta /home/ficticio/antes y texto conservado.\n## Detalle\nContenido posterior.",
            &["https://ejemplo.test"],
        );

        assert_eq!(report.sections.len(), 2);
        assert_eq!(report.sections[0].heading, "");
        let ReportBlock::Paragraph(preamble) = &report.sections[0].blocks[0] else {
            panic!("falta el contenido previo a la primera sección")
        };
        assert!(preamble.contains("y/o"));
        assert!(preamble.contains("12/03/2026"));
        assert!(preamble.contains("barra /"));
        assert!(preamble.contains("texto conservado"));
        assert!(!preamble.contains("/home/ficticio"));
        assert_eq!(report.sections[1].heading, "Detalle");
        let ReportBlock::Paragraph(after_heading) = &report.sections[1].blocks[0] else {
            panic!("falta el contenido posterior al primer encabezado")
        };
        assert_eq!(after_heading, "Contenido posterior.");
    }

    #[test]
    fn sanitizes_delimited_fragments_and_preserves_closers_and_ordinary_slashes() {
        let cases = [
            ("y/o", "y/o", None),
            ("01/02/2026", "01/02/2026", None),
            ("/", "/", None),
            ("~/", "~/", None),
            ("ingresos / gastos", "ingresos / gastos", None),
            (
                "ver https://sitio.test:8443/mi-informe?clave=abc#x.",
                "ver .",
                Some(Warning::ExternalResource),
            ),
            (
                "(https://sitio.test/a_(b)?clave=c)",
                "()",
                Some(Warning::ExternalResource),
            ),
            (
                "ver https://sitio.test/a_(b)?clave=c.",
                "ver .",
                Some(Warning::ExternalResource),
            ),
            (
                "(/home/ficticio/mi-carpeta/a b)",
                "( b)",
                Some(Warning::LocalPath),
            ),
            ("**~/mi-nota**", "****", Some(Warning::LocalPath)),
            (
                "\"https://sitio.test/ruta\"",
                "\"\"",
                Some(Warning::ExternalResource),
            ),
            (
                "`HTTPS://sitio.test/ruta`",
                "``",
                Some(Warning::ExternalResource),
            ),
            (
                "<https://sitio.test/ruta>",
                "<>",
                Some(Warning::ExternalResource),
            ),
            (
                "(www.sitio.test/ruta)",
                "()",
                Some(Warning::ExternalResource),
            ),
            (
                "*www.sitio.test/ruta*",
                "**",
                Some(Warning::ExternalResource),
            ),
            (
                "*WWW.sitio.test/ruta*",
                "**",
                Some(Warning::ExternalResource),
            ),
            (
                ":hTtP://sitio.test/ruta",
                ":",
                Some(Warning::ExternalResource),
            ),
            (
                "=HTTPS://sitio.test/ruta*",
                "=*",
                Some(Warning::ExternalResource),
            ),
            (
                "'FiLe:///home/ficticio/privado'",
                "''",
                Some(Warning::LocalPath),
            ),
            ("«/home/ficticio/privado»", "«»", Some(Warning::LocalPath)),
            (
                "**/home/ficticio/privado**",
                "****",
                Some(Warning::LocalPath),
            ),
            ("(/home/ficticio/privado)", "()", Some(Warning::LocalPath)),
        ];

        for (input, expected, warning) in cases {
            let mut warnings = Vec::new();
            let actual = clean_text(input, &[], &[], &mut Vec::new(), &mut warnings);
            assert_eq!(actual, expected, "entrada: {input}");
            let expected_warnings: Vec<_> = warning.into_iter().collect();
            assert_eq!(warnings, expected_warnings, "entrada: {input}");
        }

        assert_eq!(
            split_row(r"| dato\|literal | importe |"),
            ["dato|literal", "importe"]
        );
    }

    #[test]
    fn compares_exact_origins_without_a_citation_count_limit() {
        assert!(!allowed_url(
            "https://ejemplo.test.malo.test/x",
            &["https://ejemplo.test"]
        ));
        assert!(!allowed_url(
            "http://ejemplo.test/x",
            &["https://ejemplo.test"]
        ));
        let report = build_report(
            "T",
            1,
            "A [^1] [^2] [^3] [^4]\n[^1]: https://ejemplo.test/1\n[^2]: https://ejemplo.test/2\n[^3]: https://ejemplo.test/3\n[^4]: https://ejemplo.test/4",
            &["https://ejemplo.test"],
        );
        assert_eq!(report.references.len(), 4);
    }

    #[test]
    fn sanitizes_every_rendered_field_and_keeps_citation_positions() {
        let markdown = "## Encabezado ~/heading https://externo.invalid/heading\n| Concepto | Importe /tmp/encabezado https://externo.invalid/header |\n|---|---|\n| Fila A\\|B /home/ficticio/celda https://externo.invalid/cell [^4] | 1.234,56 € [^1] |\n\nPárrafo inicial /home/ficticio/parrafo https://externo.invalid/paragraph y citas [^1], [^1], [^2], [^3], [^4], [^99]. Inline ![imagen](https://externo.invalid/image) sigue.\n/home/ficticio/inicio el texto posterior se conserva.\n\n<footer>Pie file:///var/ficticio https://externo.invalid/footer [^2]</footer>\n\n<!-- comentario que empieza\n ruta /home/ficticio/comentario https://externo.invalid/comment\n--> texto tras comentario ~/cola https://externo.invalid/trailing\n\n[^1]: https://ejemplo.test/uno\n[^2]: https://ejemplo.test/dos\n[^3]: https://ejemplo.test/tres\n[^4]: https://ejemplo.test/cuatro\n";
        let report = build_report(
            "Informe /home/ficticio/titulo https://externo.invalid/title",
            3,
            markdown,
            &["https://ejemplo.test"],
        );
        let rendered = format!("{report:?}");
        for excluded in [
            "/home/ficticio/titulo",
            "externo.invalid/title",
            "~/heading",
            "externo.invalid/heading",
            "/tmp/encabezado",
            "externo.invalid/header",
            "/home/ficticio/celda",
            "externo.invalid/cell",
            "/home/ficticio/parrafo",
            "externo.invalid/paragraph",
            "externo.invalid/image",
            "file:///var/ficticio",
            "externo.invalid/footer",
            "/home/ficticio/comentario",
            "externo.invalid/comment",
            "~/cola",
            "externo.invalid/trailing",
        ] {
            assert!(
                !rendered.contains(excluded),
                "quedó dato excluido: {excluded}"
            );
        }
        assert!(report.title.contains("Informe"));
        assert!(report.sections[0].heading.contains("Encabezado"));
        let ReportBlock::Table { headers, rows } = &report.sections[0].blocks[0] else {
            panic!("falta la tabla")
        };
        assert_eq!(headers[1], "Importe");
        assert_eq!(rows[0][0], "Fila A|B [4]");
        assert_eq!(rows[0][1], "1.234,56 € [1]");
        assert_eq!(report.footer.as_deref(), Some("Pie [2]"));
        let paragraphs: Vec<_> = report.sections[0]
            .blocks
            .iter()
            .filter_map(|block| match block {
                ReportBlock::Paragraph(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            paragraphs
                .iter()
                .any(|text| text.contains("[1], [1], [2], [3], [4]")),
            "{paragraphs:?}"
        );
        assert!(
            paragraphs
                .iter()
                .any(|text| text.contains("texto tras comentario"))
        );
        assert!(
            paragraphs
                .iter()
                .any(|text| text.contains("el texto posterior se conserva"))
        );
        assert!(paragraphs.iter().any(|text| text.contains("sigue.")));
        assert_eq!(report.references.len(), 4);
        assert!(report.warnings.contains(&Warning::DisallowedCitation));
    }

    #[test]
    fn excludes_a_lookalike_domain_citation_and_reports_it_without_copying_the_url() {
        let report = build_report(
            "Informe",
            1,
            "Dato [^1].\n[^1]: https://ejemplo.test.malo.test/ventas",
            &["https://ejemplo.test"],
        );
        assert!(report.references.is_empty());
        assert_eq!(report.warnings, [Warning::DisallowedCitation]);
        let rendered = format!("{report:?}");
        assert!(!rendered.contains("ejemplo.test.malo.test"));
    }
}
