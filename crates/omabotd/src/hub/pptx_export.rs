//! Empaquetado y guardado versionado de presentaciones PPTX.

use omabot_proto::{BotId, ErrorCode, LibraryFileRef, PptxPresentation, PptxSlideKind, Reply};

use super::pptx::{self, Presentation, ResultValue, SlideKind};
use super::{Failure, Hub, bad};

const MAX_PPTX_BYTES: usize = 16 * 1024 * 1024;

impl Hub {
    pub(super) fn export_pptx(
        &self,
        bot_id: BotId,
        presentation: PptxPresentation,
        order: &[PptxSlideKind],
    ) -> Result<Reply, Failure> {
        self.active_bot(bot_id)?;
        if presentation.title.trim().is_empty()
            || presentation.title.len() > 200
            || presentation.title.chars().any(char::is_control)
        {
            return Err(bad("el título de la presentación no es válido"));
        }
        let payload_size = presentation.title.len()
            + presentation.objective.len()
            + presentation.explanation.len()
            + presentation.decision.len()
            + presentation
                .proposals
                .iter()
                .map(String::len)
                .sum::<usize>()
            + presentation
                .assumptions
                .iter()
                .map(String::len)
                .sum::<usize>()
            + presentation
                .results
                .iter()
                .map(|result| {
                    result.label.len()
                        + result.value.as_deref().unwrap_or_default().len()
                        + result.unit.as_deref().unwrap_or_default().len()
                        + result.source.len()
                        + result.period.len()
                })
                .sum::<usize>();
        if payload_size > MAX_PPTX_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "la presentación supera el tamaño permitido".into(),
            ));
        }

        let presentation = Presentation {
            title: presentation.title,
            objective: presentation.objective,
            results: presentation
                .results
                .into_iter()
                .map(|result| ResultValue {
                    label: result.label,
                    value: result.value,
                    unit: result.unit,
                    source: result.source,
                    period: result.period,
                })
                .collect(),
            explanation: presentation.explanation,
            proposals: presentation.proposals,
            decision: presentation.decision,
            assumptions: presentation.assumptions,
        };
        let order = if order.is_empty() {
            SlideKind::DEFAULT_ORDER.to_vec()
        } else {
            order
                .iter()
                .map(|kind| match kind {
                    PptxSlideKind::Objective => SlideKind::Objective,
                    PptxSlideKind::Results => SlideKind::Results,
                    PptxSlideKind::Explanation => SlideKind::Explanation,
                    PptxSlideKind::Proposals => SlideKind::Proposals,
                    PptxSlideKind::Decision => SlideKind::Decision,
                })
                .collect()
        };
        let parts = pptx::build_parts(&presentation, &order).map_err(bad)?;
        let entries: Vec<_> = parts
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let bytes = super::office_export::stored_zip(&entries, "PPTX").map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo empaquetar la presentación PPTX".into(),
            )
        })?;
        if bytes.len() > MAX_PPTX_BYTES {
            return Err((
                ErrorCode::MessageTooLarge,
                "la presentación supera el tamaño permitido".into(),
            ));
        }
        let stem = format!("{}-presentacion", pptx_slug(&presentation.title));
        let name = super::office_export::save_version(
            &self.identity.bot_dir(bot_id),
            &stem,
            "pptx",
            &bytes,
        )
        .map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo guardar la nueva versión PPTX".into(),
            )
        })?;
        Ok(Reply::PptxSaved {
            file: LibraryFileRef::Workspace { path: name.clone() },
            name,
            size: bytes.len() as u64,
        })
    }
}

fn pptx_slug(title: &str) -> String {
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
        "presentacion".into()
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

#[cfg(test)]
mod tests {
    use super::super::{office_export, pptx};
    use super::pptx_slug;

    #[test]
    fn translitera_tildes_en_el_nombre_pptx() {
        assert_eq!(pptx_slug("Datos de campaña"), "datos-de-campana");
        assert_eq!(pptx_slug("Educación física"), "educacion-fisica");
    }

    #[test]
    fn pptx_generado_incluye_cifra_unidad_y_fuente_en_las_notas() {
        let presentation = pptx::Presentation {
            title: "Campaña de prueba".into(),
            objective: "Evaluar resultados".into(),
            results: vec![pptx::ResultValue {
                label: "Ingresos".into(),
                value: Some("240".into()),
                unit: Some("€".into()),
                source: "informe-campana.csv, fila 4".into(),
                period: "1–7 de diciembre".into(),
            }],
            explanation: "Resultados del periodo".into(),
            proposals: vec!["Mantener la campaña".into()],
            decision: "Aprobar continuidad".into(),
            assumptions: vec!["Los ingresos se atribuyen a esta campaña".into()],
        };
        let parts = pptx::build_parts(&presentation, &pptx::SlideKind::DEFAULT_ORDER).unwrap();
        let entries: Vec<_> = parts
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let archive = office_export::stored_zip(&entries, "PPTX").unwrap();
        let notes = stored_zip_entry(&archive, "ppt/notesSlides/notesSlide2.xml");
        let notes = String::from_utf8(notes).unwrap();

        assert!(notes.contains("Ingresos: 240 €"));
        assert!(notes.contains("fuente: informe-campana.csv, fila 4"));
        assert!(notes.contains("periodo: 1–7 de diciembre"));
        assert!(notes.contains("Los ingresos se atribuyen a esta campaña"));
    }

    fn stored_zip_entry(bytes: &[u8], wanted: &str) -> Vec<u8> {
        let mut offset = 0;
        while bytes.get(offset..offset + 4) == Some(b"PK\x03\x04") {
            let name_len =
                u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
            let size =
                u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
            let name_start = offset + 30;
            let data_start = name_start + name_len + extra_len;
            if &bytes[name_start..name_start + name_len] == wanted.as_bytes() {
                return bytes[data_start..data_start + size].to_vec();
            }
            offset = data_start + size;
        }
        panic!("falta la parte {wanted}")
    }
}
