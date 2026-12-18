//! Modelo puro y filtro de compromisos extraídos de un acta ya estructurada.
//!
//! El texto y las citas son datos no confiables. Este módulo no interpreta ni ejecuta
//! instrucciones que aparezcan en ellos.

use crate::hub::{Failure, Hub};
use omabot_proto::{BotId, Event};
use omabot_store::Result as StoreResult;
use omabot_store::{MinutesImportResult, MinutesTaskDraft, Store};

/// Ubicación del pasaje en la fuente original.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // El parser de ubicaciones se incorpora con el flujo de captura.
pub(crate) enum FragmentLocation {
    Lines { start: usize, end: usize },
    Timestamp { start: String, end: String },
}

/// Cita exacta que permite volver al pasaje de la fuente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Citation {
    pub(crate) location: FragmentLocation,
    pub(crate) excerpt: String,
}

/// Estado editorial de un elemento del acta estructurada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // La revisión puede marcar un acuerdo como rechazado.
pub(crate) enum EntryStatus {
    Accepted,
    Pending,
    Rejected,
}

/// Elemento previamente estructurado; sus campos textuales nunca son instrucciones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MinutesEntry {
    pub(crate) status: EntryStatus,
    pub(crate) text: String,
    pub(crate) owner: Option<String>,
    pub(crate) due_date: Option<String>,
    pub(crate) citation: Citation,
}

/// Entrada de una versión concreta de una transcripción.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MinutesInput {
    pub(crate) source: String,
    pub(crate) version: String,
    pub(crate) source_text: String,
    pub(crate) partial_transcript: bool,
    pub(crate) entries: Vec<MinutesEntry>,
}

/// Comprueba que cada cita por línea corresponde exactamente al texto fuente recibido.
/// Las entradas estructuradas por otras vías (p. ej. marcas temporales) no son válidas en esta
/// ruta de importación de texto.
pub(crate) fn citations_match_source(source_text: &str, input: &MinutesInput) -> bool {
    let lines = source_text.lines().collect::<Vec<_>>();
    input.entries.iter().all(|entry| {
        let FragmentLocation::Lines { start, end } = &entry.citation.location else {
            return false;
        };
        if *start == 0
            || end < start
            || *end > lines.len()
            || entry.citation.excerpt.trim().is_empty()
        {
            return false;
        }
        lines[start - 1..*end].join("\n") == entry.citation.excerpt
    })
}

/// Lee el formato de texto local que entiende este corte. Solo convierte líneas marcadas de
/// forma explícita; el resto queda como fuente para revisión y nunca se interpreta como orden.
/// Se aceptan `ACUERDO:` y `PENDIENTE:` al inicio de una línea, con cita a su número de línea.
#[cfg(test)]
pub(crate) fn parse_text_minutes(source: &str, text: &str) -> MinutesInput {
    let lines = text.lines().collect::<Vec<_>>();
    let entries = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let trimmed = line.trim();
            let (status, body) = if let Some(body) = trimmed.strip_prefix("ACUERDO:") {
                (EntryStatus::Accepted, body)
            } else {
                (EntryStatus::Pending, trimmed.strip_prefix("PENDIENTE:")?)
            };
            let body = body.trim();
            if body.is_empty() {
                return None;
            }
            Some(MinutesEntry {
                status,
                text: body.to_owned(),
                owner: None,
                due_date: None,
                citation: Citation {
                    location: FragmentLocation::Lines {
                        start: index + 1,
                        end: index + 1,
                    },
                    excerpt: (*line).to_owned(),
                },
            })
        })
        .collect();
    MinutesInput {
        source: source.to_owned(),
        version: format!("texto:{}", text.len()),
        source_text: text.to_owned(),
        partial_transcript: text.trim().is_empty()
            || lines.iter().any(|line| {
                let trimmed = line.trim();
                !trimmed.is_empty()
                    && !(trimmed.starts_with("ACUERDO:")
                        && !trimmed["ACUERDO:".len()..].trim().is_empty())
                    && !(trimmed.starts_with("PENDIENTE:")
                        && !trimmed["PENDIENTE:".len()..].trim().is_empty())
            }),
        entries,
    }
}

/// Compromiso retenido con procedencia y cita conservadas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Commitment {
    pub(crate) text: String,
    pub(crate) owner: Option<String>,
    pub(crate) due_date: Option<String>,
    pub(crate) source: String,
    pub(crate) version: String,
    pub(crate) citation: Citation,
}

/// Resultado filtrado: solo los acuerdos aceptados aparecen como ejecutables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MinutesResult {
    pub(crate) partial_transcript: bool,
    pub(crate) executable_commitments: Vec<Commitment>,
    pub(crate) pending: Vec<Commitment>,
}

/// Separa acuerdos de pendientes y descarta ideas rechazadas.
pub(crate) fn filter_commitments(input: &MinutesInput) -> MinutesResult {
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

/// Convierte solo la selección aceptada en propuestas de tareas locales. Editar o desmarcar
/// el acta modifica `input`; cancelar equivale a no llamar esta función.
#[allow(dead_code)] // Núcleo reutilizable; la interfaz de revisión forma parte de otro corte.
pub(crate) fn import_reviewed_minutes(
    store: &Store,
    input: &MinutesInput,
    created_by_bot_id: Option<BotId>,
) -> StoreResult<MinutesImportResult> {
    // El orden de extracción puede cambiar entre versiones. Ordinalizamos cada grupo
    // de citas por el contenido del acuerdo, conservando el índice original para filtrar
    // después los aceptados. Así una reordenación no intercambia las tareas enlazadas.
    let mut groups =
        std::collections::HashMap::<String, Vec<(usize, (String, String, String))>>::new();
    for (index, entry) in input.entries.iter().enumerate() {
        groups
            .entry(normalize_excerpt(&entry.citation.excerpt))
            .or_default()
            .push((
                index,
                (
                    normalize_agreement(&entry.text),
                    normalize_agreement(entry.owner.as_deref().unwrap_or_default()),
                    entry.due_date.clone().unwrap_or_default(),
                ),
            ));
    }
    let mut entry_ordinals = vec![0; input.entries.len()];
    for group in groups.values_mut() {
        group.sort_by(|a, b| a.1.cmp(&b.1));
        for (ordinal, (index, _)) in group.iter().enumerate() {
            entry_ordinals[*index] = ordinal + 1;
        }
    }
    let accepted_ordinals = input
        .entries
        .iter()
        .zip(entry_ordinals)
        .filter(|(entry, _)| entry.status == EntryStatus::Accepted)
        .map(|(_, ordinal)| ordinal)
        .collect::<Vec<_>>();
    let reviewed = filter_commitments(input);
    let drafts = reviewed
        .executable_commitments
        .iter()
        .zip(accepted_ordinals)
        .map(|(commitment, ordinal)| {
            let normalized = normalize_excerpt(&commitment.citation.excerpt);
            let excerpt = commitment.citation.excerpt.clone();
            MinutesTaskDraft {
                fragment: fragment_key(&normalized, ordinal),
                excerpt,
                location: fragment_location(&commitment.citation),
                title: commitment.text.clone(),
                description: Some(task_description(commitment)),
                created_by_bot_id,
            }
        })
        .collect::<Vec<_>>();
    store.import_minutes_tasks_with_source(
        &input.source,
        &input.version,
        &input.source_text,
        &drafts,
    )
}

impl Hub {
    /// Persiste en bloque y, después del commit, publica tareas nuevas por el mismo flujo de
    /// eventos e historial que `create_task`. Así un fallo de persistencia no emite eventos.
    #[allow(dead_code)] // La interfaz de revisión pertenece a otro corte.
    pub(crate) fn import_minutes(
        &self,
        input: &MinutesInput,
        created_by_bot_id: Option<BotId>,
    ) -> Result<MinutesImportResult, Failure> {
        let result = self.dbx(|store| import_reviewed_minutes(store, input, created_by_bot_id))?;
        for task in &result.created {
            self.emit(Event::TaskCreated { task: task.clone() });
            self.record_task(task, None);
        }
        Ok(result)
    }
}

fn normalize_excerpt(excerpt: &str) -> String {
    excerpt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalize_agreement(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn fragment_key(normalized_excerpt: &str, ordinal: usize) -> String {
    format!(
        "{}:{normalized_excerpt}:{ordinal}",
        normalized_excerpt.len()
    )
}

fn fragment_location(citation: &Citation) -> String {
    match &citation.location {
        FragmentLocation::Lines { start, end } => format!("lineas:{start}-{end}"),
        FragmentLocation::Timestamp { start, end } => format!("tiempo:{start}-{end}"),
    }
}

fn task_description(commitment: &Commitment) -> String {
    let mut details = vec![format!("Fuente: {}", commitment.source)];
    if let Some(owner) = &commitment.owner {
        details.push(format!("Responsable: {owner}"));
    }
    if let Some(date) = &commitment.due_date {
        details.push(format!("Fecha: {date}"));
    }
    details.push(format!("Fragmento: {}", commitment.citation.excerpt));
    details.join("\n")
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
            source_text: String::new(),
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
    fn parses_only_explicit_text_lines_and_keeps_citations_and_unknown_fields() {
        let parsed = parse_text_minutes(
            "acta-ficticia.txt",
            "ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha\n",
        );

        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].status, EntryStatus::Accepted);
        assert_eq!(parsed.entries[0].text, "Enviar el resumen");
        assert_eq!(parsed.entries[0].owner, None);
        assert_eq!(parsed.entries[0].due_date, None);
        assert_eq!(
            parsed.entries[0].citation.excerpt,
            "ACUERDO: Enviar el resumen"
        );
        assert_eq!(
            parsed.entries[0].citation.location,
            FragmentLocation::Lines { start: 1, end: 1 }
        );
        assert_eq!(parsed.entries[1].status, EntryStatus::Pending);
        assert_eq!(parsed.entries[1].text, "Confirmar fecha");
        assert!(!parsed.partial_transcript);
    }

    #[test]
    fn empty_or_incomplete_text_is_marked_partial_and_never_invents_entries() {
        let empty = parse_text_minutes("vacía.txt", "  \n");
        assert!(empty.entries.is_empty());
        assert!(empty.partial_transcript);

        let incomplete = parse_text_minutes("parcial.txt", "ACUERDO: \nTexto sin etiqueta");
        assert!(incomplete.entries.is_empty());
        assert!(incomplete.partial_transcript);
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

    #[test]
    fn reviewed_import_creates_tasks_only_for_accepted_entries() {
        let store = Store::open_in_memory().unwrap();
        let minutes = input(vec![
            entry(EntryStatus::Accepted, "Texto corregido", Some("Ana"), 4),
            entry(EntryStatus::Rejected, "Acuerdo desmarcado", None, 8),
            entry(EntryStatus::Pending, "Pendiente", None, 12),
        ]);

        let result = import_reviewed_minutes(&store, &minutes, None).unwrap();

        assert_eq!(result.created.len(), 1);
        assert_eq!(result.created[0].title, "Texto corregido");
        assert!(
            result.created[0]
                .description
                .as_deref()
                .unwrap()
                .contains("Fuente: reunión-ficticia.txt")
        );
        assert_eq!(result.tasks.len(), 1);
        assert!(result.changes.is_empty());
    }

    #[test]
    fn line_shift_keeps_fragment_key_and_saves_new_location_separately() {
        let store = Store::open_in_memory().unwrap();
        let source = "reunión-ficticia.txt";
        let excerpt = "Acordamos revisar inventario";
        let first = input(vec![entry(EntryStatus::Accepted, excerpt, None, 4)]);
        let imported = import_reviewed_minutes(&store, &first, None).unwrap();

        let mut shifted = input(vec![entry(EntryStatus::Accepted, excerpt, None, 40)]);
        shifted.version = "v2".into();
        let repeated = import_reviewed_minutes(&store, &shifted, None).unwrap();

        assert!(repeated.created.is_empty());
        assert_eq!(repeated.tasks[0].id, imported.tasks[0].id);
        let first_link = store.minutes_task_links(source, "v1").unwrap().remove(0);
        let second_link = store.minutes_task_links(source, "v2").unwrap().remove(0);
        assert_eq!(first_link.fragment, second_link.fragment);
        assert_eq!(first_link.excerpt, excerpt);
        assert_eq!(first_link.location, "lineas:4-4");
        assert_eq!(second_link.location, "lineas:40-40");
    }

    #[test]
    fn duplicate_citations_get_stable_distinct_ordinals() {
        let store = Store::open_in_memory().unwrap();
        let first = entry(EntryStatus::Accepted, "Crear una lista", None, 6);
        let mut second = entry(EntryStatus::Accepted, "Preparar la lista", None, 6);
        second.citation = first.citation.clone();
        let result = import_reviewed_minutes(&store, &input(vec![first, second]), None).unwrap();

        assert_eq!(result.created.len(), 2);
        assert_ne!(result.tasks[0].id, result.tasks[1].id);
        let links = store
            .minutes_task_links("reunión-ficticia.txt", "v1")
            .unwrap();
        assert_eq!(links.len(), 2);
        assert_ne!(links[0].fragment, links[1].fragment);
        assert!(links.iter().all(|link| link.location == "lineas:6-6"));
    }

    #[test]
    fn reordering_duplicate_citations_keeps_each_agreement_linked_to_its_task() {
        let store = Store::open_in_memory().unwrap();
        let first = entry(EntryStatus::Accepted, "Preparar el informe", None, 6);
        let mut second = entry(EntryStatus::Accepted, "Enviar el informe", None, 6);
        second.citation = first.citation.clone();
        let v1 = import_reviewed_minutes(&store, &input(vec![first.clone(), second.clone()]), None)
            .unwrap();
        assert_eq!(v1.created.len(), 2);

        let mut reordered = input(vec![second, first]);
        reordered.version = "v2".into();
        let v2 = import_reviewed_minutes(&store, &reordered, None).unwrap();

        assert!(v2.created.is_empty());
        assert_eq!(v2.tasks.len(), 2);
        let v1_links = store
            .minutes_task_links("reunión-ficticia.txt", "v1")
            .unwrap();
        let v2_links = store
            .minutes_task_links("reunión-ficticia.txt", "v2")
            .unwrap();
        for title in ["Preparar el informe", "Enviar el informe"] {
            let old = v1_links.iter().find(|link| link.title == title).unwrap();
            let new = v2_links.iter().find(|link| link.title == title).unwrap();
            assert_eq!(new.fragment, old.fragment);
            assert_eq!(new.task_id, old.task_id);
        }
    }

    #[test]
    fn reordering_duplicate_citations_keeps_links_when_one_title_is_corrected() {
        let store = Store::open_in_memory().unwrap();
        let first = entry(EntryStatus::Accepted, "Preparar el informe", None, 6);
        let mut second = entry(EntryStatus::Accepted, "Enviar el informe", None, 6);
        second.citation = first.citation.clone();
        let v1 = import_reviewed_minutes(&store, &input(vec![first.clone(), second.clone()]), None)
            .unwrap();

        let mut corrected_first = entry(
            EntryStatus::Accepted,
            "Preparar el informe mensual",
            None,
            6,
        );
        corrected_first.citation = first.citation.clone();
        let mut reordered = input(vec![second, corrected_first]);
        reordered.version = "v2".into();
        let v2 = import_reviewed_minutes(&store, &reordered, None).unwrap();

        assert!(v2.created.is_empty());
        let old_links = store
            .minutes_task_links("reunión-ficticia.txt", "v1")
            .unwrap();
        let new_links = store
            .minutes_task_links("reunión-ficticia.txt", "v2")
            .unwrap();
        for (old_title, new_title) in [
            ("Enviar el informe", "Enviar el informe"),
            ("Preparar el informe", "Preparar el informe mensual"),
        ] {
            let old = old_links
                .iter()
                .find(|link| link.title == old_title)
                .unwrap();
            let new = new_links
                .iter()
                .find(|link| link.title == new_title)
                .unwrap();
            assert_eq!(new.fragment, old.fragment);
            assert_eq!(new.task_id, old.task_id);
        }
        assert_eq!(v2.changes.len(), 1);
        assert_eq!(v2.changes[0].task.id, v1.tasks[0].id);
    }

    #[test]
    fn accepted_duplicate_without_a_previous_pair_creates_its_own_task() {
        let store = Store::open_in_memory().unwrap();
        let first = entry(EntryStatus::Accepted, "Preparar el informe", None, 6);
        let mut second = entry(EntryStatus::Accepted, "Enviar el informe", None, 6);
        second.citation = first.citation.clone();
        let v1 = import_reviewed_minutes(&store, &input(vec![first.clone(), second.clone()]), None)
            .unwrap();

        let mut new_agreement = entry(EntryStatus::Accepted, "Archivar el informe", None, 6);
        new_agreement.citation = first.citation.clone();
        let mut next = input(vec![new_agreement, first, second]);
        next.version = "v2".into();
        let v2 = import_reviewed_minutes(&store, &next, None).unwrap();

        assert_eq!(v2.created.len(), 1);
        assert_eq!(v2.created[0].title, "Archivar el informe");
        assert_ne!(v2.created[0].id, v1.tasks[0].id);
        assert_ne!(v2.created[0].id, v1.tasks[1].id);
    }

    #[test]
    fn rejecting_first_duplicate_keeps_second_duplicate_linked_to_its_own_task() {
        let store = Store::open_in_memory().unwrap();
        let first = entry(EntryStatus::Accepted, "Preparar el informe", None, 6);
        let mut second = entry(EntryStatus::Accepted, "Enviar el informe", None, 6);
        second.citation = first.citation.clone();
        let v1 = import_reviewed_minutes(&store, &input(vec![first.clone(), second.clone()]), None)
            .unwrap();
        assert_eq!(v1.created.len(), 2);

        let mut rejected_first = first;
        rejected_first.status = EntryStatus::Rejected;
        let mut v2_input = input(vec![rejected_first, second]);
        v2_input.version = "v2".into();
        let v2 = import_reviewed_minutes(&store, &v2_input, None).unwrap();

        assert!(v2.created.is_empty());
        assert_eq!(v2.tasks.len(), 1);
        assert_eq!(v2.tasks[0].id, v1.tasks[1].id);
        assert_ne!(v2.tasks[0].id, v1.tasks[0].id);
        let v1_links = store
            .minutes_task_links("reunión-ficticia.txt", "v1")
            .unwrap();
        let first_fragment = v1_links
            .iter()
            .find(|link| link.title == "Preparar el informe")
            .unwrap()
            .fragment
            .clone();
        assert!(v2.removed_fragments.contains(&first_fragment));
    }

    #[test]
    fn correcting_a_linked_agreement_reports_change_without_replacing_task() {
        let store = Store::open_in_memory().unwrap();
        let excerpt = "Acordamos revisar inventario";
        let first = input(vec![entry(EntryStatus::Accepted, excerpt, None, 2)]);
        let imported = import_reviewed_minutes(&store, &first, None).unwrap();
        let mut corrected_entry = entry(
            EntryStatus::Accepted,
            "Revisar el inventario semanalmente",
            None,
            2,
        );
        corrected_entry.citation.excerpt = excerpt.into();
        let mut corrected = input(vec![corrected_entry]);
        corrected.version = "v2".into();

        let result = import_reviewed_minutes(&store, &corrected, None).unwrap();

        assert!(result.created.is_empty());
        assert_eq!(result.tasks[0].id, imported.tasks[0].id);
        assert_eq!(result.tasks[0].title, excerpt);
        assert_eq!(result.changes.len(), 1);
        assert_eq!(result.changes[0].previous_title.as_deref(), Some(excerpt));
        assert_eq!(
            result.changes[0].title,
            "Revisar el inventario semanalmente"
        );
        assert_eq!(result.changes[0].task.id, imported.tasks[0].id);
    }

    #[test]
    fn owner_and_due_date_changes_are_reported_without_changing_the_linked_task() {
        let store = Store::open_in_memory().unwrap();
        let excerpt = "Entregar el acta";
        let mut original = entry(EntryStatus::Accepted, excerpt, Some("Ana"), 7);
        original.due_date = Some("2026-12-20".into());
        let imported = import_reviewed_minutes(&store, &input(vec![original]), None).unwrap();

        let mut revised = entry(EntryStatus::Accepted, excerpt, Some("Luis"), 7);
        revised.due_date = Some("2026-12-22".into());
        let mut next = input(vec![revised]);
        next.version = "v2".into();
        let result = import_reviewed_minutes(&store, &next, None).unwrap();

        assert!(result.created.is_empty());
        assert_eq!(result.tasks[0].id, imported.tasks[0].id);
        assert_eq!(result.changes.len(), 1);
        let change = &result.changes[0];
        assert_eq!(change.previous_title.as_deref(), Some(excerpt));
        assert_eq!(change.title, excerpt);
        let old_description = change.previous_description.as_deref().unwrap();
        let new_description = change.description.as_deref().unwrap();
        assert!(old_description.contains("Responsable: Ana"));
        assert!(old_description.contains("Fecha: 2026-12-20"));
        assert!(new_description.contains("Responsable: Luis"));
        assert!(new_description.contains("Fecha: 2026-12-22"));
        assert_eq!(change.task.description.as_deref(), Some(old_description));
    }
}
