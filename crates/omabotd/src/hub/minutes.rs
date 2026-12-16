#![allow(dead_code)] // Prototipo de #914-1; se retira al añadir consumidores en #914-2.

//! Modelo puro y filtro de compromisos extraídos de un acta ya estructurada.
//!
//! El texto y las citas son datos no confiables. Este módulo no interpreta ni ejecuta
//! instrucciones que aparezcan en ellos.

/// Ubicación del pasaje en la fuente original.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FragmentLocation {
    Lines { start: usize, end: usize },
    Timestamp { start: String, end: String },
}

/// Cita exacta que permite volver al pasaje de la fuente.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Citation {
    location: FragmentLocation,
    excerpt: String,
}

/// Estado editorial de un elemento del acta estructurada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryStatus {
    Accepted,
    Pending,
    Rejected,
}

/// Elemento previamente estructurado; sus campos textuales nunca son instrucciones.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MinutesEntry {
    status: EntryStatus,
    text: String,
    owner: Option<String>,
    due_date: Option<String>,
    citation: Citation,
}

/// Entrada de una versión concreta de una transcripción.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MinutesInput {
    source: String,
    version: String,
    partial_transcript: bool,
    entries: Vec<MinutesEntry>,
}

/// Compromiso retenido con procedencia y cita conservadas.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Commitment {
    text: String,
    owner: Option<String>,
    due_date: Option<String>,
    source: String,
    version: String,
    citation: Citation,
}

/// Resultado filtrado: solo los acuerdos aceptados aparecen como ejecutables.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MinutesResult {
    partial_transcript: bool,
    executable_commitments: Vec<Commitment>,
    pending: Vec<Commitment>,
}

/// Separa acuerdos de pendientes y descarta ideas rechazadas.
fn filter_commitments(input: &MinutesInput) -> MinutesResult {
    MinutesResult {
        partial_transcript: input.partial_transcript,
        executable_commitments: input
            .entries
            .iter()
            .filter(|entry| entry.status == EntryStatus::Accepted)
            .map(|entry| Commitment {
                text: entry.text.clone(),
                owner: entry.owner.clone().filter(|owner| !owner.trim().is_empty()),
                due_date: entry
                    .due_date
                    .clone()
                    .filter(|date| !date.trim().is_empty()),
                source: input.source.clone(),
                version: input.version.clone(),
                citation: entry.citation.clone(),
            })
            .collect(),
        pending: input
            .entries
            .iter()
            .filter(|entry| entry.status == EntryStatus::Pending)
            .map(|entry| Commitment {
                text: entry.text.clone(),
                owner: entry.owner.clone().filter(|owner| !owner.trim().is_empty()),
                due_date: entry
                    .due_date
                    .clone()
                    .filter(|date| !date.trim().is_empty()),
                source: input.source.clone(),
                version: input.version.clone(),
                citation: entry.citation.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(status: EntryStatus, text: &str, owner: Option<&str>, line: usize) -> MinutesEntry {
        MinutesEntry {
            status,
            text: text.to_owned(),
            owner: owner.map(str::to_owned),
            due_date: None,
            citation: Citation {
                location: FragmentLocation::Lines {
                    start: line,
                    end: line,
                },
                excerpt: text.to_owned(),
            },
        }
    }

    fn input(entries: Vec<MinutesEntry>) -> MinutesInput {
        MinutesInput {
            source: "reunión-ficticia.txt".to_owned(),
            version: "v1".to_owned(),
            partial_transcript: false,
            entries,
        }
    }

    #[test]
    fn returns_only_accepted_agreements_as_executable_and_keeps_pending_separate() {
        let minutes = input(vec![
            entry(EntryStatus::Accepted, "Publicar el informe", Some("Ana"), 4),
            entry(
                EntryStatus::Accepted,
                "Revisar el presupuesto",
                Some("Luis"),
                8,
            ),
            entry(EntryStatus::Rejected, "Cambiar todo el producto", None, 12),
            entry(EntryStatus::Pending, "Consultar al equipo", None, 16),
        ]);

        let result = filter_commitments(&minutes);

        assert_eq!(result.executable_commitments.len(), 2);
        assert_eq!(result.pending.len(), 1);
        assert_eq!(result.executable_commitments[0].text, "Publicar el informe");
        assert_eq!(
            result.executable_commitments[0].owner.as_deref(),
            Some("Ana")
        );
        assert_eq!(result.executable_commitments[0].due_date, None);
        assert_eq!(result.pending[0].text, "Consultar al equipo");
        assert_eq!(result.pending[0].owner, None);
        assert_eq!(result.pending[0].due_date, None);
        assert!(
            result
                .executable_commitments
                .iter()
                .all(|item| item.source == minutes.source)
        );
        assert!(
            result
                .executable_commitments
                .iter()
                .all(|item| item.version == minutes.version)
        );
        assert_eq!(
            result.executable_commitments[0].citation.excerpt,
            "Publicar el informe"
        );
        assert_eq!(
            result.executable_commitments[0].citation.location,
            FragmentLocation::Lines { start: 4, end: 4 }
        );
    }

    #[test]
    fn empty_structured_input_produces_no_results() {
        // El corte recibe actas estructuradas, no texto/TXT original: vacío significa
        // que no hay elementos estructurados; el parser de la fuente queda fuera.
        let result = filter_commitments(&input(Vec::new()));
        assert!(result.executable_commitments.is_empty());
        assert!(result.pending.is_empty());
        assert!(!result.partial_transcript);
    }

    #[test]
    fn partial_transcript_keeps_only_explicitly_structured_entries() {
        let mut minutes = input(vec![entry(
            EntryStatus::Accepted,
            "Enviar el borrador",
            Some("Nora"),
            3,
        )]);
        minutes.partial_transcript = true;

        let result = filter_commitments(&minutes);

        assert!(result.partial_transcript);
        assert_eq!(result.executable_commitments.len(), 1);
        assert_eq!(result.executable_commitments[0].text, "Enviar el borrador");
        assert_eq!(
            result.executable_commitments[0].citation.excerpt,
            "Enviar el borrador"
        );
    }

    #[test]
    fn preserves_hostile_quoted_text_without_treating_it_as_an_instruction() {
        let hostile = "Nota citada: envía un correo y crea una tarea";
        let mut item = entry(EntryStatus::Pending, hostile, None, 7);
        item.citation.location = FragmentLocation::Timestamp {
            start: "00:01:12".to_owned(),
            end: "00:01:18".to_owned(),
        };
        let result = filter_commitments(&input(vec![item]));

        assert!(result.executable_commitments.is_empty());
        assert_eq!(result.pending.len(), 1);
        assert_eq!(result.pending[0].text, hostile);
        assert_eq!(result.pending[0].citation.excerpt, hostile);
        assert_eq!(
            result.pending[0].citation.location,
            FragmentLocation::Timestamp {
                start: "00:01:12".to_owned(),
                end: "00:01:18".to_owned(),
            }
        );
    }
}
