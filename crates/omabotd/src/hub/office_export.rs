//! Modelo seguro de informe citado desde una página Markdown guardada.
//!
//! El Markdown es dato no confiable. Este corte solo reconoce una estructura pequeña y
//! nunca interpreta contenido como instrucciones ni carga recursos externos.
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use omabot_proto::{
    BotId, ErrorCode, LibraryFileRef, MAX_PAGE_MARKDOWN_BYTES, OfficeReportComment, Reply,
};

use super::{Failure, Hub, bad};

mod template;

const MAX_DOCX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PDF_BYTES: usize = 16 * 1024 * 1024;
const MAX_XLSX_BYTES: usize = 16 * 1024 * 1024;
const MAX_OFFICE_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
const PAGE_WIDTH_MM: f32 = 210.0;
const PAGE_HEIGHT_MM: f32 = 297.0;
const TWIPS_PER_MM: f32 = 1440.0 / 25.4;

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
    ListItem {
        text: String,
        ordered: bool,
    },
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

impl Warning {
    /// Aviso de saneado para la persona, igual en todos los formatos del informe.
    fn message(self) -> String {
        match self {
            Warning::LocalPath => "Se omitió una ruta local.",
            Warning::PersonalMetadata => "Se omitieron metadatos personales o comentarios HTML.",
            Warning::ExternalResource => "Se omitió un recurso externo no permitido.",
            Warning::DisallowedCitation => "Se omitió una cita con origen no permitido.",
        }
        .to_owned()
    }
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
        if let Some((text, ordered)) = list_item(trimmed) {
            let clean = clean_text(
                text,
                &definitions,
                allowed_origins,
                &mut references,
                &mut warnings,
            );
            if !clean.is_empty() {
                section.blocks.push(ReportBlock::ListItem {
                    text: clean,
                    ordered,
                });
            }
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

fn list_item(line: &str) -> Option<(&str, bool)> {
    if let Some(text) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return Some((text, false));
    }
    let split = line.find(['.', ')'])?;
    let (marker, rest) = line.split_at(split);
    (!marker.is_empty()
        && marker.chars().all(|ch| ch.is_ascii_digit())
        && rest[1..].starts_with(' '))
    .then(|| (&rest[2..], true))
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
        comments: &[OfficeReportComment],
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        validate_report_input(title, revision, markdown, allowed_origins)?;
        validate_review_comments(markdown, comments)?;
        let origins: Vec<_> = allowed_origins.iter().map(String::as_str).collect();
        let report = build_report(title, revision, markdown, &origins);
        let bytes = docx_bytes_with_comments(&report, comments, &origins).map_err(|_| {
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
        let mut warnings: Vec<String> = report.warnings.iter().map(|w| w.message()).collect();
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

    pub(super) fn export_office_report_pdf(
        &self,
        bot_id: BotId,
        title: &str,
        revision: u32,
        markdown: &str,
        allowed_origins: &[String],
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        validate_report_input(title, revision, markdown, allowed_origins)?;
        let origins: Vec<_> = allowed_origins.iter().map(String::as_str).collect();
        let report = build_report(title, revision, markdown, &origins);
        let bytes = pdf_bytes(&report).map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo generar el documento PDF".into(),
            )
        })?;
        if bytes.len() > MAX_PDF_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "el PDF supera el tamaño permitido".into(),
            ));
        }
        let directory = self.identity.bot_dir(bot_id);
        let stem = report_stem(&report);
        let name = save_version(&directory, &stem, "pdf", &bytes).map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo guardar la nueva versión PDF".into(),
            )
        })?;
        let mut warnings: Vec<String> = report.warnings.iter().map(|w| w.message()).collect();
        warnings.push(
            "Se usó la fuente estándar Helvetica del formato PDF; no se incrustó una fuente."
                .into(),
        );
        Ok(Reply::OfficeReportPdfSaved {
            file: LibraryFileRef::Workspace { path: name.clone() },
            name,
            size: bytes.len() as u64,
            warnings,
        })
    }
}

/// Límites comunes de la instantánea de informe que se exporta a DOCX o PDF.
fn validate_report_input(
    title: &str,
    revision: u32,
    markdown: &str,
    allowed_origins: &[String],
) -> Result<(), Failure> {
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
    Ok(())
}

fn validate_review_comments(
    markdown: &str,
    comments: &[OfficeReportComment],
) -> Result<(), Failure> {
    if comments.len() > 500 {
        return Err(bad("hay demasiados comentarios para exportar"));
    }
    let visible_markdown = remove_html_comments(markdown, &mut Vec::new());
    for comment in comments {
        if comment.stale
            || comment.quote.trim().is_empty()
            || comment.note.trim().is_empty()
            || comment.quote.len() > 16_384
            || comment.note.len() > 16_384
            || !contains_occurrence(&visible_markdown, &comment.quote, comment.occurrence)
        {
            return Err(bad(
                "un comentario está desfasado o no conserva su fragmento anclado",
            ));
        }
    }
    Ok(())
}

fn contains_occurrence(text: &str, quote: &str, occurrence: usize) -> bool {
    let Some(step) = quote.chars().next().map(char::len_utf8) else {
        return false;
    };
    let mut offset = 0;
    for seen in 0..=occurrence {
        let Some(relative) = text[offset..].find(quote) else {
            return false;
        };
        let found = offset + relative;
        if seen == occurrence {
            return true;
        }
        offset = found + step;
    }
    false
}

fn report_stem(report: &Report) -> String {
    let revision_suffix = format!(" — revisión {}", report.revision);
    let title = report
        .title
        .strip_suffix(&revision_suffix)
        .unwrap_or(&report.title);
    format!("{}-revision-{}", slug(title), report.revision)
}

fn pdf_display_text(text: &str) -> String {
    let mut output = String::new();
    let mut remaining = text;
    while let Some(open) = remaining.find('[') {
        let after_open = &remaining[open + 1..];
        let Some(close) = after_open.find("](") else {
            output.push_str(&remaining[..open + 1]);
            remaining = after_open;
            continue;
        };
        let url_start = open + 1 + close + 2;
        let Some(end) = remaining[url_start..].find(')') else {
            output.push_str(&remaining[..open + 1]);
            remaining = after_open;
            continue;
        };
        output.push_str(&remaining[..open]);
        output.push_str(&remaining[open + 1..open + 1 + close]);
        remaining = &remaining[url_start + end + 1..];
    }
    output.push_str(remaining);
    output
}

/// Renderiza texto saneado con la fuente estándar Helvetica del formato PDF.
pub(crate) fn pdf_bytes(report: &Report) -> io::Result<Vec<u8>> {
    use printpdf::{BuiltinFont, PdfDocument, PdfSaveOptions};

    let document = PdfDocument::new(&report.title);
    let font = BuiltinFont::Helvetica
        .get_parsed_font()
        .ok_or_else(|| invalid_data("no se pudieron cargar las métricas de Helvetica"))?;
    let printable_width_pt = PDF_CONTENT_MM * PT_PER_MM;
    let mut items = Vec::new();
    push_pdf_text(
        &mut items,
        &pdf_display_text(&report.title),
        20.0,
        &font,
        printable_width_pt,
    );
    for section in &report.sections {
        if !section.heading.is_empty() {
            push_pdf_rich_text(&mut items, &section.heading, 16.0, printable_width_pt);
        }
        for block in &section.blocks {
            match block {
                ReportBlock::Paragraph(text) => {
                    push_pdf_rich_text(&mut items, text, 11.0, printable_width_pt)
                }
                ReportBlock::ListItem { text, ordered } => {
                    let marker = if *ordered { "1. " } else { "• " };
                    let mut spans = vec![PdfSpan {
                        text: marker.to_owned(),
                        style: 0,
                    }];
                    spans.extend(parse_pdf_spans(text));
                    push_wrapped_pdf_spans(&mut items, &spans, 11.0, printable_width_pt);
                }
                ReportBlock::Table { headers, rows } => {
                    items.push(PdfItem::Table { headers, rows })
                }
            }
        }
    }
    if let Some(footer) = &report.footer {
        push_pdf_rich_text(&mut items, footer, 9.0, printable_width_pt);
    }
    if !report.references.is_empty() {
        push_pdf_text(&mut items, "Referencias", 14.0, &font, printable_width_pt);
        for reference in &report.references {
            push_pdf_text(
                &mut items,
                &format!("[{}] {}", reference.number, reference.url),
                9.0,
                &font,
                printable_width_pt,
            );
        }
    }

    let mut layout = PdfLayout::new(document);
    for item in items {
        match item {
            PdfItem::Line(spans, size) => layout.line(spans, size),
            PdfItem::Table { headers, rows } => layout.table(headers, rows),
        }
    }
    Ok(layout
        .finish()
        .save(&PdfSaveOptions::default(), &mut Vec::new()))
}

const PDF_MARGIN_MM: f32 = 18.0;
const PDF_CONTENT_MM: f32 = PAGE_WIDTH_MM - 2.0 * PDF_MARGIN_MM;
// Deja espacio para el alto real de las cajas tipográficas dentro de los márgenes.
const PDF_TOP_MM: f32 = 270.0;
const PDF_BOTTOM_MM: f32 = 26.0;
const PDF_TABLE_TOP_MM: f32 = PDF_TOP_MM + 4.0;
const PDF_CELL_PADDING_MM: f32 = 1.5;
const PDF_CELL_FONT: f32 = 9.0;
const PT_PER_MM: f32 = 72.0 / 25.4;

/// Interlineado, en milímetros, de un texto de `size` puntos.
fn pdf_line_height_mm(size: f32) -> f32 {
    size * 1.25 / PT_PER_MM
}

enum PdfItem<'a> {
    Line(Vec<PdfSpan>, f32),
    Table {
        headers: &'a [String],
        rows: &'a [Vec<String>],
    },
}

#[derive(Clone, Debug)]
struct PdfSpan {
    text: String,
    style: u8,
}

fn push_pdf_text(
    items: &mut Vec<PdfItem<'_>>,
    text: &str,
    font_size: f32,
    font: &printpdf::ParsedFont,
    max_width_pt: f32,
) {
    let mut lines = Vec::new();
    push_wrapped_pdf_lines(&mut lines, text, font_size, font, max_width_pt);
    items.extend(lines.into_iter().map(|(line, size)| {
        PdfItem::Line(
            vec![PdfSpan {
                text: line,
                style: 0,
            }],
            size,
        )
    }));
}

fn push_pdf_rich_text(items: &mut Vec<PdfItem<'_>>, text: &str, size: f32, width: f32) {
    let spans = parse_pdf_spans(text);
    push_wrapped_pdf_spans(items, &spans, size, width);
}

fn push_wrapped_pdf_spans(items: &mut Vec<PdfItem<'_>>, spans: &[PdfSpan], size: f32, width: f32) {
    items.extend(
        wrap_pdf_spans(spans, size, width)
            .into_iter()
            .map(|line| PdfItem::Line(line, size)),
    );
}

/// Palabras con sus estilos: una misma palabra puede llevar varios.
fn pdf_words(spans: &[PdfSpan]) -> Vec<Vec<PdfSpan>> {
    let mut words: Vec<Vec<PdfSpan>> = vec![Vec::new()];
    for span in spans {
        let mut rest = span.text.as_str();
        while !rest.is_empty() {
            let blank = rest.starts_with(char::is_whitespace);
            let end = rest
                .find(|ch: char| ch.is_whitespace() != blank)
                .unwrap_or(rest.len());
            let (piece, next) = rest.split_at(end);
            rest = next;
            // En código, varios espacios seguidos son contenido: no separan ni se juntan.
            if blank && !(span.style & 4 != 0 && piece.chars().count() > 1) {
                words.push(Vec::new());
            } else if let Some(word) = words.last_mut() {
                append_pdf_span(word, piece, span.style);
            }
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Ajusta tramos con estilo al ancho. Una palabra puede cruzar varios estilos (`**fin**.`) y no
/// se parte entre líneas salvo que sola no quepa.
fn wrap_pdf_spans(spans: &[PdfSpan], size: f32, width: f32) -> Vec<Vec<PdfSpan>> {
    let mut lines = Vec::new();
    let mut line = Vec::<PdfSpan>::new();
    let mut line_width = 0.0;
    for word in pdf_words(spans) {
        let word_width = pdf_spans_width(&word, size);
        // El espacio lleva el estilo común a ambos lados, para que «dos palabras» en código
        // sigan siendo un solo tramo.
        let space = line.last().map_or(0, |last| last.style & word[0].style);
        let space_width = pdf_span_width(" ", space, size);
        if !line.is_empty() && line_width + space_width + word_width <= width {
            append_pdf_span(&mut line, " ", space);
            line_width += space_width;
        } else if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            line_width = 0.0;
        }
        if word_width <= width {
            for span in &word {
                append_pdf_span(&mut line, &span.text, span.style);
            }
            line_width += word_width;
            continue;
        }
        for span in &word {
            for ch in span.text.chars() {
                let mut buffer = [0; 4];
                let ch = ch.encode_utf8(&mut buffer);
                let ch_width = pdf_span_width(ch, span.style, size);
                if !line.is_empty() && line_width + ch_width > width {
                    lines.push(std::mem::take(&mut line));
                    line_width = 0.0;
                }
                append_pdf_span(&mut line, ch, span.style);
                line_width += ch_width;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn append_pdf_span(line: &mut Vec<PdfSpan>, text: &str, style: u8) {
    if let Some(last) = line.last_mut().filter(|last| last.style == style) {
        last.text.push_str(text);
    } else {
        line.push(PdfSpan {
            text: text.to_owned(),
            style,
        });
    }
}

fn pdf_builtin_font(style: u8) -> printpdf::BuiltinFont {
    use printpdf::BuiltinFont as F;
    match (style & 4 != 0, style & 1 != 0, style & 2 != 0) {
        (false, false, false) => F::Helvetica,
        (false, true, false) => F::HelveticaBold,
        (false, false, true) => F::HelveticaOblique,
        (false, true, true) => F::HelveticaBoldOblique,
        (true, false, false) => F::Courier,
        (true, true, false) => F::CourierBold,
        (true, false, true) => F::CourierOblique,
        (true, true, true) => F::CourierBoldOblique,
    }
}

/// Métricas por estilo. Cargar una fuente cuesta: se hace una vez por proceso.
static PDF_FONTS: std::sync::LazyLock<[Option<printpdf::ParsedFont>; 8]> =
    std::sync::LazyLock::new(|| {
        std::array::from_fn(|style| pdf_builtin_font(style as u8).get_parsed_font())
    });

fn pdf_span_width(text: &str, style: u8, size: f32) -> f32 {
    PDF_FONTS[usize::from(style & 7)].as_ref().map_or_else(
        || text.chars().count() as f32 * size * 0.5,
        |font| pdf_text_width(text, font, size),
    )
}

fn pdf_spans_width(spans: &[PdfSpan], size: f32) -> f32 {
    spans
        .iter()
        .map(|span| pdf_span_width(&span.text, span.style, size))
        .sum()
}

/// Negrita, cursiva y código con las mismas reglas que el DOCX ([`inline_runs`]). De un enlace
/// queda su texto: el destino ya va en las referencias.
fn parse_pdf_spans(text: &str) -> Vec<PdfSpan> {
    fn collect(spans: &mut Vec<PdfSpan>, text: &str, style: u8) {
        let mut rest = text;
        while !rest.is_empty() {
            if rest.starts_with('[')
                && let Some(close) = rest[1..].find("](")
                && let Some(end) = rest[close + 3..].find(')')
            {
                collect(spans, &rest[1..close + 1], style);
                rest = &rest[close + 3 + end + 1..];
                continue;
            }
            if let Some(found) = inline_marker(text, rest) {
                if found.bit == 4 {
                    // Un tabulador no se ve en un PDF: pasa a cuatro espacios.
                    append_pdf_span(spans, &found.inner.replace('\t', "    "), style | 4);
                } else {
                    collect(spans, found.inner, style | found.bit);
                }
                rest = found.rest;
                continue;
            }
            let next = next_inline_mark(rest);
            append_pdf_span(spans, &rest[..next], style);
            rest = &rest[next..];
        }
    }
    let mut spans = Vec::new();
    collect(&mut spans, text, 0);
    spans
}

/// Marca de estilo que se abre al principio de `rest`, que es el final de `text`.
struct InlineMarker<'a> {
    bit: u8,
    inner: &'a str,
    rest: &'a str,
}

/// Una marca solo abre si toca el texto que sigue y solo cierra si toca el que la precede. El
/// guion bajo, además, no cuenta dentro de una palabra: `ventas_2026_enero` queda como está.
fn inline_marker<'a>(text: &str, rest: &'a str) -> Option<InlineMarker<'a>> {
    let before = text[..text.len() - rest.len()].chars().next_back();
    let word = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
    for (marker, bit) in [("**", 1u8), ("__", 1u8), ("*", 2u8), ("_", 2u8), ("`", 4u8)] {
        let Some(inner) = rest.strip_prefix(marker) else {
            continue;
        };
        let underscore = marker.starts_with('_');
        if marker != "`" && (inner.starts_with(char::is_whitespace) || (underscore && word(before)))
        {
            continue;
        }
        let mark = marker.as_bytes()[0];
        let bytes = inner.as_bytes();
        let mut at = 0;
        let mut end = None;
        // Recorre las series de marcas: en `**a *b***` la doble cierra con las dos últimas, y
        // una marca simple nunca se cierra con una doble.
        while let Some(start) = bytes[at..].iter().position(|byte| *byte == mark) {
            let start = at + start;
            let run = bytes[start..]
                .iter()
                .take_while(|byte| **byte == mark)
                .count();
            at = start + run;
            let closes = if marker.len() == 2 {
                run >= 2
            } else {
                run % 2 == 1
            };
            if marker == "`" {
                if start > 0 {
                    end = Some(start);
                    break;
                }
            } else if closes
                && start > 0
                && !inner[..start].ends_with(char::is_whitespace)
                && !(underscore && word(inner[at..].chars().next()))
            {
                end = Some(at - marker.len());
                break;
            }
        }
        if let Some(end) = end {
            return Some(InlineMarker {
                bit,
                inner: &inner[..end],
                rest: &inner[end + marker.len()..],
            });
        }
    }
    None
}

/// Dónde empieza la siguiente posible marca o enlace, dejando al menos un carácter antes.
fn next_inline_mark(rest: &str) -> usize {
    rest.char_indices()
        .skip(1)
        .find(|(index, ch)| {
            matches!(ch, '*' | '_' | '`') || (*ch == '[' && has_markdown_link(&rest[*index..]))
        })
        .map_or(rest.len(), |(index, _)| index)
}

/// Coloca líneas y tablas de arriba abajo y abre páginas cuando hacen falta.
struct PdfLayout {
    document: printpdf::PdfDocument,
    operations: Vec<printpdf::Op>,
    /// Línea base del siguiente texto.
    cursor_y_mm: f32,
}

impl PdfLayout {
    fn new(document: printpdf::PdfDocument) -> Self {
        Self {
            document,
            operations: Vec::new(),
            cursor_y_mm: PDF_TOP_MM,
        }
    }

    fn break_page(&mut self) {
        self.document.pages.push(printpdf::PdfPage::new(
            printpdf::Mm(PAGE_WIDTH_MM),
            printpdf::Mm(PAGE_HEIGHT_MM),
            std::mem::take(&mut self.operations),
        ));
        self.cursor_y_mm = PDF_TOP_MM;
    }

    fn finish(mut self) -> printpdf::PdfDocument {
        if !self.operations.is_empty() {
            self.break_page();
        }
        self.document
    }

    fn text(&mut self, spans: &[PdfSpan], size: f32, x_mm: f32, y_mm: f32) {
        use printpdf::{Mm, Op, PdfFontHandle, Pt, TextItem, TextMatrix};
        self.operations.push(Op::StartTextSection);
        let mut x = x_mm;
        for span in spans {
            let font = pdf_builtin_font(span.style);
            self.operations.extend([
                Op::SetTextMatrix {
                    matrix: TextMatrix::Translate(Mm(x).into(), Mm(y_mm).into()),
                },
                Op::SetFont {
                    font: PdfFontHandle::Builtin(font),
                    size: Pt(size),
                },
                Op::ShowText {
                    items: vec![TextItem::Text(span.text.clone())],
                },
            ]);
            x += pdf_span_width(&span.text, span.style, size) / PT_PER_MM;
        }
        self.operations.push(Op::EndTextSection);
    }

    fn line(&mut self, spans: Vec<PdfSpan>, size: f32) {
        let height = pdf_line_height_mm(size);
        if self.cursor_y_mm - height < PDF_BOTTOM_MM {
            self.break_page();
        }
        self.text(&spans, size, PDF_MARGIN_MM, self.cursor_y_mm);
        self.cursor_y_mm -= height;
    }

    /// Dibuja la tabla con bordes. Una fila no se parte entre páginas salvo que no quepa en
    /// ninguna, y los títulos se repiten al empezar cada página.
    fn table(&mut self, headers: &[String], rows: &[Vec<String>]) {
        let columns = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(headers.len());
        if columns == 0 {
            return;
        }
        let widths = pdf_column_widths(headers, rows, columns);
        let header = PdfRow::new(headers, &widths, true);
        let page_mm = PDF_TABLE_TOP_MM - PDF_BOTTOM_MM;
        // Unos títulos enormes se repiten recortados para no dejar sin sitio a los datos.
        let repeated = header.shortened(PdfRow::lines_in(page_mm / 3.0));

        let mut top = self.cursor_y_mm + 2.0;
        let first = rows
            .first()
            .map_or(0.0, |row| PdfRow::new(row, &widths, false).height_mm());
        let start = header.height_mm() + first;
        if top - start < PDF_BOTTOM_MM && start <= page_mm && !self.operations.is_empty() {
            self.break_page();
            top = PDF_TABLE_TOP_MM;
        }
        top = self.row(header.clone(), &widths, top, None);
        for row in rows {
            let row = PdfRow::new(row, &widths, false);
            top = self.row(row, &widths, top, Some(&repeated));
        }
        // Baja lo bastante para que un título posterior no toque el borde.
        self.cursor_y_mm = top - 7.0;
    }

    /// Dibuja una fila desde `top` y devuelve dónde empieza la siguiente.
    fn row(
        &mut self,
        mut row: PdfRow,
        widths: &[f32],
        mut top: f32,
        header: Option<&PdfRow>,
    ) -> f32 {
        let header_mm = header.map_or(0.0, PdfRow::height_mm);
        let page_mm = PDF_TABLE_TOP_MM - PDF_BOTTOM_MM - header_mm;
        loop {
            let available = top - PDF_BOTTOM_MM;
            if row.height_mm() <= available {
                return self.draw_row(&row, widths, top);
            }
            // Cabe entera en una página nueva, o aquí no queda sitio útil para empezarla.
            let fitting = PdfRow::lines_in(available);
            if row.height_mm() > page_mm && fitting >= 3 {
                let rest = row.split_off(fitting);
                self.draw_row(&row, widths, top);
                row = rest;
            }
            self.break_page();
            top = PDF_TABLE_TOP_MM;
            if let Some(header) = header {
                top = self.draw_row(header, widths, top);
            }
        }
    }

    fn draw_row(&mut self, row: &PdfRow, widths: &[f32], top: f32) -> f32 {
        use printpdf::{Color, Mm, Op, PaintMode, Pt, Rect, Rgb};
        let gray = |value| Color::Rgb(Rgb::new(value, value, value, None));
        let height = row.height_mm();
        let bottom = top - height;
        let mut x = PDF_MARGIN_MM;
        self.operations.extend([
            Op::SaveGraphicsState,
            Op::SetOutlineThickness { pt: Pt(0.5) },
            Op::SetOutlineColor { col: gray(0.45) },
            Op::SetFillColor {
                col: gray(if row.header { 0.9 } else { 1.0 }),
            },
        ]);
        for width in widths {
            self.operations.push(Op::DrawRectangle {
                rectangle: Rect {
                    x: Mm(x).into(),
                    y: Mm(bottom).into(),
                    width: Mm(*width).into(),
                    height: Mm(height).into(),
                    mode: Some(PaintMode::FillStroke),
                    winding_order: None,
                },
            });
            x += width;
        }
        self.operations.push(Op::RestoreGraphicsState);
        x = PDF_MARGIN_MM;
        let line_mm = pdf_line_height_mm(PDF_CELL_FONT);
        for (cell, width) in row.cells.iter().zip(widths) {
            // La línea base queda a la altura de las mayúsculas bajo el borde superior.
            let mut y = top - PDF_CELL_PADDING_MM - PDF_CELL_FONT * 0.8 / PT_PER_MM;
            for line in cell {
                self.text(line, PDF_CELL_FONT, x + PDF_CELL_PADDING_MM, y);
                y -= line_mm;
            }
            x += width;
        }
        bottom
    }
}

/// Fila ya ajustada al ancho de sus columnas.
#[derive(Clone)]
struct PdfRow {
    cells: Vec<Vec<Vec<PdfSpan>>>,
    header: bool,
}

impl PdfRow {
    fn new(cells: &[String], widths: &[f32], header: bool) -> Self {
        let cells = widths
            .iter()
            .enumerate()
            .map(|(index, width)| {
                let text = cells.get(index).map_or("", String::as_str);
                let mut spans = parse_pdf_spans(text);
                if header {
                    for span in &mut spans {
                        span.style |= 1;
                    }
                }
                wrap_pdf_spans(
                    &spans,
                    PDF_CELL_FONT,
                    (width - 2.0 * PDF_CELL_PADDING_MM) * PT_PER_MM,
                )
            })
            .collect();
        Self { cells, header }
    }

    fn height_mm(&self) -> f32 {
        let lines = self.cells.iter().map(Vec::len).max().unwrap_or(0).max(1);
        lines as f32 * pdf_line_height_mm(PDF_CELL_FONT) + 2.0 * PDF_CELL_PADDING_MM
    }

    /// Líneas de celda que caben en `height_mm`.
    fn lines_in(height_mm: f32) -> usize {
        let lines = (height_mm - 2.0 * PDF_CELL_PADDING_MM) / pdf_line_height_mm(PDF_CELL_FONT);
        // El margen evita que un redondeo deje fuera una fila que cabe justa.
        (lines + 0.001).floor().max(0.0) as usize
    }

    /// Copia con un máximo de `lines` líneas por celda; lo recortado se marca con «…».
    fn shortened(&self, lines: usize) -> Self {
        let mut row = self.clone();
        for cell in &mut row.cells {
            if cell.len() > lines {
                cell.truncate(lines);
                if let Some(last) = cell.last_mut() {
                    // Quita dos caracteres para que «…» no se salga de la celda.
                    let total = last
                        .iter()
                        .map(|span| span.text.chars().count())
                        .sum::<usize>();
                    let keep = total.saturating_sub(2);
                    let mut left = keep;
                    for span in last.iter_mut() {
                        let count = span.text.chars().count();
                        if left >= count {
                            left -= count;
                        } else {
                            span.text = span.text.chars().take(left).collect();
                            left = 0;
                        }
                    }
                    last.retain(|span| !span.text.is_empty());
                    let style = last.last().map_or(0, |span| span.style);
                    append_pdf_span(last, "…", style);
                }
            }
        }
        row
    }

    /// Deja las primeras `lines` líneas y devuelve la continuación.
    fn split_off(&mut self, lines: usize) -> Self {
        Self {
            cells: self
                .cells
                .iter_mut()
                .map(|cell| cell.split_off(lines.min(cell.len())))
                .collect(),
            header: self.header,
        }
    }
}

/// Reparte el ancho según el contenido: las columnas cortas (importes, fechas) reciben lo que
/// necesitan para no partirse y el resto se lo reparten las largas según su texto.
fn pdf_column_widths(headers: &[String], rows: &[Vec<String>], columns: usize) -> Vec<f32> {
    let mut longest_word = vec![0.0f32; columns];
    let mut natural = vec![0.0f32; columns];
    let cells = std::iter::once(headers).chain(rows.iter().map(|row| &row[..]));
    for (row, cells) in cells.enumerate() {
        for (index, cell) in cells.iter().enumerate() {
            // Los títulos se escriben en negrita.
            let bold = u8::from(row == 0);
            let mut spans = parse_pdf_spans(cell);
            for span in &mut spans {
                span.style |= bold;
            }
            let width = |spans: &[PdfSpan]| {
                pdf_spans_width(spans, PDF_CELL_FONT) / PT_PER_MM + 2.0 * PDF_CELL_PADDING_MM + 0.2
            };
            let word = pdf_words(&spans)
                .iter()
                .map(|word| width(word))
                .fold(0.0, f32::max);
            longest_word[index] = longest_word[index].max(word);
            natural[index] = natural[index].max(width(&spans));
        }
    }

    let mut widths = vec![0.0f32; columns];
    let mut remaining = PDF_CONTENT_MM;
    let mut long: Vec<usize> = (0..columns).collect();
    // Cada columna que cabe en su parte igual libera sitio para las demás.
    loop {
        let equal = remaining / long.len().max(1) as f32;
        let (short, rest): (Vec<usize>, Vec<usize>) =
            long.iter().partition(|index| natural[**index] <= equal);
        for index in &short {
            widths[*index] = natural[*index];
            remaining -= natural[*index];
        }
        long = rest;
        if short.is_empty() || long.is_empty() {
            break;
        }
    }
    if long.is_empty() {
        // Todo cabe en una línea: lo que sobra se reparte en proporción.
        let total: f32 = widths.iter().sum();
        return widths
            .iter()
            .map(|width| {
                if total > 0.0 {
                    width * PDF_CONTENT_MM / total
                } else {
                    PDF_CONTENT_MM / columns as f32
                }
            })
            .collect();
    }
    let equal = remaining / long.len() as f32;
    for index in &long {
        widths[*index] = longest_word[*index].min(equal);
        remaining -= widths[*index];
    }
    let wanted: f32 = long.iter().map(|i| natural[*i] - widths[*i]).sum();
    for index in &long {
        let share = if wanted > 0.0 {
            (natural[*index] - widths[*index]) / wanted
        } else {
            1.0 / long.len() as f32
        };
        widths[*index] += remaining * share;
    }
    widths
}

fn push_wrapped_pdf_lines(
    lines: &mut Vec<(String, f32)>,
    text: &str,
    font_size: f32,
    font: &printpdf::ParsedFont,
    max_width_pt: f32,
) {
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if pdf_text_width(&candidate, font, font_size) <= max_width_pt {
            line = candidate;
            continue;
        }
        if !line.is_empty() {
            lines.push((std::mem::take(&mut line), font_size));
        }
        for ch in word.chars() {
            let candidate = format!("{line}{ch}");
            if !line.is_empty() && pdf_text_width(&candidate, font, font_size) > max_width_pt {
                lines.push((std::mem::take(&mut line), font_size));
            }
            line.push(ch);
        }
    }
    if !line.is_empty() {
        lines.push((line, font_size));
    }
}

fn pdf_text_width(text: &str, font: &printpdf::ParsedFont, font_size: f32) -> f32 {
    let fallback_gid = font.lookup_glyph_index('?'.into()).unwrap_or_default();
    let units_per_em = f32::from(font.units_per_em.max(1));
    text.chars()
        .map(|ch| {
            let glyph = font.lookup_glyph_index(ch as u32).unwrap_or(fallback_gid);
            f32::from(font.get_glyph_width(glyph).unwrap_or(font.units_per_em / 2)) * font_size
                / units_per_em
        })
        .sum()
}

/// Serializa el informe en un DOCX OOXML mínimo con entradas ZIP `stored`.
#[cfg(test)]
pub(crate) fn docx_bytes(report: &Report) -> io::Result<Vec<u8>> {
    docx_bytes_with_comments(report, &[], &[])
}

fn docx_bytes_with_comments(
    report: &Report,
    comments: &[OfficeReportComment],
    allowed_origins: &[&str],
) -> io::Result<Vec<u8>> {
    let mut document = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#,
    );
    let mut inline_links = Vec::new();
    paragraph_inline(
        &mut document,
        &report.title,
        Some("Title"),
        &mut inline_links,
        report.references.len() + 3,
    );
    for section in &report.sections {
        if !section.heading.is_empty() {
            paragraph_inline(
                &mut document,
                &section.heading,
                Some("Heading1"),
                &mut inline_links,
                report.references.len() + 3,
            );
        }
        for block in &section.blocks {
            match block {
                ReportBlock::Paragraph(text) => paragraph_inline(
                    &mut document,
                    text,
                    None,
                    &mut inline_links,
                    report.references.len() + 3,
                ),
                ReportBlock::ListItem { text, ordered } => list_paragraph(
                    &mut document,
                    text,
                    *ordered,
                    &mut inline_links,
                    report.references.len() + 3,
                ),
                ReportBlock::Table { headers, rows } => {
                    document.push_str("<w:tbl><w:tblPr><w:tblBorders><w:top w:val=\"single\"/><w:left w:val=\"single\"/><w:bottom w:val=\"single\"/><w:right w:val=\"single\"/><w:insideH w:val=\"single\"/><w:insideV w:val=\"single\"/></w:tblBorders></w:tblPr>");
                    table_row(
                        &mut document,
                        headers,
                        true,
                        &mut inline_links,
                        report.references.len() + 3,
                    );
                    for row in rows {
                        table_row(
                            &mut document,
                            row,
                            false,
                            &mut inline_links,
                            report.references.len() + 3,
                        );
                    }
                    document.push_str("</w:tbl>");
                }
            }
        }
    }
    if let Some(footer) = &report.footer {
        paragraph_inline(
            &mut document,
            footer,
            Some("FooterText"),
            &mut inline_links,
            report.references.len() + 3,
        );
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
    if !comments.is_empty() {
        paragraph(&mut document, "Comentarios de revisión", Some("Heading1"));
        for (index, comment) in comments.iter().enumerate() {
            let mut warnings = Vec::new();
            let quote = clean_text(
                &comment.quote,
                &[],
                allowed_origins,
                &mut Vec::new(),
                &mut warnings,
            );
            let note = clean_text(
                &comment.note,
                &[],
                allowed_origins,
                &mut Vec::new(),
                &mut warnings,
            );
            let text = format!(
                "{}. Sobre el fragmento (aparición {}): «{}»",
                index + 1,
                comment.occurrence + 1,
                quote
            );
            paragraph(&mut document, &text, None);
            paragraph(&mut document, &format!("Comentario: {note}"), None);
        }
    }
    let page_width_twips = (PAGE_WIDTH_MM * TWIPS_PER_MM).round() as u32;
    let page_height_twips = (PAGE_HEIGHT_MM * TWIPS_PER_MM).round() as u32;
    document.push_str(&format!("<w:sectPr><w:pgSz w:w=\"{page_width_twips}\" w:h=\"{page_height_twips}\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"));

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
    rels.push_str("<Relationship Id=\"rId");
    rels.push_str(&(report.references.len() + 2).to_string());
    rels.push_str("\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>");
    for (index, url) in inline_links.iter().enumerate() {
        rels.push_str("<Relationship Id=\"rId");
        rels.push_str(&(report.references.len() + 3 + index).to_string());
        rels.push_str("\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"");
        xml_attr(&mut rels, url);
        rels.push_str("\" TargetMode=\"External\"/>");
    }
    rels.push_str("</Relationships>");
    let files: [(&str, &[u8]); 6] = [
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/styles.xml", STYLES.as_bytes()),
        ("word/numbering.xml", NUMBERING.as_bytes()),
    ];
    stored_zip(&files, "DOCX")
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;
const NUMBERING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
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

fn paragraph_inline(
    out: &mut String,
    text: &str,
    style: Option<&str>,
    links: &mut Vec<String>,
    first_link_id: usize,
) {
    out.push_str("<w:p>");
    if let Some(style) = style {
        out.push_str("<w:pPr><w:pStyle w:val=\"");
        out.push_str(style);
        out.push_str("\"/></w:pPr>");
    }
    inline_runs(out, text, 0, links, first_link_id);
    out.push_str("</w:p>");
}

fn list_paragraph(
    out: &mut String,
    text: &str,
    ordered: bool,
    links: &mut Vec<String>,
    first_link_id: usize,
) {
    let num_id = if ordered { 2 } else { 1 };
    out.push_str("<w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"");
    out.push_str(&num_id.to_string());
    out.push_str("\"/></w:numPr></w:pPr>");
    inline_runs(out, text, 0, links, first_link_id);
    out.push_str("</w:p>");
}

fn inline_runs(
    out: &mut String,
    text: &str,
    style: u8,
    links: &mut Vec<String>,
    first_link_id: usize,
) {
    let mut rest = text;
    while !rest.is_empty() {
        if rest.starts_with('[')
            && let Some(close) = rest[1..].find("](")
            && let Some(end) = rest[close + 3..].find(')')
        {
            let label_end = close + 1;
            let url_start = label_end + 2;
            let url_end = url_start + end;
            let link_index = links.len();
            links.push(rest[url_start..url_end].to_owned());
            out.push_str("<w:hyperlink r:id=\"rId");
            out.push_str(&(first_link_id + link_index).to_string());
            out.push_str("\">");
            inline_runs(out, &rest[1..label_end], style | 8, links, first_link_id);
            out.push_str("</w:hyperlink>");
            rest = &rest[url_end + 1..];
            continue;
        }

        if let Some(found) = inline_marker(text, rest) {
            if found.bit == 4 {
                emit_run(out, found.inner, style | 4);
            } else {
                inline_runs(out, found.inner, style | found.bit, links, first_link_id);
            }
            rest = found.rest;
            continue;
        }
        let next = next_inline_mark(rest);
        emit_run(out, &rest[..next], style);
        rest = &rest[next..];
    }
}

fn has_markdown_link(text: &str) -> bool {
    text.starts_with('[')
        && text
            .find("](")
            .and_then(|close| text[close + 2..].find(')'))
            .is_some()
}

fn emit_run(out: &mut String, text: &str, style: u8) {
    if text.is_empty() {
        return;
    }
    out.push_str("<w:r>");
    if style != 0 {
        out.push_str("<w:rPr>");
        if style & 1 != 0 {
            out.push_str("<w:b/>");
        }
        if style & 2 != 0 {
            out.push_str("<w:i/>");
        }
        if style & 4 != 0 {
            out.push_str(
                "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/><w:shd w:fill=\"F2F2F2\"/>",
            );
        }
        if style & 8 != 0 {
            out.push_str("<w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/>");
        }
        out.push_str("</w:rPr>");
    }
    out.push_str("<w:t xml:space=\"preserve\">");
    xml_text(out, text);
    out.push_str("</w:t></w:r>");
}

fn table_row(
    out: &mut String,
    cells: &[String],
    header: bool,
    links: &mut Vec<String>,
    first_link_id: usize,
) {
    // Ninguna fila se parte entre páginas y los títulos se repiten en cada una.
    out.push_str("<w:tr><w:trPr><w:cantSplit/>");
    if header {
        out.push_str("<w:tblHeader/>");
    }
    out.push_str("</w:trPr>");
    for cell in cells {
        out.push_str("<w:tc><w:tcPr><w:tcW w:w=\"0\" w:type=\"auto\"/></w:tcPr>");
        out.push_str("<w:p>");
        inline_runs(out, cell, u8::from(header), links, first_link_id);
        out.push_str("</w:p></w:tc>");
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
    for ch in title
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(transliterate)
    {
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

fn transliterate(ch: char) -> Vec<char> {
    let replacement = match ch {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => "a",
        'æ' => "ae",
        'ç' => "c",
        'é' | 'è' | 'ê' | 'ë' => "e",
        'í' | 'ì' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => "o",
        'œ' => "oe",
        'ß' => "ss",
        'ú' | 'ù' | 'û' | 'ü' => "u",
        'ý' | 'ÿ' => "y",
        _ => return vec![ch],
    };
    replacement.chars().collect()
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
                let label = clean_text(
                    &tail[1..close],
                    definitions,
                    allowed_origins,
                    references,
                    warnings,
                );
                if allowed_url(destination, allowed_origins) {
                    clean.push('[');
                    clean.push_str(&label);
                    clean.push_str("](");
                    clean.push_str(destination);
                    clean.push(')');
                } else {
                    clean.push_str(&label);
                    warnings.push(if is_local_url(destination) {
                        Warning::LocalPath
                    } else {
                        Warning::ExternalResource
                    });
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

    fn styled(text: &str) -> Vec<(String, u8)> {
        parse_pdf_spans(text)
            .into_iter()
            .map(|span| (span.text, span.style))
            .collect()
    }

    #[test]
    fn pdf_inline_markdown_matches_docx_rules() {
        let cases: &[(&str, &[(&str, u8)])] = &[
            (
                "**fuerte** y *leve*",
                &[("fuerte", 1), (" y ", 0), ("leve", 2)],
            ),
            ("***ambas***", &[("ambas", 3)]),
            ("**a *b***", &[("a ", 1), ("b", 3)]),
            ("*a **b** c*", &[("a ", 2), ("b", 3), (" c", 2)]),
            ("`**x**` queda", &[("**x**", 4), (" queda", 0)]),
            ("sin cerrar** y *tampoco", &[("sin cerrar** y *tampoco", 0)]),
            (
                "ventas_2026_enero __init__.py",
                &[("ventas_2026_enero ", 0), ("init", 1), (".py", 0)],
            ),
            ("3 * 4 * 5 = 60", &[("3 * 4 * 5 = 60", 0)]),
            (
                "ver [**el informe**](https://ejemplo.test/a_b_c).",
                &[("ver ", 0), ("el informe", 1), (".", 0)],
            ),
            ("nota [1] y **[2]**", &[("nota [1] y ", 0), ("[2]", 1)]),
            ("", &[]),
        ];
        for (text, expected) in cases {
            let expected: Vec<_> = expected
                .iter()
                .map(|(t, s)| ((*t).to_owned(), *s))
                .collect();
            assert_eq!(styled(text), expected, "{text}");
        }
        // El DOCX conserva los mismos guiones bajos y asteriscos sueltos.
        let report = build_report(
            "Informe",
            1,
            "ventas_2026_enero son 3 * 4 * 5 y **fin**.",
            &[],
        );
        let docx = String::from_utf8_lossy(&docx_bytes(&report).unwrap()).into_owned();
        assert!(
            docx.contains("ventas")
                && docx.contains("<w:b/></w:rPr><w:t xml:space=\"preserve\">fin</w:t>")
        );
        let plain: String = docx
            .split("<w:t xml:space=\"preserve\">")
            .skip(1)
            .filter_map(|part| part.split("</w:t>").next())
            .collect();
        assert!(
            plain.contains("ventas_2026_enero son 3 * 4 * 5 y fin."),
            "{plain}"
        );
    }

    #[test]
    fn pdf_wraps_styled_words_without_losing_text_or_leaving_the_margin() {
        let text = "Total **revisado**. Con `codigo_largo` y ***todo junto***, ".repeat(30)
            + &format!("**{}**fin", "larguísima".repeat(60));
        let width = 60.0 * PT_PER_MM;
        let lines = wrap_pdf_spans(&parse_pdf_spans(&text), 11.0, width);
        for line in &lines {
            assert!(pdf_spans_width(line, 11.0) <= width + 0.01, "{line:?}");
            let first = &line[0].text;
            assert!(!first.starts_with(['.', ',', ' ']), "{first:?}");
        }
        let compact = |text: &str| text.split_whitespace().collect::<String>();
        let shown: String = lines
            .iter()
            .flatten()
            .map(|span| span.text.as_str())
            .collect();
        assert_eq!(
            compact(&shown),
            compact(&text.replace("***", "").replace("**", "").replace('`', ""))
        );
    }

    #[test]
    fn pdf_keeps_code_spacing_and_combines_code_with_other_styles() {
        let lines = wrap_pdf_spans(
            &parse_pdf_spans("Usa `a   b` y  **`fuerte`** *`leve`*"),
            11.0,
            500.0,
        );
        let shown: Vec<_> = lines[0]
            .iter()
            .map(|span| (span.text.as_str(), span.style))
            .collect();
        assert_eq!(
            shown,
            [
                ("Usa ", 0),
                ("a   b", 4),
                (" y ", 0),
                ("fuerte", 5),
                (" ", 4),
                ("leve", 6)
            ]
        );
        // Un tabulador se ve, y al partir la línea no se pierde nada ni se sale del margen.
        assert_eq!(styled("`a\tb`"), [("a    b".to_owned(), 4)]);
        let code = format!("`{}`", "uno  dos\ttres ".repeat(12));
        let width = 120.0;
        let lines = wrap_pdf_spans(&parse_pdf_spans(&code), 11.0, width);
        assert!(lines.len() > 5);
        assert!(
            lines
                .iter()
                .all(|line| pdf_spans_width(line, 11.0) <= width + 0.01)
        );
        let shown: String = lines
            .iter()
            .flatten()
            .map(|span| span.text.as_str())
            .collect();
        assert_eq!(shown.matches("uno  dos    tres").count(), 12, "{shown}");
        for (style, font) in [
            (4, printpdf::BuiltinFont::Courier),
            (5, printpdf::BuiltinFont::CourierBold),
            (6, printpdf::BuiltinFont::CourierOblique),
            (7, printpdf::BuiltinFont::CourierBoldOblique),
        ] {
            assert_eq!(pdf_builtin_font(style), font);
        }
    }

    #[test]
    fn pdf_shows_styles_in_paragraphs_lists_and_cells() {
        let report = build_report(
            "Informe",
            1,
            "## Sección **clave**\n\nUn **párrafo**.\n\n- Una *lista*\n\n| Campo | Valor |\n|---|---|\n| **`celda`** | **1** |",
            &[],
        );
        let pages = parsed_pdf(&report).extract_text();
        let text = pages.concat().join(" ");
        for mark in ['*', '`'] {
            assert!(!text.contains(mark), "{text}");
        }
        let raw = String::from_utf8_lossy(&pdf_bytes(&report).unwrap()).into_owned();
        for font in ["Helvetica-Bold", "Helvetica-Oblique", "Courier-Bold"] {
            assert!(raw.contains(font), "falta {font}");
        }
    }

    pub(super) fn stored_entry<'a>(archive: &'a [u8], wanted: &str) -> &'a str {
        let mut at = 0usize;
        while archive
            .get(at..at + 4)
            .is_some_and(|sig| sig == b"PK\x03\x04")
        {
            let size = u32::from_le_bytes(archive[at + 18..at + 22].try_into().unwrap()) as usize;
            let name_len =
                u16::from_le_bytes(archive[at + 26..at + 28].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(archive[at + 28..at + 30].try_into().unwrap()) as usize;
            let name_start = at + 30;
            let data_start = name_start + name_len + extra_len;
            let data_end = data_start + size;
            let name = std::str::from_utf8(&archive[name_start..name_start + name_len]).unwrap();
            if name == wanted {
                return std::str::from_utf8(&archive[data_start..data_end]).unwrap();
            }
            at = data_end;
        }
        panic!("no se encontró {wanted} en el DOCX");
    }

    #[test]
    fn pdf_wraps_long_paragraph_and_table_cell_without_losing_text() {
        let long_paragraph = format!("INICIOPARRAFO{}FINPARRAFO", "parrafo-largo".repeat(500));
        let long_cell = format!("INICIOCELDA{}FINCELDA", "celda-larga".repeat(350));
        let markdown = format!(
            "## Resumen\n\n| Concepto | Descripción |\n|---|---|\n| Informe | {long_cell} |\n\n{long_paragraph}"
        );
        let report = build_report("Informe de Café", 3, &markdown, &[]);
        let bytes = pdf_bytes(&report).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let pdf = printpdf::PdfDocument::parse(
            &bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap();
        let pages = pdf.extract_text();
        assert!(
            pages.len() > 1,
            "el contenido largo debe continuar en otra página"
        );
        let extracted = pages.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let compact: String = extracted.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(
            compact.contains(&long_paragraph),
            "se truncó el párrafo largo"
        );
        assert!(compact.contains(&long_cell), "se truncó la celda larga");
        let printable_right_edge = 210.0 * 72.0 / 25.4 - 18.0 * 72.0 / 25.4;
        for page in pdf.extract_text_boxes() {
            for line in page.lines {
                assert!(
                    line.bbox[2] <= printable_right_edge + 1.0,
                    "línea fuera del margen imprimible: {:?}",
                    line.bbox
                );
            }
        }
    }

    #[test]
    fn pdf_keeps_long_report_table_and_three_allowed_citations_across_pages() {
        let mut markdown = String::from(
            "## Encabezado largo con acentos: extraordinariamente detallado para probar el ajuste de línea\n\n| Concepto | Importe |\n|---|---:|\n",
        );
        for row in 0..60 {
            markdown.push_str(&format!("| Café {row} | 1.234,56 € |\n"));
        }
        markdown.push_str(
            "\nCitas [^1], [^2] y [^3].\n\n[^1]: https://ejemplo.test/uno\n[^2]: https://ejemplo.test/dos\n[^3]: https://ejemplo.test/tres",
        );
        let report = build_report(
            "Informe de Café — revisión de 1.234,56 €",
            4,
            &markdown,
            &["https://ejemplo.test"],
        );
        let bytes = pdf_bytes(&report).unwrap();
        let pdf = printpdf::PdfDocument::parse(
            &bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap();
        let pages = pdf.extract_text();
        assert!(
            pages.len() >= 2,
            "la tabla de muestra debe ocupar dos páginas"
        );
        let extracted = pages
            .iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        for expected in [
            "Informe de Café — revisión de 1.234,56 € — revisión 4",
            "Encabezado largo con acentos",
            "1.234,56 €",
            "[1] https://ejemplo.test/uno",
            "[2] https://ejemplo.test/dos",
            "[3] https://ejemplo.test/tres",
        ] {
            assert!(
                extracted.contains(expected),
                "falta {expected:?} en {extracted:?}"
            );
        }
        for row in 0..60 {
            let expected = format!("Café {row} 1.234,56 €");
            assert!(
                extracted.contains(&expected),
                "falta la fila {row} o su importe en {extracted:?}"
            );
        }
        assert!(pages[0].iter().any(|text| text.contains("Café 0")));
        assert!(
            pages[1..]
                .iter()
                .any(|page| page.iter().any(|text| text.contains("Café 59")))
        );

        let margin_pt = 18.0 * 72.0 / 25.4;
        let page_width_pt = 210.0 * 72.0 / 25.4;
        let page_height_pt = 297.0 * 72.0 / 25.4;
        let pages_with_boxes = pdf.extract_text_boxes();
        assert!(
            pages_with_boxes.iter().any(|page| !page.lines.is_empty()),
            "la extracción debe producir líneas de texto para comprobar los márgenes"
        );
        for page in pages_with_boxes {
            for line in page.lines {
                assert!(
                    line.bbox[0] >= margin_pt - 1.0
                        && line.bbox[1] >= margin_pt - 1.0
                        && line.bbox[2] <= page_width_pt - margin_pt + 1.0
                        && line.bbox[3] <= page_height_pt - margin_pt + 1.0,
                    "línea fuera de los cuatro márgenes imprimibles: {:?}",
                    line.bbox
                );
            }
        }
    }

    #[test]
    fn pdf_keeps_long_table_cell_wrapped_within_page_margins() {
        let long_cell = format!("INICIOCELDA{}FINCELDA", "celda-larga".repeat(900));
        let markdown = format!("| Concepto | Descripción |\n|---|---|\n| Informe | {long_cell} |");
        let report = build_report("Informe de Café", 3, &markdown, &[]);
        let bytes = pdf_bytes(&report).unwrap();
        let pdf = printpdf::PdfDocument::parse(
            &bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap();

        let pages = pdf.extract_text();
        assert!(pages.len() > 1, "la celda debe continuar en otra página");
        let extracted = pages.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let compact: String = extracted.chars().filter(|ch| !ch.is_whitespace()).collect();
        // Los títulos se repiten en cada página, en medio de la celda partida.
        let compact = compact.replace("ConceptoDescripción", "");
        assert!(compact.contains(&long_cell), "se truncó la celda larga");

        let printable_left_edge = 18.0 * 72.0 / 25.4;
        let printable_right_edge = 210.0 * 72.0 / 25.4 - 18.0 * 72.0 / 25.4;
        let printable_top_edge = 18.0 * 72.0 / 25.4;
        let printable_bottom_edge = (297.0 - 18.0) * 72.0 / 25.4;
        let pages = pdf.extract_text_boxes().into_iter().collect::<Vec<_>>();
        let cell_pages = pages
            .iter()
            .filter(|page| {
                page.lines.iter().any(|line| {
                    line.words
                        .iter()
                        .any(|word| word.text.contains("CELDA") || word.text.contains("celda"))
                })
            })
            .count();
        assert!(
            cell_pages > 1,
            "la celda debe aparecer en más de una página"
        );
        let cell_lines = pages
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| {
                line.words
                    .iter()
                    .any(|word| word.text.contains("CELDA") || word.text.contains("celda"))
            })
            .collect::<Vec<_>>();
        assert!(
            cell_lines.len() > 2,
            "la celda debe envolverse en varias líneas"
        );
        for line in cell_lines {
            assert!(
                line.bbox[0] >= printable_left_edge - 1.0,
                "línea fuera del margen izquierdo: {:?}",
                line.bbox
            );
            assert!(
                line.bbox[2] <= printable_right_edge + 1.0,
                "línea fuera del margen derecho: {:?}",
                line.bbox
            );
            assert!(
                line.bbox[1] >= printable_top_edge - 1.0,
                "línea fuera del límite superior imprimible: {:?}",
                line.bbox
            );
            assert!(
                line.bbox[3] <= printable_bottom_edge + 1.0,
                "línea fuera del límite inferior imprimible: {:?}",
                line.bbox
            );
        }
    }

    #[test]
    fn pdf_includes_allowed_citations_and_footer_notes() {
        let markdown = "## Resumen\nVentas citadas [^1].\n\n<footer>Nota de revisión: conservar el contexto.</footer>\n\n[^1]: https://ejemplo.test/informe";
        let report = build_report("Informe de Café", 3, markdown, &["https://ejemplo.test"]);
        let bytes = pdf_bytes(&report).unwrap();
        let extracted = printpdf::PdfDocument::parse(
            &bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap()
        .extract_text()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        assert!(
            extracted.contains("[1] https://ejemplo.test/informe"),
            "no se conservó la referencia permitida: {extracted}"
        );
        assert!(
            extracted.contains("Nota de revisión: conservar el contexto."),
            "no se conservó la nota del informe: {extracted}"
        );
    }

    #[test]
    fn pdf_renders_allowed_markdown_links_as_label_only() {
        let report = build_report(
            "Informe",
            1,
            "Consulta [el informe](https://ejemplo.test/ayuda).",
            &["https://ejemplo.test"],
        );
        let bytes = pdf_bytes(&report).unwrap();
        let extracted = printpdf::PdfDocument::parse(
            &bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap()
        .extract_text()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");

        assert!(extracted.contains("Consulta el informe."));
        assert!(!extracted.contains("[el informe](https://ejemplo.test/ayuda)"));
    }

    fn parsed_pdf(report: &Report) -> printpdf::PdfDocument {
        printpdf::PdfDocument::parse(
            &pdf_bytes(report).unwrap(),
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn pdf_tables_repeat_headers_and_keep_rows_whole() {
        let mut markdown = String::from("| Concepto | Importe | Observaciones |\n|---|---|---|\n");
        for row in 0..44 {
            let note = "nota larga con acentos: campaña y año ".repeat(1 + row % 5);
            markdown.push_str(&format!(
                "| Partida {row} | {row}00,50 € | {note}fin{row}. |\n"
            ));
        }
        let pages = parsed_pdf(&build_report("Informe", 1, &markdown, &[])).extract_text();
        assert!(pages.len() >= 2);
        for page in &pages {
            let text = page.join(" ");
            assert!(!text.contains('|'), "la tabla no se escribe con barras");
            assert_eq!(
                text.matches("Concepto Importe Observaciones").count(),
                1,
                "cada página lleva los títulos una vez: {text:?}"
            );
        }
        for row in 0..44 {
            let page = pages
                .iter()
                .map(|page| page.join(" "))
                .find(|page| page.contains(&format!("Partida {row} ")))
                .unwrap_or_else(|| panic!("falta la fila {row}"));
            assert!(page.contains(&format!("{row}00,50 €")));
            assert!(
                page.contains(&format!("fin{row}.")),
                "la fila {row} se parte entre páginas"
            );
        }
    }

    #[test]
    fn pdf_table_columns_fit_the_page_and_follow_their_content() {
        let cells = |texts: &[&str]| texts.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
        let headers = cells(&["N.º", "Descripción"]);
        let rows = vec![cells(&["1", &"texto ".repeat(80)])];
        let widths = pdf_column_widths(&headers, &rows, 2);
        assert!((widths.iter().sum::<f32>() - PDF_CONTENT_MM).abs() < 0.01);
        assert!(widths[1] > widths[0] * 5.0, "{widths:?}");
        // Un importe no se parte aunque a su lado haya mucho texto.
        let rows = vec![cells(&["1234567,50 €", &"texto ".repeat(800)])];
        let widths = pdf_column_widths(&headers, &rows, 2);
        assert_eq!(PdfRow::new(&rows[0], &widths, false).cells[0].len(), 1);

        // Muchas columnas, palabras que no caben y tablas vacías siguen sumando el ancho útil.
        let many = vec!["palabralarguísima".repeat(3); 20];
        let widths = pdf_column_widths(&many, &[], 20);
        assert!((widths.iter().sum::<f32>() - PDF_CONTENT_MM).abs() < 0.01);
        assert!(
            widths
                .iter()
                .all(|width| *width > 2.0 * PDF_CELL_PADDING_MM)
        );
        let empty = vec![String::new(); 3];
        let widths = pdf_column_widths(&empty, &[], 3);
        assert!(
            widths
                .iter()
                .all(|width| (width - PDF_CONTENT_MM / 3.0).abs() < 0.01)
        );
    }

    #[test]
    fn pdf_tables_survive_huge_headers_and_uneven_rows() {
        let word = "título ".repeat(900);
        let report = Report {
            sections: vec![ReportSection {
                heading: String::new(),
                blocks: vec![
                    ReportBlock::Table {
                        headers: vec![format!("{word}FINTITULO"), "B".into()],
                        rows: vec![
                            vec!["uno".into()],
                            vec!["x".into(), "y".into(), "TRES".into()],
                        ],
                    },
                    ReportBlock::Table {
                        headers: Vec::new(),
                        rows: Vec::new(),
                    },
                    ReportBlock::Paragraph("Después".into()),
                ],
            }],
            ..build_report("Informe", 1, "Texto", &[])
        };
        let pages = parsed_pdf(&report).extract_text();
        assert!(pages.len() < 10, "{} páginas", pages.len());
        let text = pages.concat().join(" ");
        for expected in ["FINTITULO", "uno", "TRES", "Después"] {
            assert_eq!(text.matches(expected).count(), 1, "{expected}");
        }

        // Las páginas siguientes identifican las columnas con los títulos recortados.
        let rows = (0..90)
            .map(|row| vec![format!("fila{row}"), "dato".into()])
            .collect();
        let report = Report {
            sections: vec![ReportSection {
                heading: String::new(),
                blocks: vec![ReportBlock::Table {
                    headers: vec![format!("INICIO {word}FINTITULO"), "COLUMNAB".into()],
                    rows,
                }],
            }],
            ..build_report("Informe", 1, "Texto", &[])
        };
        let pages = parsed_pdf(&report).extract_text();
        assert!(pages.len() < 12, "{} páginas", pages.len());
        let with_rows: Vec<_> = pages
            .iter()
            .map(|page| page.join(" "))
            .filter(|page| page.contains("fila"))
            .collect();
        assert!(with_rows.len() >= 3);
        for page in &with_rows[1..] {
            assert!(
                page.contains("INICIO") && page.contains("COLUMNAB"),
                "{page:?}"
            );
            assert!(
                page.contains('…') && !page.contains("FINTITULO"),
                "{page:?}"
            );
        }
        let text = pages.concat().join(" ");
        for row in 0..90 {
            assert_eq!(
                text.matches(&format!("fila{row} ")).count(),
                1,
                "fila {row}"
            );
        }
    }

    #[test]
    fn docx_tables_repeat_a_bold_header_and_keep_rows_whole() {
        let report = build_report("Informe", 1, "| A | B |\n|---|---|\n| uno | dos |", &[]);
        let docx = String::from_utf8_lossy(&docx_bytes(&report).unwrap()).into_owned();
        assert!(docx.contains("<w:tr><w:trPr><w:cantSplit/><w:tblHeader/></w:trPr>"));
        assert_eq!(docx.matches("<w:tblHeader/>").count(), 1);
        assert_eq!(docx.matches("<w:cantSplit/>").count(), 2);
        assert!(docx.contains("<w:b/></w:rPr><w:t xml:space=\"preserve\">A</w:t>"));
        assert!(docx.contains("<w:r><w:t xml:space=\"preserve\">uno</w:t>"));
    }

    #[test]
    fn docx_and_pdf_use_a4_page_dimensions() {
        let report = build_report("Informe", 1, "Texto", &[]);
        let docx = docx_bytes(&report).unwrap();
        let mut at = 0usize;
        let mut document_xml = None;
        while docx.get(at..at + 4).is_some_and(|sig| sig == b"PK\x03\x04") {
            let size = u32::from_le_bytes(docx[at + 18..at + 22].try_into().unwrap()) as usize;
            let name_len = u16::from_le_bytes(docx[at + 26..at + 28].try_into().unwrap()) as usize;
            let extra_len = u16::from_le_bytes(docx[at + 28..at + 30].try_into().unwrap()) as usize;
            let start = at + 30 + name_len + extra_len;
            let end = start + size;
            let name = std::str::from_utf8(&docx[at + 30..at + 30 + name_len]).unwrap();
            if name == "word/document.xml" {
                document_xml = Some(String::from_utf8(docx[start..end].to_vec()).unwrap());
                break;
            }
            at = end;
        }
        let document_xml = document_xml.unwrap();
        assert!(document_xml.contains("<w:pgSz w:w=\"11906\" w:h=\"16838\"/>"));

        let pdf = String::from_utf8_lossy(&pdf_bytes(&report).unwrap()).into_owned();
        let media_box = pdf
            .split_once("/MediaBox[")
            .and_then(|(_, rest)| rest.split_once(']').map(|(box_text, _)| box_text))
            .expect("el PDF debe declarar MediaBox");
        let dimensions: Vec<f32> = media_box
            .split_whitespace()
            .map(|value| value.parse().unwrap())
            .collect();
        assert_eq!(dimensions.len(), 4);
        assert!((dimensions[2] - PAGE_WIDTH_MM * 72.0 / 25.4).abs() < 0.01);
        assert!((dimensions[3] - PAGE_HEIGHT_MM * 72.0 / 25.4).abs() < 0.01);
    }

    #[test]
    fn docx_treats_markdown_inside_inline_code_as_literal_text() {
        let report = build_report("Informe", 1, "El valor `**x**` queda literal.", &[]);
        let bytes = docx_bytes(&report).unwrap();
        let document = stored_entry(&bytes, "word/document.xml");

        assert!(document.contains("Consolas"));
        assert!(document.contains("<w:t xml:space=\"preserve\">**x**</w:t>"));
        assert!(!document.contains("<w:b/>"));
    }

    #[test]
    fn docx_keeps_each_review_comment_next_to_its_exact_quoted_occurrence() {
        let report = build_report("Informe", 4, "Primera marca. Segunda marca.", &[]);
        let comments = [OfficeReportComment {
            quote: "marca".into(),
            occurrence: 1,
            note: "Conservar la segunda referencia".into(),
            stale: false,
        }];
        let bytes = docx_bytes_with_comments(&report, &comments, &[]).unwrap();
        let document = stored_entry(&bytes, "word/document.xml");
        assert!(document.contains("Comentarios de revisión"));
        assert!(document.contains("Sobre el fragmento (aparición 2): «marca»"));
        assert!(document.contains("Comentario: Conservar la segunda referencia"));
    }

    #[test]
    fn refuses_stale_or_missing_comment_anchors_before_writing() {
        let valid = OfficeReportComment {
            quote: "aa".into(),
            occurrence: 1,
            note: "Nota".into(),
            stale: false,
        };
        assert!(validate_review_comments("aaa", &[valid]).is_ok());

        let stale = OfficeReportComment {
            quote: "ausente".into(),
            occurrence: 0,
            note: "Nota".into(),
            stale: true,
        };
        assert!(validate_review_comments("texto", &[stale]).is_err());

        let hidden = OfficeReportComment {
            quote: "oculto".into(),
            occurrence: 0,
            note: "No debe exportarse".into(),
            stale: false,
        };
        assert!(validate_review_comments("visible <!-- oculto -->", &[hidden]).is_err());
    }

    #[test]
    fn slug_translitera_tildes_para_nombres_de_exportacion() {
        assert_eq!(slug("Datos de campaña"), "datos-de-campana");
        assert_eq!(slug("Educación física"), "educacion-fisica");
    }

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
                ReportBlock::Paragraph(text) | ReportBlock::ListItem { text, .. } => {
                    Some(text.as_str())
                }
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
        assert_eq!(entries.len(), 6);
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
    fn docx_preserves_inline_markdown_and_uses_ooxml_numbering_for_lists() {
        let report = build_report(
            "Informe",
            1,
            "## Formato\nTexto **fuerte**, *énfasis*, \x60código\x60 y [enlace](https://ejemplo.test/ayuda).\n\n- Primer elemento\n- Segundo elemento\n1. Paso numerado",
            &["https://ejemplo.test"],
        );
        let bytes = docx_bytes(&report).unwrap();
        let mut at = 0usize;
        let mut entries = Vec::new();
        while bytes
            .get(at..at + 4)
            .is_some_and(|sig| sig == b"PK\x03\x04")
        {
            let size = u32::from_le_bytes(bytes[at + 18..at + 22].try_into().unwrap()) as usize;
            let name_len = u16::from_le_bytes(bytes[at + 26..at + 28].try_into().unwrap()) as usize;
            let start = at + 30 + name_len;
            let end = start + size;
            entries.push((
                String::from_utf8(bytes[at + 30..start].to_vec()).unwrap(),
                String::from_utf8(bytes[start..end].to_vec()).unwrap(),
            ));
            at = end;
        }
        let document = &entries
            .iter()
            .find(|(name, _)| name == "word/document.xml")
            .unwrap()
            .1;
        assert!(document.contains("<w:b/>"));
        assert!(document.contains("<w:i/>"));
        assert!(document.contains("Consolas"));
        assert!(
            !document.contains('*'),
            "quedaron asteriscos de Markdown en el OOXML"
        );
        assert!(document.contains("w:numPr"));
        assert_eq!(document.matches("<w:numPr>").count(), 3);
        let numbering = &entries
            .iter()
            .find(|(name, _)| name == "word/numbering.xml")
            .unwrap()
            .1;
        assert!(numbering.contains("<w:numFmt w:val=\"bullet\"/>"));
        assert!(numbering.contains("<w:numFmt w:val=\"decimal\"/>"));
        let rels = &entries
            .iter()
            .find(|(name, _)| name == "word/_rels/document.xml.rels")
            .unwrap()
            .1;
        assert!(rels.contains("Target=\"https://ejemplo.test/ayuda\""));
        assert!(document.contains("<w:hyperlink r:id=\"rId3\">"));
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
