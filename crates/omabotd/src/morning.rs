//! Composición local de una vista de mañana a partir de correo y calendario (#928).
//!
//! No consulta proveedores ni invoca motores. Los llamadores eligen mensajes y eventos
//! explícitamente; el resultado conserva referencias y nunca copia cuerpos de correo.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use crate::{
    calendar::Event,
    email::{AccountId, EmailMessage},
    todoist::{ProjectSelection, SourceKey, TaskState, TodoistError, TodoistStore},
};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Reference {
    Email {
        account: AccountId,
        folder: String,
        uid_validity: u64,
        uid: u32,
    },
    Calendar {
        calendar_id: String,
        uid: String,
    },
    Commitment {
        source: String,
        id: String,
    },
}

/// `Debug` redacta título, motivo y siguiente acción (pueden venir de una tarea) y resume
/// las referencias.
#[derive(Clone, Eq, PartialEq)]
pub struct Priority {
    /// Etiqueta neutral, no derivada de un cuerpo de correo.
    pub title: String,
    pub reason: String,
    pub due_at: Option<i64>,
    pub next_action: String,
    pub references: Vec<Reference>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingSource {
    pub source: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MorningBrief {
    pub priorities: Vec<Priority>,
    pub pending_sources: Vec<PendingSource>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum PriorityKey {
    Email(Reference),
    Calendar(Reference),
    Commitment(String),
}

/// Compromiso ya estructurado por una fuente. `key` identifica el mismo compromiso entre
/// fuentes; `title` debe ser apto para la vista privada y no contener instrucciones ejecutables.
/// `Debug` redacta clave, título e identificador.
#[derive(Clone, Eq, PartialEq)]
pub struct Commitment {
    pub key: String,
    pub title: String,
    pub due_at: Option<i64>,
    pub source: String,
    pub id: String,
    pub pending: bool,
    /// Referencias externas que describen este mismo compromiso (por ejemplo, el correo
    /// del que procede una tarea). Al compartirlas, las fuentes se consolidan en una prioridad.
    pub linked_references: Vec<Reference>,
}

/// Integra selecciones explícitas de los contratos existentes. Orden y desempate estables.
/// La puntuación y el máximo de tres prioridades son una vista local, no una recomendación
/// generada por IA.
pub fn compose(
    emails: &[EmailMessage],
    events: &[Event],
    commitments: &[Commitment],
    pending_sources: Vec<PendingSource>,
) -> MorningBrief {
    let mut items = BTreeMap::<PriorityKey, Priority>::new();
    let linked_keys: BTreeMap<Reference, PriorityKey> = commitments
        .iter()
        .filter(|item| item.pending)
        .flat_map(|item| {
            item.linked_references
                .iter()
                .cloned()
                .map(move |reference| (reference, PriorityKey::Commitment(item.key.clone())))
        })
        .collect();
    for email in emails.iter().filter(|email| !email.is_read) {
        let reference = Reference::Email {
            account: email.mailbox.account.clone(),
            folder: email.mailbox.folder.clone(),
            uid_validity: email.uid_validity,
            uid: email.uid,
        };
        let key = linked_keys
            .get(&reference)
            .cloned()
            .unwrap_or_else(|| PriorityKey::Email(reference.clone()));
        items
            .entry(key)
            .and_modify(|item| item.references.push(reference.clone()))
            .or_insert_with(|| Priority {
                title: "Revisar un mensaje seleccionado".into(),
                reason: "mensaje sin leer incluido en la selección".into(),
                due_at: None,
                next_action: "revisar el hilo".into(),
                references: vec![reference],
            });
    }
    for event in events {
        let reference = Reference::Calendar {
            calendar_id: event.calendar_id.clone(),
            uid: event.uid.clone(),
        };
        let key = linked_keys
            .get(&reference)
            .cloned()
            .unwrap_or_else(|| PriorityKey::Calendar(reference.clone()));
        items
            .entry(key)
            .and_modify(|item| item.references.push(reference.clone()))
            .or_insert_with(|| Priority {
                title: "Revisar una cita próxima".into(),
                reason: "cita presente en el calendario seleccionado".into(),
                due_at: Some(event.range.start),
                next_action: "comprobar la agenda".into(),
                references: vec![reference],
            });
    }
    for commitment in commitments.iter().filter(|item| item.pending) {
        let key = PriorityKey::Commitment(commitment.key.clone());
        let reference = Reference::Commitment {
            source: commitment.source.clone(),
            id: commitment.id.clone(),
        };
        items
            .entry(key)
            .and_modify(|item| {
                item.references.push(reference.clone());
                item.references
                    .extend(commitment.linked_references.iter().cloned());
                if item.due_at.is_none() || commitment.due_at < item.due_at {
                    item.due_at = commitment.due_at;
                }
            })
            .or_insert_with(|| Priority {
                title: commitment.title.clone(),
                reason: if commitment.due_at.is_some() {
                    "compromiso pendiente con fecha"
                } else {
                    "compromiso pendiente"
                }
                .into(),
                due_at: commitment.due_at,
                next_action: "revisar el compromiso".into(),
                references: std::iter::once(reference)
                    .chain(commitment.linked_references.iter().cloned())
                    .collect(),
            });
    }
    let mut priorities: Vec<_> = items.into_values().collect();
    priorities.sort_by(|a, b| a.due_at.cmp(&b.due_at).then_with(|| a.title.cmp(&b.title)));
    priorities.truncate(3);
    for item in &mut priorities {
        item.references.sort();
        item.references.dedup();
    }
    let mut pending_sources = pending_sources;
    pending_sources.sort_by(|a, b| a.source.cmp(&b.source));
    pending_sources.dedup_by(|a, b| a.source == b.source);
    MorningBrief {
        priorities,
        pending_sources,
    }
}

const REDACTED: &str = "[redactado]";

impl fmt::Debug for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Priority")
            .field("title", &REDACTED)
            .field("reason", &REDACTED)
            .field("due_at", &self.due_at)
            .field("next_action", &REDACTED)
            .field("references", &self.references.len())
            .finish()
    }
}

impl fmt::Debug for Commitment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commitment")
            .field("key", &REDACTED)
            .field("title", &REDACTED)
            .field("due_at", &self.due_at)
            .field("source", &self.source)
            .field("id", &REDACTED)
            .field("pending", &self.pending)
            .field("linked_references", &self.linked_references.len())
            .finish()
    }
}

/// Vínculo entre un compromiso (por su `key`) y la tarea Todoist que lo sigue.
/// `Debug` redacta ambos identificadores.
#[derive(Clone, Eq, PartialEq)]
pub struct TodoistLink {
    pub commitment_key: String,
    pub task: SourceKey,
}

impl fmt::Debug for TodoistLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TodoistLink")
            .field("commitment_key", &REDACTED)
            .field("task", &REDACTED)
            .finish()
    }
}

/// Compromisos contrastados con Todoist y, si algo no se pudo comprobar, la fuente pendiente.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TodoistReconciliation {
    pub commitments: Vec<Commitment>,
    pub pending_source: Option<PendingSource>,
}

pub const TODOIST_SOURCE: &str = "todoist";

/// Contrasta los compromisos vinculados con su tarea Todoist antes de componer la vista.
///
/// Una tarea completada retira el compromiso de pendientes. Si la tarea ya no es visible,
/// su estado es desconocido o se ha revocado la lectura, el compromiso se retira entero
/// (sin conservar título ni fecha anteriores) y la fuente queda como no comprobada.
/// Los compromisos sin vínculo pasan sin cambios.
pub fn reconcile_todoist(
    commitments: &[Commitment],
    links: &[TodoistLink],
    store: &impl TodoistStore,
    selection: &ProjectSelection,
) -> TodoistReconciliation {
    let mut completed = BTreeSet::new();
    let mut unverified = BTreeSet::new();
    let mut revoked = false;
    for link in links {
        match store.find(&link.task, selection) {
            Ok(Some(task)) => match task.state {
                TaskState::Active => {}
                TaskState::Completed => {
                    completed.insert(link.commitment_key.as_str());
                }
                TaskState::Unknown => {
                    unverified.insert(link.commitment_key.as_str());
                }
            },
            Err(TodoistError::ReadDenied) => {
                revoked = true;
                unverified.insert(link.commitment_key.as_str());
            }
            Ok(None) | Err(_) => {
                unverified.insert(link.commitment_key.as_str());
            }
        }
    }
    let commitments = commitments
        .iter()
        .filter(|item| !unverified.contains(item.key.as_str()))
        .cloned()
        .map(|mut item| {
            if completed.contains(item.key.as_str()) {
                item.pending = false;
            }
            item
        })
        .collect();
    let pending_source = if revoked {
        Some(PendingSource {
            source: TODOIST_SOURCE.into(),
            reason: "sin permiso de lectura: no se pudieron comprobar los compromisos".into(),
        })
    } else if !unverified.is_empty() {
        Some(PendingSource {
            source: TODOIST_SOURCE.into(),
            reason: format!(
                "{} compromiso(s) no se pudieron comprobar: tarea inaccesible o en estado desconocido",
                unverified.len()
            ),
        })
    } else {
        None
    };
    TodoistReconciliation {
        commitments,
        pending_source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        calendar::{Calendar, Event, MemoryCalendar, Privacy, TimeRange},
        email::{AccountId, Mailbox},
        todoist::{MemoryTodoist, Permissions, Project, TaskDraft},
    };

    fn link(id: &str) -> TodoistLink {
        TodoistLink {
            commitment_key: format!("key-{id}"),
            task: SourceKey {
                origin: "notes".into(),
                remote_id: id.into(),
            },
        }
    }

    fn todoist_with(created: &[&str]) -> (MemoryTodoist, ProjectSelection) {
        let mut store = MemoryTodoist::new(
            [Project {
                id: "p-demo".into(),
                name: "Demo".into(),
                shared_with: vec![],
            }],
            Permissions {
                read: true,
                create: true,
            },
        );
        let selection = store.select(["p-demo"]);
        for id in created {
            let draft = TaskDraft {
                source: link(id).task,
                title: format!("tarea sintética {id}"),
                project_id: "p-demo".into(),
                due: None,
            };
            let approval = selection.approve(&draft, true).unwrap();
            store.create(draft, &approval, &selection).unwrap();
        }
        (store, selection)
    }

    fn titles(brief: &MorningBrief) -> Vec<&str> {
        brief.priorities.iter().map(|p| p.title.as_str()).collect()
    }

    fn commitment(id: &str) -> Commitment {
        Commitment {
            key: format!("key-{id}"),
            title: format!("Compromiso {id}"),
            due_at: Some(100),
            source: "notes".into(),
            id: id.into(),
            pending: true,
            linked_references: vec![],
        }
    }

    #[test]
    fn todoist_completed_commitment_leaves_pending_and_active_one_stays() {
        let (mut store, selection) = todoist_with(&["a", "b"]);
        let links = [link("a"), link("b")];
        store
            .mark_state(&links[0].task, TaskState::Completed, &selection)
            .unwrap();
        let commitments = [commitment("a"), commitment("b"), commitment("sin-vinculo")];
        let checked = reconcile_todoist(&commitments, &links, &store, &selection);
        assert_eq!(checked.pending_source, None);
        let brief = compose(&[], &[], &checked.commitments, vec![]);
        assert_eq!(titles(&brief), ["Compromiso b", "Compromiso sin-vinculo"]);
        assert_eq!(
            checked,
            reconcile_todoist(&commitments, &links, &store, &selection)
        );
    }

    #[test]
    fn todoist_inaccessible_or_unknown_task_is_marked_unverified_without_old_data() {
        // "a" nunca se creó en la cuenta: `find` no la ve, como una tarea inaccesible.
        let (mut store, selection) = todoist_with(&["b", "c"]);
        let links = [link("a"), link("b"), link("c")];
        store
            .mark_state(&links[1].task, TaskState::Unknown, &selection)
            .unwrap();
        let commitments = [commitment("a"), commitment("b"), commitment("c")];
        let checked = reconcile_todoist(&commitments, &links, &store, &selection);
        let pending = checked.pending_source.clone().unwrap();
        assert_eq!(pending.source, TODOIST_SOURCE);
        assert!(
            pending
                .reason
                .starts_with("2 compromiso(s) no se pudieron comprobar")
        );
        let brief = compose(&[], &[], &checked.commitments, vec![pending]);
        assert_eq!(titles(&brief), ["Compromiso c"]);
        assert_eq!(brief.pending_sources.len(), 1);
    }

    #[test]
    fn todoist_revoked_read_hides_every_linked_commitment() {
        let links = [link("a"), link("b")];
        let commitments = [commitment("a"), commitment("b"), commitment("sin-vinculo")];
        let (mut readable, selection) = todoist_with(&["a", "b"]);
        let before = reconcile_todoist(&commitments, &links, &readable, &selection);
        assert_eq!(before.commitments.len(), 3);
        readable.revoke();
        let checked = reconcile_todoist(&commitments, &links, &readable, &selection);
        let brief = compose(
            &[],
            &[],
            &checked.commitments,
            checked.pending_source.into_iter().collect(),
        );
        assert_eq!(titles(&brief), ["Compromiso sin-vinculo"]);
        assert_eq!(brief.pending_sources[0].source, TODOIST_SOURCE);
        assert!(
            brief.pending_sources[0]
                .reason
                .contains("sin permiso de lectura")
        );
    }

    #[test]
    fn debug_redacts_task_data_in_compact_and_pretty_forms() {
        const SENTINEL: &str = "CENTINELA-TAREA-7f3a";
        let item = Commitment {
            key: format!("{SENTINEL}-clave"),
            title: format!("{SENTINEL}-titulo"),
            due_at: Some(100),
            source: "notes".into(),
            id: format!("{SENTINEL}-id"),
            pending: true,
            linked_references: vec![Reference::Commitment {
                source: "notes".into(),
                id: format!("{SENTINEL}-ref"),
            }],
        };
        let task_link = TodoistLink {
            commitment_key: format!("{SENTINEL}-clave"),
            task: SourceKey {
                origin: "notes".into(),
                remote_id: format!("{SENTINEL}-remoto"),
            },
        };
        let (store, selection) = todoist_with(&[]);
        let checked = reconcile_todoist(std::slice::from_ref(&item), &[], &store, &selection);
        let brief = compose(&[], &[], &checked.commitments, vec![]);
        assert_eq!(brief.priorities.len(), 1);
        let priority = Priority {
            title: format!("{SENTINEL}-titulo"),
            reason: format!("{SENTINEL}-motivo"),
            due_at: Some(100),
            next_action: format!("{SENTINEL}-accion"),
            references: vec![],
        };
        for shown in [
            format!("{priority:?}"),
            format!("{priority:#?}"),
            format!("{item:?}"),
            format!("{item:#?}"),
            format!("{task_link:?}"),
            format!("{task_link:#?}"),
            format!("{checked:?}"),
            format!("{checked:#?}"),
            format!("{brief:?}"),
            format!("{brief:#?}"),
        ] {
            assert!(!shown.contains(SENTINEL), "fuga en Debug: {shown}");
            assert!(shown.contains(REDACTED) || shown.contains("references"));
        }
    }

    #[test]
    fn combines_selected_sources_without_copying_email_bodies_and_deduplicates_commitments() {
        let mailbox = Mailbox::new(AccountId::new("demo-account").unwrap(), "INBOX").unwrap();
        let mail = EmailMessage {
            mailbox,
            uid_validity: 7,
            uid: 3,
            thread_id: "thread-demo".into(),
            subject: "sintético".into(),
            from: "sender@example.test".into(),
            body_text: "contenido que no debe salir".into(),
            is_read: false,
        };
        let mut calendar = MemoryCalendar::default();
        calendar.add_calendar(Calendar {
            id: "demo-calendar".into(),
            name: "Demo".into(),
            time_zone: "UTC".into(),
            writable: false,
        });
        calendar
            .add_event(Event {
                uid: "event-demo".into(),
                calendar_id: "demo-calendar".into(),
                title: "cita de prueba".into(),
                range: TimeRange {
                    start: 200,
                    end: 300,
                },
                time_zone: "UTC".into(),
                privacy: Privacy::Public,
                recurrence: None,
                exceptions: vec![],
                etag: "v1".into(),
            })
            .unwrap();
        let event = calendar
            .read_event("demo-calendar", "event-demo")
            .unwrap()
            .event()
            .unwrap()
            .clone();
        let commitments = ["todoist", "notes"]
            .into_iter()
            .map(|source| Commitment {
                key: "demo-commitment".into(),
                title: "Entregar propuesta".into(),
                due_at: Some(100),
                source: source.into(),
                id: "item-demo".into(),
                pending: true,
                linked_references: vec![],
            })
            .collect::<Vec<_>>();
        let brief = compose(
            &[mail],
            &[event],
            &commitments,
            vec![PendingSource {
                source: "buzón secundario".into(),
                reason: "desconectado".into(),
            }],
        );
        assert_eq!(brief.priorities.len(), 3);
        let commitment = brief
            .priorities
            .iter()
            .find(|item| item.title == "Entregar propuesta")
            .unwrap();
        assert_eq!(commitment.references.len(), 2);
        assert!(
            brief
                .pending_sources
                .iter()
                .any(|source| source.reason == "desconectado")
        );
        let serialized = format!("{brief:?}");
        assert!(!serialized.contains("contenido que no debe salir"));
    }

    #[test]
    fn completed_commitments_are_omitted_and_repeated_input_is_stable() {
        let done = Commitment {
            key: "done".into(),
            title: "ya resuelto".into(),
            due_at: None,
            source: "demo".into(),
            id: "1".into(),
            pending: false,
            linked_references: vec![],
        };
        let first = compose(&[], &[], std::slice::from_ref(&done), vec![]);
        let repeated = compose(&[], &[], &[done], vec![]);
        assert_eq!(first, repeated);
        assert!(first.priorities.is_empty());
    }

    #[test]
    fn keeps_same_uid_from_different_accounts_and_links_mail_to_commitment() {
        let email = |account: &str| EmailMessage {
            mailbox: Mailbox::new(AccountId::new(account).unwrap(), "INBOX").unwrap(),
            uid_validity: 7,
            uid: 3,
            thread_id: "thread-demo".into(),
            subject: "sintético".into(),
            from: "sender@example.test".into(),
            body_text: "privado sintético".into(),
            is_read: false,
        };
        let first = email("cuenta-a");
        let linked = Reference::Email {
            account: first.mailbox.account.clone(),
            folder: first.mailbox.folder.clone(),
            uid_validity: first.uid_validity,
            uid: first.uid,
        };
        let commitment = Commitment {
            key: "compromiso-demo".into(),
            title: "Preparar propuesta".into(),
            due_at: Some(50),
            source: "tareas-demo".into(),
            id: "tarea-1".into(),
            pending: true,
            linked_references: vec![linked],
        };
        let brief = compose(&[first, email("cuenta-b")], &[], &[commitment], vec![]);
        assert_eq!(brief.priorities.len(), 2);
        assert!(brief.priorities.iter().any(|item| {
            item.references.len() == 2
                && item.references.iter().any(|reference| matches!(reference, Reference::Commitment { .. }))
                && item.references.iter().any(|reference| matches!(reference, Reference::Email { account, .. } if account == &AccountId::new("cuenta-a").unwrap()))
        }));
        assert!(brief.priorities.iter().any(|item| {
            item.references.iter().any(|reference| matches!(reference, Reference::Email { account, .. } if account == &AccountId::new("cuenta-b").unwrap()))
        }));
    }

    #[test]
    fn commitment_keys_do_not_collide_with_email_keys() {
        let email = EmailMessage {
            mailbox: Mailbox::new(AccountId::new("demo-account").unwrap(), "INBOX").unwrap(),
            uid_validity: 7,
            uid: 3,
            thread_id: "thread-demo".into(),
            subject: "sintético".into(),
            from: "sender@example.test".into(),
            body_text: "privado sintético".into(),
            is_read: false,
        };
        let colliding_key = format!(
            "email:{:?}:{}:{}:{}",
            email.mailbox.account, email.mailbox.folder, email.uid_validity, email.uid
        );
        let commitment = Commitment {
            key: colliding_key,
            title: "Tarea separada".into(),
            due_at: None,
            source: "tareas-demo".into(),
            id: "tarea-2".into(),
            pending: true,
            linked_references: vec![],
        };

        let brief = compose(&[email], &[], &[commitment], vec![]);

        assert_eq!(brief.priorities.len(), 2);
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Revisar un mensaje seleccionado")
        );
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Tarea separada")
        );
    }

    #[test]
    fn commitment_keys_do_not_collide_with_calendar_keys() {
        let mut calendar = MemoryCalendar::default();
        calendar.add_calendar(Calendar {
            id: "demo-calendar".into(),
            name: "Demo".into(),
            time_zone: "UTC".into(),
            writable: false,
        });
        calendar
            .add_event(Event {
                uid: "demo-event".into(),
                calendar_id: "demo-calendar".into(),
                title: "cita independiente".into(),
                range: TimeRange { start: 10, end: 20 },
                time_zone: "UTC".into(),
                privacy: Privacy::Public,
                recurrence: None,
                exceptions: vec![],
                etag: "v1".into(),
            })
            .unwrap();
        let event = calendar
            .read_event("demo-calendar", "demo-event")
            .unwrap()
            .event()
            .unwrap()
            .clone();
        let commitment = Commitment {
            key: "event:demo-calendar:demo-event".into(),
            title: "Tarea separada".into(),
            due_at: None,
            source: "tareas-demo".into(),
            id: "tarea-3".into(),
            pending: true,
            linked_references: vec![],
        };

        let brief = compose(&[], &[event], &[commitment], vec![]);

        assert_eq!(brief.priorities.len(), 2);
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Revisar una cita próxima")
        );
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Tarea separada")
        );
    }

    #[test]
    fn commitment_keys_do_not_collide_with_event_keys() {
        let event = Event {
            uid: "demo-event".into(),
            calendar_id: "demo-calendar".into(),
            title: "cita de prueba".into(),
            range: TimeRange {
                start: 200,
                end: 300,
            },
            time_zone: "UTC".into(),
            privacy: Privacy::Public,
            recurrence: None,
            exceptions: vec![],
            etag: "v1".into(),
        };
        let commitment = Commitment {
            key: "event:demo-calendar:demo-event".into(),
            title: "Tarea separada".into(),
            due_at: None,
            source: "tareas-demo".into(),
            id: "tarea-3".into(),
            pending: true,
            linked_references: vec![],
        };

        let brief = compose(&[], &[event], &[commitment], vec![]);

        assert_eq!(brief.priorities.len(), 2);
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Revisar una cita próxima")
        );
        assert!(
            brief
                .priorities
                .iter()
                .any(|item| item.title == "Tarea separada")
        );
    }
}
