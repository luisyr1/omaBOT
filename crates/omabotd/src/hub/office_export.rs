//! Modelo seguro de informe citado desde una página Markdown guardada.
//!
//! El Markdown es dato no confiable. Este corte solo reconoce una estructura pequeña y
//! nunca interpreta contenido como instrucciones ni carga recursos externos.
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use omabot_proto::{BotId, ErrorCode, LibraryFileRef, MAX_PAGE_MARKDOWN_BYTES, Reply};

use super::{Failure, Hub, bad};

const MAX_DOCX_BYTES: usize = 16 * 1024 * 1024;
const MAX_XLSX_BYTES: usize = 16 * 1024 * 1024;
const MAX_OFFICE_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;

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

impl Hub {
    pub(super) fn export_csv_xlsx(
        &self,
        bot_id: BotId,
        title: &str,
        csv: &str,
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        if title.trim().is_empty() || title.len() > 200 || title.chars().any(char::is_control) {
            return Err(bad("el título del libro no es válido"));
        }
        if csv.len() > MAX_PAGE_MARKDOWN_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "el CSV supera el tamaño permitido".into(),
            ));
        }
        let sheet = super::xlsx_export::parse_csv(csv)
            .map_err(|error| bad(format!("no se pudo interpretar el CSV: {}", error.0)))?;
        let parts = super::xlsx_export::workbook_parts(&sheet)
            .map_err(|error| bad(format!("no se pudo generar el XLSX: {}", error.0)))?;
        let entries: Vec<_> = parts
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let bytes = stored_zip(&entries, "XLSX").map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo empaquetar el libro XLSX".into(),
            )
        })?;
        if bytes.len() > MAX_XLSX_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "el XLSX supera el tamaño permitido".into(),
            ));
        }
        let stem = format!("{}-exportacion", slug(title));
        let name =
            save_version(&self.identity.bot_dir(bot_id), &stem, "xlsx", &bytes).map_err(|_| {
                (
                    ErrorCode::Internal,
                    "no se pudo guardar la nueva versión XLSX".into(),
                )
            })?;
        Ok(Reply::CsvXlsxSaved {
            file: LibraryFileRef::Workspace { path: name.clone() },
            name,
            size: bytes.len() as u64,
        })
    }

    pub(super) fn export_office_report_docx(
        &self,
        bot_id: BotId,
        title: &str,
        revision: u32,
        markdown: &str,
        allowed_origins: &[String],
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        if title.trim().is_empty() || title.len() > 200 || title.chars().any(char::is_control) {
            return Err(bad("el título del informe no es válido"));
        }
        if revision == 0 {
            return Err(bad("la revisión del informe debe ser mayor que cero"));
        }
        if markdown.len() > MAX_PAGE_MARKDOWN_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "el informe supera el tamaño permitido".into(),
            ));
        }
        if allowed_origins.len() > 32 {
            return Err(bad("hay demasiados orígenes permitidos"));
        }
        let origins: Vec<_> = allowed_origins.iter().map(String::as_str).collect();
        let report = build_report(title, revision, markdown, &origins);
        let bytes = docx_bytes(&report).map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo generar el documento DOCX".into(),
            )
        })?;
        let directory = self.identity.bot_dir(bot_id);
        let (name, sources_changed) =
            save_docx_version(&directory, &report, &bytes).map_err(|_| {
                (
                    ErrorCode::Internal,
                    "no se pudo guardar la nueva versión DOCX".into(),
                )
            })?;
        let mut warnings: Vec<String> = report
            .warnings
            .iter()
            .map(|warning| match warning {
                Warning::LocalPath => "Se omitió una ruta local.".to_owned(),
                Warning::PersonalMetadata => {
                    "Se omitieron metadatos personales o comentarios HTML.".to_owned()
                }
                Warning::ExternalResource => {
                    "Se omitió un recurso externo no permitido.".to_owned()
                }
                Warning::DisallowedCitation => {
                    "Se omitió una cita con origen no permitido.".to_owned()
                }
            })
            .collect();
        warnings.push("El documento no incrusta fuentes; se mostrarán con las fuentes disponibles en el editor.".into());
        if sources_changed {
            warnings
                .push("Las fuentes citadas cambiaron respecto a la versión DOCX anterior.".into());
        }
        Ok(Reply::OfficeReportDocxSaved {
            file: LibraryFileRef::Workspace { path: name.clone() },
            name,
            size: bytes.len() as u64,
            warnings,
        })
    }
}

/// Serializa el informe en un DOCX OOXML mínimo con entradas ZIP `stored`.
pub(crate) fn docx_bytes(report: &Report) -> io::Result<Vec<u8>> {
    let mut document = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#,
    );
    paragraph(&mut document, &report.title, Some("Title"));
    for section in &report.sections {
        if !section.heading.is_empty() {
            paragraph(&mut document, &section.heading, Some("Heading1"));
        }
        for block in &section.blocks {
            match block {
                ReportBlock::Paragraph(text) => paragraph(&mut document, text, None),
                ReportBlock::Table { headers, rows } => {
                    document.push_str("<w:tbl><w:tblPr><w:tblBorders><w:top w:val=\"single\"/><w:left w:val=\"single\"/><w:bottom w:val=\"single\"/><w:right w:val=\"single\"/><w:insideH w:val=\"single\"/><w:insideV w:val=\"single\"/></w:tblBorders></w:tblPr>");
                    table_row(&mut document, headers);
                    for row in rows {
                        table_row(&mut document, row);
                    }
                    document.push_str("</w:tbl>");
                }
            }
        }
    }
    if let Some(footer) = &report.footer {
        paragraph(&mut document, footer, Some("FooterText"));
    }
    if !report.references.is_empty() {
        paragraph(&mut document, "Referencias", Some("Heading1"));
        for (index, reference) in report.references.iter().enumerate() {
            document.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
            document.push_str(&reference.number.to_string());
            document.push_str(". </w:t></w:r><w:hyperlink r:id=\"rId");
            document.push_str(&(index + 2).to_string());
            document.push_str(
                "\"><w:r><w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr><w:t>",
            );
            xml_text(&mut document, &reference.url);
            document.push_str("</w:t></w:r></w:hyperlink></w:p>");
        }
    }
    document.push_str("<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>");

    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
    );
    for (index, reference) in report.references.iter().enumerate() {
        rels.push_str("<Relationship Id=\"rId");
        rels.push_str(&(index + 2).to_string());
        rels.push_str("\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"");
        xml_attr(&mut rels, &reference.url);
        rels.push_str("\" TargetMode=\"External\"/>");
    }
    rels.push_str("</Relationships>");
    let files: [(&str, &[u8]); 5] = [
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/styles.xml", STYLES.as_bytes()),
    ];
    stored_zip(&files, "DOCX")
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;
const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:sz w:val="22"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:keepNext/><w:rPr><w:b/><w:sz w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="FooterText"><w:name w:val="Footer Text"/><w:basedOn w:val="Normal"/></w:style></w:styles>"#;

fn paragraph(out: &mut String, text: &str, style: Option<&str>) {
    out.push_str("<w:p>");
    if let Some(style) = style {
        out.push_str("<w:pPr><w:pStyle w:val=\"");
        out.push_str(style);
        out.push_str("\"/></w:pPr>");
    }
    out.push_str("<w:r><w:t xml:space=\"preserve\">");
    xml_text(out, text);
    out.push_str("</w:t></w:r></w:p>");
}

fn table_row(out: &mut String, cells: &[String]) {
    out.push_str("<w:tr>");
    for cell in cells {
        out.push_str("<w:tc><w:tcPr><w:tcW w:w=\"0\" w:type=\"auto\"/></w:tcPr><w:p><w:r><w:t xml:space=\"preserve\">");
        xml_text(out, cell);
        out.push_str("</w:t></w:r></w:p></w:tc>");
    }
    out.push_str("</w:tr>");
}

fn xml_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#9;"),
            c if valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

fn valid_xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r')
        || matches!(ch as u32, 0x20..=0xd7ff | 0xe000..=0xfffd | 0x10000..=0x10ffff)
}

fn xml_attr(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if valid_xml_char(c) => out.push(c),
            _ => {}
        }
    }
}

pub(crate) fn stored_zip(files: &[(&str, &[u8])], file_type: &str) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let name = name.as_bytes();
        let size =
            u32::try_from(data.len()).map_err(|_| invalid_data("archivo ZIP demasiado grande"))?;
        let offset =
            u32::try_from(out.len()).map_err(|_| invalid_data("archivo ZIP demasiado grande"))?;
        let crc = crc32(data);
        put32(&mut out, 0x04034b50);
        put16(&mut out, 20);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put16(&mut out, 0x0021);
        put32(&mut out, crc);
        put32(&mut out, size);
        put32(&mut out, size);
        put16(&mut out, name.len() as u16);
        put16(&mut out, 0);
        out.extend_from_slice(name);
        out.extend_from_slice(data);
        put32(&mut central, 0x02014b50);
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0x0021);
        put32(&mut central, crc);
        put32(&mut central, size);
        put32(&mut central, size);
        put16(&mut central, name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(name);
    }
    if out.len() + central.len() > MAX_OFFICE_ARCHIVE_BYTES || files.len() > u16::MAX as usize {
        return Err(invalid_data(&format!(
            "archivo {file_type} supera el tamaño permitido"
        )));
    }
    let central_offset =
        u32::try_from(out.len()).map_err(|_| invalid_data("DOCX demasiado grande"))?;
    let central_size =
        u32::try_from(central.len()).map_err(|_| invalid_data("DOCX demasiado grande"))?;
    out.extend_from_slice(&central);
    put32(&mut out, 0x06054b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, files.len() as u16);
    put16(&mut out, files.len() as u16);
    put32(&mut out, central_size);
    put32(&mut out, central_offset);
    put16(&mut out, 0);
    Ok(out)
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

/// Guarda un archivo de Biblioteca con nombre nuevo y publicación atómica.
/// La extensión es explícita para compartir este guardado entre formatos Office.
pub(crate) fn save_version(
    dir: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> io::Result<String> {
    for version in 1u32.. {
        let suffix = if version == 1 {
            String::new()
        } else {
            format!("-v{version}")
        };
        let name = format!("{stem}{suffix}.{extension}");
        if save_version_name(dir, &name, bytes)? {
            return Ok(name);
        }
    }
    unreachable!()
}

/// Guarda DOCX con el nombre derivado del informe y compara las fuentes con su versión previa.
fn save_docx_version(dir: &Path, report: &Report, bytes: &[u8]) -> io::Result<(String, bool)> {
    let revision_suffix = format!(" — revisión {}", report.revision);
    let title = report
        .title
        .strip_suffix(&revision_suffix)
        .unwrap_or(&report.title);
    let stem = format!("{}-revision-{}", slug(title), report.revision);
    let name = save_version(dir, &stem, "docx", bytes)?;
    let previous_name = previous_version_name(&name, &stem, "docx");
    let sources_changed = previous_name
        .and_then(|previous| read_previous_docx(&dir.join(previous)).ok().flatten())
        .is_some_and(|previous| {
            external_targets(&previous)
                != report
                    .references
                    .iter()
                    .map(|reference| reference.url.clone())
                    .collect::<BTreeSet<_>>()
        });
    Ok((name, sources_changed))
}

fn previous_version_name(name: &str, stem: &str, extension: &str) -> Option<String> {
    let versioned_stem = name.strip_suffix(&format!(".{extension}"))?;
    if versioned_stem == stem {
        return None;
    }
    let version = versioned_stem
        .strip_prefix(&format!("{stem}-v"))?
        .parse::<u32>()
        .ok()?;
    match version {
        2 => Some(format!("{stem}.{extension}")),
        n if n > 2 => Some(format!("{stem}-v{}.{extension}", n - 1)),
        _ => None,
    }
}

fn save_version_name(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<bool> {
    let path = dir.join(name);
    let temp = dir.join(format!(".{}.{}.tmp", name, uuid::Uuid::now_v7().simple()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        match std::fs::hard_link(&temp, &path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    })();
    let _ = std::fs::remove_file(&temp);
    result
}

fn read_previous_docx(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let path_metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !path_metadata.file_type().is_file() || path_metadata.len() > MAX_DOCX_BYTES as u64 {
        return Ok(None);
    }
    #[cfg(unix)]
    if path_metadata.nlink() != 1 {
        return Ok(None);
    }
    let file = std::fs::OpenOptions::new().read(true).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.len() > MAX_DOCX_BYTES as u64
        || path_metadata.len() != metadata.len()
    {
        return Ok(None);
    }
    #[cfg(unix)]
    if path_metadata.dev() != metadata.dev()
        || path_metadata.ino() != metadata.ino()
        || metadata.nlink() != 1
    {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_DOCX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_DOCX_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn external_targets(docx: &[u8]) -> BTreeSet<String> {
    let text = String::from_utf8_lossy(docx);
    text.match_indices("Target=\"")
        .filter_map(|(start, _)| {
            let value_start = start + "Target=\"".len();
            let end = text[value_start..].find('"')? + value_start;
            text[end + 1..]
                .starts_with(" TargetMode=\"External\"")
                .then(|| xml_unescape(&text[value_start..end]))
        })
        .collect()
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn slug(title: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for ch in title.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            dash = false;
        } else if !dash && !slug.is_empty() {
            slug.push('-');
            dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "informe".into()
    } else {
        slug.into()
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
                || is_absolute_path_fragment(tail)
                || is_windows_path_start(tail))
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
        || is_windows_path_start(value)
}

fn is_windows_path_start(text: &str) -> bool {
    let bytes = text.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || (bytes.len() >= 3
            && matches!(bytes[0], b'\\' | b'/')
            && bytes[1] == bytes[0]
            && !matches!(bytes[2], b'\\' | b'/'))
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
                if is_windows_path_start(text) || text.starts_with("~/") {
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
            (
                r"C:\Users\ficticio\informe.docx",
                "",
                Some(Warning::LocalPath),
            ),
            (r"\\servidor\recurso\secreto", "", Some(Warning::LocalPath)),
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

    #[test]
    fn docx_is_a_valid_stored_zip_with_expected_report_content() {
        let mut markdown = String::from(
            "## Encabezado largo con acentos: extraordinariamente detallado para probar el ajuste de línea\n\n| Concepto | Importe |\n|---|---:|\n",
        );
        for row in 0..60 {
            markdown.push_str(&format!("| Café {row} | 1.234,56 € |\n"));
        }
        markdown.push_str("\nCitas [^1], [^2] y [^3].\n\n[^1]: https://ejemplo.test/uno\n[^2]: https://ejemplo.test/dos\n[^3]: https://ejemplo.test/tres");
        let report = build_report(
            "Informe de Café — revisión de 1.234,56 €",
            4,
            &markdown,
            &["https://ejemplo.test"],
        );
        let bytes = docx_bytes(&report).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let mut at = 0usize;
        let mut entries = Vec::new();
        while bytes
            .get(at..at + 4)
            .is_some_and(|sig| sig == b"PK\x03\x04")
        {
            let size = u32::from_le_bytes(bytes[at + 18..at + 22].try_into().unwrap()) as usize;
            let name_len = u16::from_le_bytes(bytes[at + 26..at + 28].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(bytes[at + 28..at + 30].try_into().unwrap()) as usize;
            let start = at + 30 + name_len + extra_len;
            let end = start + size;
            let expected_crc = u32::from_le_bytes(bytes[at + 14..at + 18].try_into().unwrap());
            assert_eq!(crc32(&bytes[start..end]), expected_crc);
            entries.push((
                std::str::from_utf8(&bytes[at + 30..at + 30 + name_len])
                    .unwrap()
                    .to_owned(),
                String::from_utf8(bytes[start..end].to_vec()).unwrap(),
            ));
            at = end;
        }
        assert_eq!(entries.len(), 5);
        assert!(bytes[at..].starts_with(b"PK\x01\x02"));
        assert_eq!(&bytes[10..12], &[0, 0]);
        assert_eq!(&bytes[12..14], &[0x21, 0]);
        assert_eq!(&bytes[at + 12..at + 14], &[0, 0]);
        assert_eq!(&bytes[at + 14..at + 16], &[0x21, 0]);
        let document = &entries
            .iter()
            .find(|(name, _)| name == "word/document.xml")
            .unwrap()
            .1;
        for expected in [
            "Café 59",
            "1.234,56 €",
            "Encabezado largo",
            "Citas [1], [2] y [3]",
        ] {
            assert!(document.contains(expected), "falta {expected}");
        }
        assert_eq!(document.matches("<w:tr>").count(), 61);
        let rels = &entries
            .iter()
            .find(|(name, _)| name == "word/_rels/document.xml.rels")
            .unwrap()
            .1;
        assert!(rels.contains("TargetMode=\"External\""));
        assert!(rels.matches("TargetMode=\"External\"").count() == 3);
        for source in ["uno", "dos", "tres"] {
            assert!(rels.contains(&format!("ejemplo.test/{source}")));
        }
        assert!(
            !entries
                .iter()
                .any(|(_, xml)| xml.contains("/home/") || xml.contains("PRIVATE"))
        );
    }

    #[test]
    fn shared_zip_and_version_helpers_accept_other_office_types_and_extensions() {
        let files = [("ppt/presentation.xml", b"contenido ficticio".as_slice())];
        let archive = stored_zip(&files, "PPTX").unwrap();
        assert!(archive.starts_with(b"PK\x03\x04"));
        assert!(
            archive
                .windows(b"ppt/presentation.xml".len())
                .any(|window| { window == b"ppt/presentation.xml" })
        );

        let temp = tempfile::tempdir().unwrap();
        let first = save_version(temp.path(), "presentacion", "pptx", &archive).unwrap();
        let second = save_version(temp.path(), "presentacion", "pptx", b"otra version").unwrap();
        assert_eq!(first, "presentacion.pptx");
        assert_eq!(second, "presentacion-v2.pptx");
        assert_eq!(std::fs::read(temp.path().join(&first)).unwrap(), archive);
        assert_eq!(
            std::fs::read(temp.path().join(&second)).unwrap(),
            b"otra version"
        );
    }

    #[test]
    fn saving_regenerations_uses_new_files_and_keeps_the_original_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let report = build_report("Informe con acentos", 2, "Contenido.", &[]);
        let first = docx_bytes(&report).unwrap();
        let (first_name, first_changed) = save_docx_version(temp.path(), &report, &first).unwrap();
        assert!(!first_changed);
        let changed_report = build_report(
            "Informe con acentos",
            2,
            "Nueva revisión con fuente [^1].\n[^1]: https://ejemplo.test/nueva",
            &["https://ejemplo.test"],
        );
        let replacement = docx_bytes(&changed_report).unwrap();
        let (next_name, changed) =
            save_docx_version(temp.path(), &changed_report, &replacement).unwrap();
        assert!(changed);
        assert_ne!(first_name, next_name);
        assert_eq!(std::fs::read(temp.path().join(&first_name)).unwrap(), first);
        assert_eq!(
            std::fs::read(temp.path().join(&next_name)).unwrap(),
            replacement
        );
        assert!(save_docx_version(&temp.path().join("no-existe"), &report, &first).is_err());
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn escapes_quotes_in_allowed_citation_relationship_attributes() {
        let report = build_report(
            "Informe",
            1,
            "Cita [^1].\n[^1]: https://ejemplo.test/ruta\"citada",
            &["https://ejemplo.test"],
        );
        let bytes = docx_bytes(&report).unwrap();
        let package = String::from_utf8_lossy(&bytes);
        assert!(package.contains("ruta&quot;citada"));
        assert!(!package.contains("Target=\"https://ejemplo.test/ruta\"citada\""));
    }

    #[cfg(unix)]
    #[test]
    fn previous_symlink_is_not_followed_when_checking_source_changes() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let report = build_report(
            "Informe",
            1,
            "Actual [^1].\n[^1]: https://ejemplo.test/actual",
            &["https://ejemplo.test"],
        );
        let other_sources = build_report(
            "Informe",
            1,
            "Otro [^1].\n[^1]: https://ejemplo.test/otro",
            &["https://ejemplo.test"],
        );
        let old_path = temp.path().join("informe-revision-1.docx");
        let target = temp.path().join("archivo-ajeno.bin");
        let other_docx = docx_bytes(&other_sources).unwrap();
        assert!(other_docx.len() < MAX_DOCX_BYTES);
        std::fs::write(&target, &other_docx).unwrap();
        symlink(&target, &old_path).unwrap();

        let bytes = docx_bytes(&report).unwrap();
        let (name, changed) = save_docx_version(temp.path(), &report, &bytes).unwrap();
        assert_eq!(name, "informe-revision-1-v2.docx");
        assert!(!changed);
        assert!(
            std::fs::symlink_metadata(old_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
