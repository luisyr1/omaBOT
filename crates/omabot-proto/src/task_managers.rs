//! Contrato local para gestores de tareas y doble determinista en memoria.
//!
//! No implementa cuentas, red, credenciales, invitaciones ni cambios de permisos. Los
//! identificadores de los destinos y las personas tienen significado solo en este módulo.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

pub type AgreementId = String;
pub type RemoteTaskId = String;

/// Los destinos se identifican con IDs estables; los nombres sirven solo para mostrarlos.
#[derive(Clone, PartialEq, Eq)]
pub enum Destination {
    Asana {
        space_id: String,
        project_id: String,
        section_id: String,
    },
    Trello {
        board_id: String,
        list_id: String,
    },
    ClickUp {
        list_id: String,
    },
    Monday {
        board_id: String,
        group_id: String,
        columns: Vec<ColumnRef>,
    },
}
impl fmt::Debug for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Asana { .. } => f.write_str("Asana([oculto])"),
            Self::Trello { .. } => f.write_str("Trello([oculto])"),
            Self::ClickUp { .. } => f.write_str("ClickUp([oculto])"),
            Self::Monday { columns, .. } => f
                .debug_struct("Monday")
                .field("ids", &"[oculto]")
                .field("columns", &columns.len())
                .finish(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ColumnRef {
    pub id: String,
    pub name: String,
    pub kind: ColumnKind,
}
impl fmt::Debug for ColumnRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ColumnRef")
            .field("id", &"[oculto]")
            .field("name", &"[oculto]")
            .field("kind", &self.kind)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Text,
    Date,
    Person,
    Status,
    Number,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Agreement {
    pub id: AgreementId,
    pub title: String,
    pub description: Option<String>,
    pub assignee: Option<String>,
    /// Fecha civil sin hora: se conserva literalmente y no se convierte de zona horaria.
    pub due_date: Option<String>,
    pub destination: Destination,
    pub custom_fields: BTreeMap<String, String>,
}
impl fmt::Debug for Agreement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Agreement")
            .field("id", &"[oculto]")
            .field("title_bytes", &self.title.len())
            .field(
                "description_bytes",
                &self.description.as_ref().map(String::len),
            )
            .field("assignee", &self.assignee.as_ref().map(|_| "[presente]"))
            .field("due_date", &self.due_date.as_ref().map(|_| "[presente]"))
            .field("destination", &self.destination)
            .field("custom_fields", &self.custom_fields.len())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Rejection {
    NotApproved,
    UnknownDestination,
    AmbiguousAssignee,
    AssigneeOutsideDestination,
    ArchivedList,
    MissingRequiredField(String),
    InvalidDate,
    StaleColumn(String),
    ProviderFailure,
}
impl fmt::Debug for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotApproved => f.write_str("NotApproved"),
            Self::UnknownDestination => f.write_str("UnknownDestination"),
            Self::AmbiguousAssignee => f.write_str("AmbiguousAssignee"),
            Self::AssigneeOutsideDestination => f.write_str("AssigneeOutsideDestination"),
            Self::ArchivedList => f.write_str("ArchivedList"),
            Self::MissingRequiredField(_) => f.write_str("MissingRequiredField([oculto])"),
            Self::InvalidDate => f.write_str("InvalidDate"),
            Self::StaleColumn(_) => f.write_str("StaleColumn([oculto])"),
            Self::ProviderFailure => f.write_str("ProviderFailure"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Outcome {
    Created { task_id: RemoteTaskId },
    Rejected(Rejection),
    NeedsAssignee,
    NeedsApproval,
}
impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Created { .. } => f.write_str("Created { task_id: [oculto] }"),
            Self::Rejected(reason) => f.debug_tuple("Rejected").field(reason).finish(),
            Self::NeedsAssignee => f.write_str("NeedsAssignee"),
            Self::NeedsApproval => f.write_str("NeedsApproval"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Preview {
    Ready,
    Rejected(Rejection),
    NeedsAssignee,
}
impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ready => f.write_str("Ready"),
            Self::Rejected(reason) => f.debug_tuple("Rejected").field(reason).finish(),
            Self::NeedsAssignee => f.write_str("NeedsAssignee"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TaskLink {
    pub agreement_id: AgreementId,
    pub task_id: RemoteTaskId,
}
impl fmt::Debug for TaskLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskLink")
            .field("agreement_id", &"[oculto]")
            .field("task_id", &"[oculto]")
            .finish()
    }
}

/// Decisión explícita de la persona para un acuerdo concreto.
#[derive(Clone, PartialEq, Eq)]
pub struct AgreementDecision {
    pub agreement_id: AgreementId,
    pub accepted: bool,
    /// Instantánea exacta que la persona revisó; cualquier cambio exige confirmar de nuevo.
    pub agreement: Agreement,
}
impl fmt::Debug for AgreementDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgreementDecision")
            .field("agreement_id", &"[oculto]")
            .field("accepted", &self.accepted)
            .field("agreement", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Default)]
pub struct InMemoryTaskManagers {
    pub asana_destinations: BTreeSet<(String, String, String)>,
    /// Nombre visible y pertenencia por ID del proyecto destino.
    pub asana_people: Vec<(String, String, String)>, // id, nombre, project_id
    pub trello_lists: BTreeMap<(String, String), (String, bool)>, // id, (nombre, archivada)
    pub clickup_required_fields: BTreeMap<String, BTreeSet<String>>,
    pub monday_groups: BTreeSet<(String, String)>,
    pub monday_columns: BTreeMap<(String, String, String), ColumnRef>, // board, group, id
    pub fail_next: BTreeSet<AgreementId>,
    links: BTreeMap<AgreementId, TaskLink>,
    outcomes: BTreeMap<AgreementId, Outcome>,
}
impl fmt::Debug for InMemoryTaskManagers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryTaskManagers")
            .field("asana_destinations", &self.asana_destinations.len())
            .field("asana_people", &self.asana_people.len())
            .field("trello_lists", &self.trello_lists.len())
            .field(
                "clickup_required_fields",
                &self.clickup_required_fields.len(),
            )
            .field("monday_groups", &self.monday_groups.len())
            .field("monday_columns", &self.monday_columns.len())
            .field("fail_next", &self.fail_next.len())
            .field("links", &self.links.len())
            .field("outcomes", &self.outcomes.len())
            .finish()
    }
}

impl InMemoryTaskManagers {
    /// Validación de solo lectura. `resume` vuelve a validarla al confirmar, porque el
    /// destino o su esquema pueden cambiar entre la vista previa y la creación.
    pub fn preview(&self, agreement: &Agreement) -> Preview {
        match self.validate(agreement) {
            Ok(()) => Preview::Ready,
            Err(ValidationError::NeedsAssignee) => Preview::NeedsAssignee,
            Err(ValidationError::Rejected(reason)) => Preview::Rejected(reason),
        }
    }

    /// Previsualiza cada acuerdo de forma independiente, y guarda resultados por ID para que
    /// reabrir una sesión no cree de nuevo tareas ya aceptadas.
    pub fn resume(
        &mut self,
        agreements: &[Agreement],
        decisions: &[AgreementDecision],
    ) -> Vec<Outcome> {
        let mut decisions_by_id = BTreeMap::new();
        let mut duplicate_decisions = BTreeSet::new();
        for decision in decisions {
            if decisions_by_id
                .insert(
                    decision.agreement_id.as_str(),
                    (decision.accepted, &decision.agreement),
                )
                .is_some()
            {
                duplicate_decisions.insert(decision.agreement_id.as_str());
            }
        }
        agreements
            .iter()
            .map(|agreement| {
                if let Some(outcome) = self.outcomes.get(&agreement.id) {
                    return outcome.clone();
                }
                match decisions_by_id.get(agreement.id.as_str()) {
                    Some((accepted, snapshot))
                        if !duplicate_decisions.contains(agreement.id.as_str())
                            && *snapshot == agreement
                            && *accepted => {}
                    Some((accepted, snapshot))
                        if !duplicate_decisions.contains(agreement.id.as_str())
                            && *snapshot == agreement
                            && !*accepted =>
                    {
                        let outcome = Outcome::Rejected(Rejection::NotApproved);
                        self.outcomes.insert(agreement.id.clone(), outcome.clone());
                        return outcome;
                    }
                    _ => return Outcome::NeedsApproval,
                }
                let outcome = self.create(agreement);
                if let Outcome::Created { ref task_id } = outcome {
                    self.links.insert(
                        agreement.id.clone(),
                        TaskLink {
                            agreement_id: agreement.id.clone(),
                            task_id: task_id.clone(),
                        },
                    );
                }
                self.outcomes.insert(agreement.id.clone(), outcome.clone());
                outcome
            })
            .collect()
    }

    pub fn reopen(&mut self, id: &str) {
        // Los aceptados quedan enlazados permanentemente. Los fallidos/rechazados pueden
        // reintentarse una vez corregido el fixture o recuperado el proveedor simulado.
        if !self.links.contains_key(id) {
            self.outcomes.remove(id);
        }
    }

    pub fn links(&self) -> impl Iterator<Item = &TaskLink> {
        self.links.values()
    }

    fn create(&mut self, a: &Agreement) -> Outcome {
        if self.fail_next.remove(&a.id) {
            return Outcome::Rejected(Rejection::ProviderFailure);
        }
        match self.validate(a) {
            Ok(()) => {}
            Err(ValidationError::NeedsAssignee) => return Outcome::NeedsAssignee,
            Err(ValidationError::Rejected(reason)) => return Outcome::Rejected(reason),
        }
        Outcome::Created {
            task_id: format!("local:{}", a.id),
        }
    }

    fn validate(&self, a: &Agreement) -> Result<(), ValidationError> {
        if a.assignee.is_none() {
            return Err(ValidationError::NeedsAssignee);
        }
        match &a.destination {
            Destination::Asana {
                space_id,
                project_id,
                section_id,
            } => {
                if !self.asana_destinations.contains(&(
                    space_id.clone(),
                    project_id.clone(),
                    section_id.clone(),
                )) {
                    return Err(ValidationError::Rejected(Rejection::UnknownDestination));
                }
                let name = a.assignee.as_deref().unwrap_or_default();
                let matches: Vec<_> = self
                    .asana_people
                    .iter()
                    .filter(|(_, n, p)| n == name && p == project_id)
                    .collect();
                if matches.len() > 1 {
                    return Err(ValidationError::Rejected(Rejection::AmbiguousAssignee));
                }
                if matches.is_empty() {
                    return Err(ValidationError::Rejected(
                        Rejection::AssigneeOutsideDestination,
                    ));
                }
            }
            Destination::Trello { board_id, list_id } => {
                match self.trello_lists.get(&(board_id.clone(), list_id.clone())) {
                    Some((_, false)) => {}
                    Some((_, true)) => {
                        return Err(ValidationError::Rejected(Rejection::ArchivedList));
                    }
                    None => return Err(ValidationError::Rejected(Rejection::UnknownDestination)),
                }
            }
            Destination::ClickUp { list_id } => {
                let Some(required) = self.clickup_required_fields.get(list_id) else {
                    return Err(ValidationError::Rejected(Rejection::UnknownDestination));
                };
                for field in required {
                    if !a.custom_fields.contains_key(field) {
                        return Err(ValidationError::Rejected(Rejection::MissingRequiredField(
                            field.clone(),
                        )));
                    }
                }
                if let Some(date) = &a.due_date
                    && !valid_date(date)
                {
                    return Err(ValidationError::Rejected(Rejection::InvalidDate));
                }
            }
            Destination::Monday {
                board_id,
                group_id,
                columns,
            } => {
                if !self
                    .monday_groups
                    .contains(&(board_id.clone(), group_id.clone()))
                {
                    return Err(ValidationError::Rejected(Rejection::UnknownDestination));
                }
                for column in columns {
                    if self.monday_columns.get(&(
                        board_id.clone(),
                        group_id.clone(),
                        column.id.clone(),
                    )) != Some(column)
                    {
                        return Err(ValidationError::Rejected(Rejection::StaleColumn(
                            column.id.clone(),
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

enum ValidationError {
    NeedsAssignee,
    Rejected(Rejection),
}

fn valid_date(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && value[5..7]
            .parse::<u8>()
            .is_ok_and(|m| (1..=12).contains(&m))
        && (|| {
            let year = value[..4].parse::<u16>().ok()?;
            let month = value[5..7].parse::<u8>().ok()?;
            let day = value[8..10].parse::<u8>().ok()?;
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let days = match month {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                _ => return None,
            };
            (1..=days).contains(&day).then_some(())
        })()
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_task_manager_content_and_ids() {
        let sentinel = "SENTINEL_TASK_935";
        let destination = Destination::Monday {
            board_id: sentinel.into(),
            group_id: sentinel.into(),
            columns: vec![ColumnRef {
                id: sentinel.into(),
                name: sentinel.into(),
                kind: ColumnKind::Person,
            }],
        };
        let agreement = Agreement {
            id: sentinel.into(),
            title: sentinel.into(),
            description: Some(sentinel.into()),
            assignee: Some(sentinel.into()),
            due_date: Some(sentinel.into()),
            destination: destination.clone(),
            custom_fields: BTreeMap::from([(sentinel.into(), sentinel.into())]),
        };
        let values = [
            format!("{destination:?}"),
            format!(
                "{:?}",
                Destination::Asana {
                    space_id: sentinel.into(),
                    project_id: sentinel.into(),
                    section_id: sentinel.into()
                }
            ),
            format!(
                "{:?}",
                Destination::Trello {
                    board_id: sentinel.into(),
                    list_id: sentinel.into()
                }
            ),
            format!(
                "{:?}",
                Destination::ClickUp {
                    list_id: sentinel.into()
                }
            ),
            format!(
                "{:?}",
                ColumnRef {
                    id: sentinel.into(),
                    name: sentinel.into(),
                    kind: ColumnKind::Text
                }
            ),
            format!("{agreement:?}"),
            format!("{:?}", Rejection::MissingRequiredField(sentinel.into())),
            format!("{:?}", Rejection::StaleColumn(sentinel.into())),
            format!(
                "{:?}",
                Outcome::Created {
                    task_id: sentinel.into()
                }
            ),
            format!(
                "{:?}",
                Preview::Rejected(Rejection::StaleColumn(sentinel.into()))
            ),
            format!(
                "{:?}",
                TaskLink {
                    agreement_id: sentinel.into(),
                    task_id: sentinel.into()
                }
            ),
            format!(
                "{:?}",
                AgreementDecision {
                    agreement_id: sentinel.into(),
                    accepted: true,
                    agreement
                }
            ),
        ];
        for value in values {
            assert!(!value.contains(sentinel), "{value}");
        }
        assert_eq!(
            format!(
                "{:?}",
                Destination::Asana {
                    space_id: sentinel.into(),
                    project_id: sentinel.into(),
                    section_id: sentinel.into()
                }
            ),
            "Asana([oculto])"
        );
        assert_eq!(
            format!(
                "{:?}",
                Destination::Trello {
                    board_id: sentinel.into(),
                    list_id: sentinel.into()
                }
            ),
            "Trello([oculto])"
        );
        assert_eq!(
            format!(
                "{:?}",
                Destination::ClickUp {
                    list_id: sentinel.into()
                }
            ),
            "ClickUp([oculto])"
        );
        let mut manager = InMemoryTaskManagers::default();
        manager
            .asana_people
            .push((sentinel.into(), sentinel.into(), sentinel.into()));
        manager.fail_next.insert(sentinel.into());
        let debug = format!("{manager:?}");
        assert!(
            !debug.contains(sentinel) && debug.contains("asana_people: 1"),
            "{debug}"
        );
        let debug = format!(
            "{:?}",
            Destination::Monday {
                board_id: sentinel.into(),
                group_id: sentinel.into(),
                columns: vec![ColumnRef {
                    id: sentinel.into(),
                    name: sentinel.into(),
                    kind: ColumnKind::Date
                }]
            }
        );
        assert!(
            debug.contains("Monday") && debug.contains("columns: 1"),
            "{debug}"
        );
    }

    fn agreement(id: &str, destination: Destination, assignee: Option<&str>) -> Agreement {
        Agreement {
            id: id.into(),
            title: format!("Acuerdo {id}"),
            description: None,
            assignee: assignee.map(str::to_owned),
            due_date: None,
            destination,
            custom_fields: BTreeMap::new(),
        }
    }
    fn asana() -> Destination {
        Destination::Asana {
            space_id: "s".into(),
            project_id: "p".into(),
            section_id: "sec".into(),
        }
    }

    fn accept(agreements: &[Agreement]) -> Vec<AgreementDecision> {
        agreements
            .iter()
            .map(|agreement| AgreementDecision {
                agreement_id: agreement.id.clone(),
                accepted: true,
                agreement: agreement.clone(),
            })
            .collect()
    }

    #[test]
    fn asana_rejects_duplicate_names_and_people_outside_project() {
        let mut db = InMemoryTaskManagers::default();
        db.asana_destinations
            .insert(("s".into(), "p".into(), "sec".into()));
        db.asana_people = vec![
            ("u1".into(), "Ana".into(), "p".into()),
            ("u2".into(), "Ana".into(), "p".into()),
        ];
        let a = agreement("a", asana(), Some("Ana"));
        assert_eq!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Rejected(Rejection::AmbiguousAssignee)
        );
        db.asana_people = vec![("u".into(), "Ana".into(), "other".into())];
        db.reopen("a");
        assert_eq!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Rejected(Rejection::AssigneeOutsideDestination)
        );
    }

    #[test]
    fn trello_archived_exact_list_does_not_fall_back_to_homonym() {
        let mut db = InMemoryTaskManagers::default();
        db.trello_lists
            .insert(("b".into(), "old".into()), ("Backlog".into(), true));
        db.trello_lists
            .insert(("b".into(), "new".into()), ("Backlog".into(), false));
        let a = agreement(
            "t",
            Destination::Trello {
                board_id: "b".into(),
                list_id: "old".into(),
            },
            Some("Pat"),
        );
        assert_eq!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Rejected(Rejection::ArchivedList)
        );
    }

    #[test]
    fn trello_revalidates_exact_list_at_confirmation() {
        let mut db = InMemoryTaskManagers::default();
        db.trello_lists
            .insert(("b".into(), "l".into()), ("Trabajo".into(), false));
        db.trello_lists
            .insert(("b".into(), "other".into()), ("Trabajo".into(), false));
        let a = agreement(
            "t",
            Destination::Trello {
                board_id: "b".into(),
                list_id: "l".into(),
            },
            Some("Pat"),
        );
        assert_eq!(db.preview(&a), Preview::Ready);
        db.trello_lists
            .get_mut(&("b".into(), "l".into()))
            .unwrap()
            .1 = true;
        assert_eq!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Rejected(Rejection::ArchivedList)
        );
    }

    #[test]
    fn clickup_requires_fields_and_keeps_civil_date() {
        let mut db = InMemoryTaskManagers::default();
        db.clickup_required_fields
            .insert("l".into(), ["priority".into()].into());
        let mut a = agreement(
            "c",
            Destination::ClickUp {
                list_id: "l".into(),
            },
            Some("Pat"),
        );
        a.custom_fields.insert("priority".into(), "high".into());
        a.due_date = Some("2026-01-02".into());
        assert!(matches!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Created { .. }
        ));
        assert_eq!(a.due_date.as_deref(), Some("2026-01-02"));
    }

    #[test]
    fn resume_creates_only_explicitly_accepted_agreements() {
        let mut db = InMemoryTaskManagers::default();
        db.asana_destinations
            .insert(("s".into(), "p".into(), "sec".into()));
        db.asana_people.push(("u".into(), "Ana".into(), "p".into()));
        db.fail_next.insert("accepted".into());
        let items = [
            agreement("accepted", asana(), Some("Ana")),
            agreement("rejected", asana(), Some("Ana")),
            agreement("unconfirmed", asana(), Some("Ana")),
        ];
        let decisions = [
            AgreementDecision {
                agreement_id: "accepted".into(),
                accepted: true,
                agreement: items[0].clone(),
            },
            AgreementDecision {
                agreement_id: "rejected".into(),
                accepted: false,
                agreement: items[1].clone(),
            },
        ];
        let outcomes = db.resume(&items, &decisions);
        assert_eq!(outcomes[0], Outcome::Rejected(Rejection::ProviderFailure));
        assert_eq!(outcomes[1], Outcome::Rejected(Rejection::NotApproved));
        assert_eq!(outcomes[2], Outcome::NeedsApproval);
        assert_eq!(db.links().count(), 0);

        db.reopen("accepted");
        assert!(matches!(
            db.resume(
                &items,
                &[
                    AgreementDecision {
                        agreement_id: "accepted".into(),
                        accepted: true,
                        agreement: items[0].clone(),
                    },
                    AgreementDecision {
                        agreement_id: "rejected".into(),
                        accepted: false,
                        agreement: items[1].clone(),
                    },
                ]
            )[0],
            Outcome::Created { .. }
        ));
        assert_eq!(db.links().count(), 1);
    }

    #[test]
    fn changed_agreement_requires_a_new_decision_and_duplicate_decisions_are_ignored() {
        let mut db = InMemoryTaskManagers::default();
        db.asana_destinations
            .insert(("s".into(), "p".into(), "sec".into()));
        db.asana_people.push(("u".into(), "Ana".into(), "p".into()));
        let original = agreement("a", asana(), Some("Ana"));
        let mut changed = original.clone();
        changed.due_date = Some("2026-03-21".into());
        assert_eq!(
            db.resume(
                std::slice::from_ref(&changed),
                &accept(std::slice::from_ref(&original))
            )[0],
            Outcome::NeedsApproval
        );
        assert!(matches!(
            db.resume(
                std::slice::from_ref(&changed),
                &accept(std::slice::from_ref(&changed))
            )[0],
            Outcome::Created { .. }
        ));

        let second = agreement("b", asana(), Some("Ana"));
        let decision = accept(std::slice::from_ref(&second))[0].clone();
        assert_eq!(
            db.resume(&[second], &[decision.clone(), decision])[0],
            Outcome::NeedsApproval
        );
    }

    #[test]
    fn valid_date_checks_month_lengths_and_leap_years() {
        assert!(valid_date("2024-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-02-31"));
        assert!(!valid_date("2026-04-31"));
        assert!(valid_date("2000-02-29"));
        assert!(!valid_date("1900-02-29"));
    }

    #[test]
    fn monday_rechecks_column_identity_name_and_type() {
        let mut db = InMemoryTaskManagers::default();
        db.monday_groups.insert(("b".into(), "g".into()));
        let current = ColumnRef {
            id: "due".into(),
            name: "Fecha".into(),
            kind: ColumnKind::Date,
        };
        db.monday_columns
            .insert(("b".into(), "g".into(), "due".into()), current.clone());
        let a = agreement(
            "m",
            Destination::Monday {
                board_id: "b".into(),
                group_id: "g".into(),
                columns: vec![current],
            },
            Some("Pat"),
        );
        assert!(matches!(
            db.resume(std::slice::from_ref(&a), &accept(std::slice::from_ref(&a)))[0],
            Outcome::Created { .. }
        ));
        db.monday_columns
            .get_mut(&("b".into(), "g".into(), "due".into()))
            .unwrap()
            .name = "Vence".into();
        let stale = agreement(
            "m2",
            Destination::Monday {
                board_id: "b".into(),
                group_id: "g".into(),
                columns: vec![ColumnRef {
                    id: "due".into(),
                    name: "Fecha".into(),
                    kind: ColumnKind::Date,
                }],
            },
            Some("Pat"),
        );
        assert_eq!(
            db.resume(
                std::slice::from_ref(&stale),
                &accept(std::slice::from_ref(&stale))
            )[0],
            Outcome::Rejected(Rejection::StaleColumn("due".into()))
        );
    }

    #[test]
    fn partial_failure_keeps_success_links_and_reopen_is_idempotent() {
        let mut db = InMemoryTaskManagers::default();
        db.asana_destinations
            .insert(("s".into(), "p".into(), "sec".into()));
        db.asana_people.push(("u".into(), "Ana".into(), "p".into()));
        db.fail_next.insert("two".into());
        let items = [
            agreement("one", asana(), Some("Ana")),
            agreement("two", asana(), Some("Ana")),
            agreement("three", asana(), None),
            agreement("four", asana(), Some("Ana")),
        ];
        let first = db.resume(&items, &accept(&items));
        assert!(matches!(first[0], Outcome::Created { .. }));
        assert_eq!(first[1], Outcome::Rejected(Rejection::ProviderFailure));
        assert_eq!(first[2], Outcome::NeedsAssignee);
        assert!(matches!(first[3], Outcome::Created { .. }));
        assert_eq!(db.links().count(), 2);
        db.reopen("two");
        db.reopen("three");
        db.asana_people.push(("v".into(), "Ana".into(), "p".into()));
        let second = db.resume(&items, &accept(&items));
        assert_eq!(second[0], first[0]);
        assert_eq!(second[3], first[3]);
        assert_eq!(second[1], Outcome::Rejected(Rejection::AmbiguousAssignee));
        assert_eq!(second[2], Outcome::NeedsAssignee);
        assert_eq!(db.links().count(), 2);
    }
}
