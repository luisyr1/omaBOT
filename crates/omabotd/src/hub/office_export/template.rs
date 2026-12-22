//! Plantilla local reutilizable de informe, aplicada igual a DOCX y PDF.
//!
//! La plantilla solo ordena y completa el modelo [`Report`] que ya comparten ambos
//! exportadores: no renderiza nada por su cuenta, así que DOCX y PDF salen de la misma
//! instantánea. Es texto local validado: sin URL, rutas, correos ni marcado.
//!
//! La petición `export_office_report_template` del protocolo entra por
//! [`Hub::export_office_report_template`]: solo la pide un cliente, sin red ni envío.

use std::path::Path;

use omabot_proto::{BotId, ErrorCode, LibraryFileRef, OfficeReportTemplate, Reply};

use super::{
    MAX_DOCX_BYTES, MAX_PDF_BYTES, Report, ReportBlock, ReportSection, Warning, bad, clean_text,
    docx_bytes_with_comments, pdf_bytes, report_stem, save_docx_version, save_version,
    validate_report_input,
};
use crate::hub::{Failure, Hub};

const MAX_TEMPLATE_SECTIONS: usize = 32;
const MAX_TEMPLATE_COLUMNS: usize = 16;
const MAX_TEMPLATE_TEXT: usize = 200;

/// Estructura de partida de un informe: secciones en orden, una tabla y un pie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportTemplate {
    pub sections: Vec<String>,
    pub table: Option<TemplateTable>,
    pub footer: String,
}

/// Tabla que la plantilla garantiza dentro de una de sus secciones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TemplateTable {
    pub section: usize,
    pub headers: Vec<String>,
}

/// Rutas de las versiones nuevas guardadas desde una sola instantánea.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TemplatedExport {
    pub docx: String,
    pub pdf: Option<String>,
    pub sources_changed: bool,
    pub warnings: Vec<String>,
}

impl From<OfficeReportTemplate> for ReportTemplate {
    fn from(template: OfficeReportTemplate) -> Self {
        Self {
            sections: template.sections,
            table: template.table.map(|table| TemplateTable {
                // Un índice que no cabe queda fuera de rango y lo rechaza `validate`.
                section: usize::try_from(table.section).unwrap_or(usize::MAX),
                headers: table.headers,
            }),
            footer: template.footer,
        }
    }
}

impl Hub {
    /// Aplica una plantilla local y guarda el par DOCX y PDF en la Biblioteca del bot.
    pub(in crate::hub) fn export_office_report_template(
        &self,
        bot_id: BotId,
        title: &str,
        revision: u32,
        markdown: &str,
        allowed_origins: &[String],
        template: OfficeReportTemplate,
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        let export = export_with_template(
            &self.identity.bot_dir(bot_id),
            &template.into(),
            title,
            revision,
            markdown,
            allowed_origins,
        )?;
        let mut warnings = export.warnings;
        warnings.push(
            "Los documentos no incrustan fuentes: el DOCX usa las del editor y el PDF la estándar Helvetica."
                .into(),
        );
        if export.sources_changed {
            warnings
                .push("Las fuentes citadas cambiaron respecto a la versión DOCX anterior.".into());
        }
        Ok(Reply::OfficeReportTemplateSaved {
            docx: LibraryFileRef::Workspace { path: export.docx },
            pdf: export.pdf.map(|path| LibraryFileRef::Workspace { path }),
            warnings,
        })
    }
}

impl ReportTemplate {
    /// Comprueba la plantilla antes de generar o guardar nada.
    pub(crate) fn validate(&self) -> Result<(), Failure> {
        if self.sections.is_empty() || self.sections.len() > MAX_TEMPLATE_SECTIONS {
            return Err(bad("la plantilla debe tener entre 1 y 32 secciones"));
        }
        for (index, heading) in self.sections.iter().enumerate() {
            if !plain_text(heading) {
                return Err(bad("una sección de la plantilla no es texto local válido"));
            }
            if self.sections[..index].contains(heading) {
                return Err(bad("la plantilla repite una sección"));
            }
        }
        if let Some(table) = &self.table {
            if table.section >= self.sections.len() {
                return Err(bad(
                    "la tabla de la plantilla apunta a una sección inexistente",
                ));
            }
            if table.headers.is_empty() || table.headers.len() > MAX_TEMPLATE_COLUMNS {
                return Err(bad(
                    "la tabla de la plantilla debe tener entre 1 y 16 columnas",
                ));
            }
            if !table.headers.iter().all(|header| plain_text(header)) {
                return Err(bad("una columna de la plantilla no es texto local válido"));
            }
        }
        if !plain_text(&self.footer) {
            return Err(bad("el pie de la plantilla no es texto local válido"));
        }
        Ok(())
    }

    /// Markdown inicial con la estructura de la plantilla para empezar un informe.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn skeleton_markdown(&self) -> String {
        let mut markdown = String::new();
        for (index, heading) in self.sections.iter().enumerate() {
            markdown.push_str("## ");
            markdown.push_str(heading);
            markdown.push_str("\n\n");
            if let Some(table) = self.table.as_ref().filter(|table| table.section == index) {
                markdown.push_str("| ");
                markdown.push_str(&table.headers.join(" | "));
                markdown.push_str(" |\n|");
                markdown.push_str(&" --- |".repeat(table.headers.len()));
                markdown.push_str("\n\n");
            }
        }
        markdown.push_str("<footer>");
        markdown.push_str(&self.footer);
        markdown.push_str("</footer>\n");
        markdown
    }

    /// Ordena las secciones según la plantilla y completa lo que falte sin perder contenido.
    ///
    /// El contenido previo a la primera sección va delante; las secciones que la plantilla
    /// no nombra siguen detrás en su orden original. Título, revisión, referencias y avisos
    /// no cambian.
    pub(crate) fn apply(&self, report: Report) -> Report {
        let Report {
            title,
            revision,
            sections,
            footer,
            references,
            warnings,
        } = report;
        let mut remaining: Vec<Option<ReportSection>> = sections.into_iter().map(Some).collect();
        let mut ordered = Vec::new();
        if let Some(preamble) = remaining
            .iter_mut()
            .find(|section| section.as_ref().is_some_and(|s| s.heading.is_empty()))
            .and_then(Option::take)
        {
            ordered.push(preamble);
        }
        for (index, heading) in self.sections.iter().enumerate() {
            let mut section = remaining
                .iter_mut()
                .find(|section| section.as_ref().is_some_and(|s| &s.heading == heading))
                .and_then(Option::take)
                .unwrap_or_else(|| ReportSection {
                    heading: heading.clone(),
                    blocks: Vec::new(),
                });
            if let Some(table) = self.table.as_ref().filter(|table| table.section == index)
                && !section
                    .blocks
                    .iter()
                    .any(|block| matches!(block, ReportBlock::Table { .. }))
            {
                section.blocks.push(ReportBlock::Table {
                    headers: table.headers.clone(),
                    rows: Vec::new(),
                });
            }
            ordered.push(section);
        }
        ordered.extend(remaining.into_iter().flatten());
        Report {
            title,
            revision,
            sections: ordered,
            footer: footer
                .filter(|footer| !footer.is_empty())
                .or_else(|| Some(self.footer.clone())),
            references,
            warnings,
        }
    }
}

/// Texto corto que el saneado deja intacto: sin URL, rutas, citas, correos ni marcado.
fn plain_text(text: &str) -> bool {
    if text.trim().is_empty()
        || text.trim() != text
        || text.len() > MAX_TEMPLATE_TEXT
        || text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '|' | '<' | '>' | '[' | ']' | '@' | '#'))
    {
        return false;
    }
    let mut references = Vec::new();
    let mut warnings = Vec::new();
    clean_text(text, &[], &[], &mut references, &mut warnings) == text
        && references.is_empty()
        && warnings.is_empty()
}

/// Exporta la misma instantánea a DOCX y PDF con la plantilla y guarda versiones nuevas.
///
/// Valida y genera ambos ficheros antes de escribir. Un fallo de PDF conserva el DOCX
/// y deja un resultado explícito; nunca publica un PDF parcial ni toca versiones previas.
pub(crate) fn export_with_template(
    dir: &Path,
    template: &ReportTemplate,
    title: &str,
    revision: u32,
    markdown: &str,
    allowed_origins: &[String],
) -> Result<TemplatedExport, Failure> {
    export_with_pdf_converter(
        dir,
        template,
        title,
        revision,
        markdown,
        allowed_origins,
        pdf_bytes,
    )
}

/// Igual que [`export_with_template`], con generación PDF inyectable para probar
/// que un conversor ausente o fallido conserva el DOCX.
fn export_with_pdf_converter(
    dir: &Path,
    template: &ReportTemplate,
    title: &str,
    revision: u32,
    markdown: &str,
    allowed_origins: &[String],
    convert_pdf: impl FnOnce(&Report) -> std::io::Result<Vec<u8>>,
) -> Result<TemplatedExport, Failure> {
    validate_report_input(title, revision, markdown, allowed_origins)?;
    template.validate()?;
    let origins: Vec<_> = allowed_origins.iter().map(String::as_str).collect();
    let report = template.apply(super::build_report(title, revision, markdown, &origins));
    let internal = |message: &str| (ErrorCode::Internal, message.to_owned());
    let docx = docx_bytes_with_comments(&report, &[], &origins)
        .map_err(|_| internal("no se pudo generar el documento DOCX"))?;
    if docx.len() > MAX_DOCX_BYTES {
        return Err((
            ErrorCode::MessageTooLarge,
            "el informe con plantilla supera el tamaño permitido".into(),
        ));
    }
    let (docx_name, sources_changed) = save_docx_version(dir, &report, &docx)
        .map_err(|_| internal("no se pudo guardar la nueva versión DOCX"))?;
    let pdf_name = convert_pdf(&report).ok().and_then(|pdf| {
        (pdf.len() <= MAX_PDF_BYTES)
            .then(|| save_version(dir, &report_stem(&report), "pdf", &pdf).ok())
            .flatten()
    });
    let mut warnings: Vec<String> = report
        .warnings
        .iter()
        .copied()
        .map(Warning::message)
        .collect();
    if pdf_name.is_none() {
        warnings.push("No se generó el PDF; el DOCX está disponible en la Biblioteca.".into());
    }
    Ok(TemplatedExport {
        docx: docx_name,
        pdf: pdf_name,
        sources_changed,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::stored_entry;
    use super::*;

    fn template() -> ReportTemplate {
        ReportTemplate {
            sections: vec!["Resumen".into(), "Datos".into(), "Conclusiones".into()],
            table: Some(TemplateTable {
                section: 1,
                headers: vec!["Concepto".into(), "Valor".into()],
            }),
            footer: "Documento interno de prueba.".into(),
        }
    }

    const SOURCE: &str = "Contexto previo.\n\n## Conclusiones\nCierre citado [^2].\n\n## Datos\n| Concepto | Valor |\n|---|---|\n| Ventas ficticias | 42 [^1] |\n\n## Anexo\n- Nota extra\n\n[^1]: https://ejemplo.test/ventas\n[^2]: https://ejemplo.test/cierre\n[^3]: https://otro.test/no";

    fn pdf_text(bytes: &[u8]) -> String {
        printpdf::PdfDocument::parse(
            bytes,
            &printpdf::PdfParseOptions::default(),
            &mut Vec::new(),
        )
        .unwrap()
        .extract_text()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn dir_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn applies_template_order_table_and_footer_without_losing_content() {
        let source = super::super::build_report("Informe", 4, SOURCE, &["https://ejemplo.test"]);
        let applied = template().apply(source.clone());
        let headings: Vec<_> = applied
            .sections
            .iter()
            .map(|section| section.heading.as_str())
            .collect();
        assert_eq!(headings, ["", "Resumen", "Datos", "Conclusiones", "Anexo"]);
        assert_eq!(
            applied.footer.as_deref(),
            Some("Documento interno de prueba.")
        );
        assert_eq!(applied.references, source.references);
        assert_eq!(applied.title, "Informe — revisión 4");
        for section in &source.sections {
            assert!(applied.sections.contains(section), "se perdió {section:?}");
        }
        let datos = &applied.sections[2];
        assert_eq!(
            datos
                .blocks
                .iter()
                .filter(|block| matches!(block, ReportBlock::Table { .. }))
                .count(),
            1,
            "no debe duplicar la tabla existente"
        );

        let own_footer =
            super::super::build_report("Informe", 1, "<footer>Pie propio.</footer>", &[]);
        assert_eq!(
            template().apply(own_footer).footer.as_deref(),
            Some("Pie propio.")
        );
    }

    #[test]
    fn skeleton_starts_a_report_with_the_same_structure() {
        let template = template();
        let skeleton = template.skeleton_markdown();
        let from_skeleton = super::super::build_report("Informe", 1, &skeleton, &[]);
        assert_eq!(from_skeleton.warnings, []);
        assert_eq!(
            template.apply(from_skeleton.clone()),
            template.apply(super::super::build_report("Informe", 1, "", &[]))
        );
        assert_eq!(from_skeleton, template.apply(from_skeleton.clone()));
    }

    #[test]
    fn docx_and_pdf_share_template_content_citations_and_revision() {
        let temp = tempfile::tempdir().unwrap();
        let origins = vec!["https://ejemplo.test".to_owned()];
        let export = export_with_template(
            temp.path(),
            &template(),
            "Informe de Café",
            4,
            SOURCE,
            &origins,
        )
        .unwrap();
        assert_eq!(export.docx, "informe-de-cafe-revision-4.docx");
        assert_eq!(
            export.pdf.as_deref(),
            Some("informe-de-cafe-revision-4.pdf")
        );

        let docx = std::fs::read(temp.path().join(&export.docx)).unwrap();
        let document = stored_entry(&docx, "word/document.xml");
        let rels = stored_entry(&docx, "word/_rels/document.xml.rels");
        let pdf = pdf_text(&std::fs::read(temp.path().join(export.pdf.as_ref().unwrap())).unwrap());

        let expected = [
            "Informe de Café — revisión 4",
            "Contexto previo.",
            "Resumen",
            "Datos",
            "Concepto",
            "Ventas ficticias",
            "Conclusiones",
            "Cierre citado [2]",
            "Anexo",
            "Nota extra",
            "Documento interno de prueba.",
            "Referencias",
        ];
        let mut docx_at = 0;
        let mut pdf_at = 0;
        for text in expected {
            let found = document[docx_at..]
                .find(text)
                .unwrap_or_else(|| panic!("falta «{text}» o está fuera de orden en DOCX"));
            docx_at += found + text.len();
            let found = pdf[pdf_at..]
                .find(text)
                .unwrap_or_else(|| panic!("falta «{text}» o está fuera de orden en PDF: {pdf}"));
            pdf_at += found + text.len();
        }
        for url in ["https://ejemplo.test/ventas", "https://ejemplo.test/cierre"] {
            assert!(rels.contains(url), "falta la cita {url} en DOCX");
            assert!(pdf.contains(url), "falta la cita {url} en PDF");
        }
        assert!(pdf.contains("[1] https://ejemplo.test/ventas"));
        assert!(pdf.contains("[2] https://ejemplo.test/cierre"));
        for text in [document, rels, pdf.as_str()] {
            assert!(!text.contains("otro.test"), "se coló una cita no permitida");
        }
    }

    #[test]
    fn regenerating_saves_new_versions_and_keeps_originals_and_source() {
        let temp = tempfile::tempdir().unwrap();
        let source_path = temp.path().join("fuente.md");
        std::fs::write(&source_path, SOURCE).unwrap();
        let origins = vec!["https://ejemplo.test".to_owned()];
        let first =
            export_with_template(temp.path(), &template(), "Informe", 2, SOURCE, &origins).unwrap();
        let first_docx = std::fs::read(temp.path().join(&first.docx)).unwrap();
        let first_pdf = std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap();

        let second =
            export_with_template(temp.path(), &template(), "Informe", 2, SOURCE, &[]).unwrap();
        assert_eq!(second.docx, "informe-revision-2-v2.docx");
        assert_eq!(second.pdf.as_deref(), Some("informe-revision-2-v2.pdf"));
        assert!(second.sources_changed, "las citas permitidas cambiaron");
        assert_eq!(
            std::fs::read(temp.path().join(&first.docx)).unwrap(),
            first_docx
        );
        assert_eq!(
            std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap(),
            first_pdf
        );
        assert_eq!(std::fs::read_to_string(&source_path).unwrap(), SOURCE);
        assert_eq!(dir_names(temp.path()).len(), 5);
    }

    #[test]
    fn invalid_template_fails_before_writing_and_keeps_the_source() {
        let temp = tempfile::tempdir().unwrap();
        let source_path = temp.path().join("fuente.md");
        std::fs::write(&source_path, SOURCE).unwrap();
        let invalid: Vec<ReportTemplate> = vec![
            ReportTemplate {
                sections: Vec::new(),
                ..template()
            },
            ReportTemplate {
                sections: vec!["Resumen".into(), "Resumen".into()],
                table: None,
                ..template()
            },
            ReportTemplate {
                sections: vec!["Ver https://remoto.test/logo.png".into()],
                table: None,
                ..template()
            },
            ReportTemplate {
                footer: "Contacto: persona@ejemplo.test".into(),
                ..template()
            },
            ReportTemplate {
                footer: "Copia en /home/usuario/informes".into(),
                ..template()
            },
            ReportTemplate {
                footer: "<b>pie</b>".into(),
                ..template()
            },
            ReportTemplate {
                table: Some(TemplateTable {
                    section: 9,
                    headers: vec!["A".into()],
                }),
                ..template()
            },
            ReportTemplate {
                table: Some(TemplateTable {
                    section: 0,
                    headers: Vec::new(),
                }),
                ..template()
            },
            ReportTemplate {
                footer: "   ".into(),
                ..template()
            },
        ];
        for bad_template in &invalid {
            let error = export_with_template(
                temp.path(),
                bad_template,
                "Informe",
                1,
                SOURCE,
                &["https://ejemplo.test".to_owned()],
            )
            .unwrap_err();
            assert_eq!(error.0, ErrorCode::BadRequest, "{bad_template:?}");
            assert_eq!(dir_names(temp.path()), ["fuente.md"], "{bad_template:?}");
        }
        assert_eq!(std::fs::read_to_string(&source_path).unwrap(), SOURCE);
    }

    #[test]
    fn failed_save_leaves_no_partial_output() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("no-existe");
        assert!(export_with_template(&missing, &template(), "Informe", 1, SOURCE, &[]).is_err());
        assert!(!missing.exists());
        assert!(dir_names(temp.path()).is_empty());
    }

    #[test]
    fn fake_pdf_converter_saves_docx_and_pdf_without_touching_previous_versions() {
        let temp = tempfile::tempdir().unwrap();
        let origins = vec!["https://ejemplo.test".to_owned()];
        let first =
            export_with_template(temp.path(), &template(), "Informe", 3, SOURCE, &origins).unwrap();
        let first_docx = std::fs::read(temp.path().join(&first.docx)).unwrap();
        let first_pdf = std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap();

        let mut fake_pdf = Vec::new();
        let mut converter_saw_template = false;
        let second = export_with_pdf_converter(
            temp.path(),
            &template(),
            "Informe",
            3,
            SOURCE,
            &origins,
            |report| {
                converter_saw_template = report
                    .sections
                    .iter()
                    .any(|section| section.heading == "Resumen");
                fake_pdf = super::super::pdf_bytes(report).unwrap();
                Ok(fake_pdf.clone())
            },
        )
        .unwrap();

        assert!(converter_saw_template);
        assert_eq!(second.docx, "informe-revision-3-v2.docx");
        assert_eq!(second.pdf.as_deref(), Some("informe-revision-3-v2.pdf"));
        assert_eq!(
            std::fs::read(temp.path().join(&second.docx)).unwrap()[..2],
            [b'P', b'K']
        );
        assert_eq!(
            std::fs::read(temp.path().join(second.pdf.as_ref().unwrap())).unwrap(),
            fake_pdf
        );
        assert!(fake_pdf.starts_with(b"%PDF-"));
        assert!(pdf_text(&fake_pdf).contains("Informe — revisión 3"));
        assert_eq!(
            std::fs::read(temp.path().join(&first.docx)).unwrap(),
            first_docx
        );
        assert_eq!(
            std::fs::read(temp.path().join(first.pdf.unwrap())).unwrap(),
            first_pdf
        );
    }

    #[test]
    fn missing_pdf_converter_keeps_docx_and_previous_versions() {
        let temp = tempfile::tempdir().unwrap();
        let origins = vec!["https://ejemplo.test".to_owned()];
        let first =
            export_with_template(temp.path(), &template(), "Informe", 3, SOURCE, &origins).unwrap();
        let first_docx = std::fs::read(temp.path().join(&first.docx)).unwrap();
        let first_pdf = std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap();

        let result = export_with_pdf_converter(
            temp.path(),
            &template(),
            "Informe",
            3,
            SOURCE,
            &origins,
            |_| {
                let error = std::io::Error::from(std::io::ErrorKind::NotFound);
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
                Err(error)
            },
        )
        .unwrap();

        assert_eq!(result.docx, "informe-revision-3-v2.docx");
        assert_eq!(result.pdf, None);
        assert!(
            result
                .warnings
                .iter()
                .any(|warning| warning.contains("No se generó el PDF"))
        );
        assert!(temp.path().join(&result.docx).is_file());
        assert!(!temp.path().join("informe-revision-3-v2.pdf").exists());
        assert_eq!(
            std::fs::read(temp.path().join(first.docx)).unwrap(),
            first_docx
        );
        assert_eq!(
            std::fs::read(temp.path().join(first.pdf.unwrap())).unwrap(),
            first_pdf
        );
    }

    #[test]
    fn failed_pdf_conversion_keeps_docx_previous_versions_and_concurrent_pdf() {
        let temp = tempfile::tempdir().unwrap();
        let source_path = temp.path().join("fuente.md");
        std::fs::write(&source_path, SOURCE).unwrap();
        let origins = vec!["https://ejemplo.test".to_owned()];
        let first =
            export_with_template(temp.path(), &template(), "Informe", 3, SOURCE, &origins).unwrap();
        let first_docx = std::fs::read(temp.path().join(&first.docx)).unwrap();
        let first_pdf = std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap();
        let before = dir_names(temp.path());

        let mut docx_seen_by_converter = false;
        let mut partial_pdf = Vec::new();
        let concurrent_pdf = temp.path().join("informe-revision-3-v2.pdf");
        let result = export_with_pdf_converter(
            temp.path(),
            &template(),
            "Informe",
            3,
            SOURCE,
            &origins,
            |report| {
                // El DOCX ya existe; una salida válida concurrente debe sobrevivir.
                docx_seen_by_converter = temp.path().join("informe-revision-3-v2.docx").is_file();
                std::fs::write(&concurrent_pdf, b"PDF valido concurrente").unwrap();
                assert!(report.title.contains("Informe"));
                // El conversor alcanzó a producir datos, pero falla antes de devolverlos.
                // Como el PDF solo se publica después de recibir el resultado completo,
                // estos bytes parciales no deben aparecer como una versión exportada.
                partial_pdf.extend_from_slice(b"%PDF-1.7\ncontenido incompleto");
                Err(std::io::Error::other("fallo inyectado del PDF"))
            },
        )
        .unwrap();

        assert!(
            docx_seen_by_converter,
            "el conversor se invoca después de guardar el DOCX"
        );
        assert!(
            partial_pdf.starts_with(b"%PDF-"),
            "el fake produjo una salida parcial"
        );
        assert_eq!(result.docx, "informe-revision-3-v2.docx");
        assert_eq!(result.pdf, None);
        assert!(result.warnings.iter().any(|warning| {
            warning == "No se generó el PDF; el DOCX está disponible en la Biblioteca."
        }));
        let mut expected = before;
        expected.push("informe-revision-3-v2.docx".into());
        expected.push("informe-revision-3-v2.pdf".into());
        expected.sort();
        assert_eq!(
            dir_names(temp.path()),
            expected,
            "se borró un PDF concurrente válido o quedó un artefacto inesperado"
        );
        assert_eq!(
            std::fs::read(concurrent_pdf).unwrap(),
            b"PDF valido concurrente"
        );
        assert_eq!(
            std::fs::read(temp.path().join(&first.docx)).unwrap(),
            first_docx
        );
        assert_eq!(
            std::fs::read(temp.path().join(first.pdf.as_ref().unwrap())).unwrap(),
            first_pdf
        );
        assert_eq!(std::fs::read_to_string(&source_path).unwrap(), SOURCE);

        let retry =
            export_with_template(temp.path(), &template(), "Informe", 3, SOURCE, &origins).unwrap();
        assert_eq!(retry.docx, "informe-revision-3-v3.docx");
        assert_eq!(retry.pdf.as_deref(), Some("informe-revision-3-v3.pdf"));
    }
}
