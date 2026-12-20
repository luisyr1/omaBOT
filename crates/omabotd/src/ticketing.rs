//! Contrato local para proponer incidencias en Jira o Linear.
//!
//! No implementa transporte ni autenticación del proveedor. Sí exige concesión local para
//! cada operación. `MemoryTicketing` sirve como doble determinista hasta que cada proveedor
//! tenga una integración real revisada por separado.
//!
//! El autorizador es interno al crate. Las operaciones exigen una concesión opaca,
//! ligada a la instancia, destino y permiso, y se valida de nuevo en cada llamada.
//!
//! Un consumidor externo no puede emitir concesiones ni fabricarlas:
//!
//! ```compile_fail,E0603
//! use omabotd::ticketing::TicketingAuthorizer;
//! let _ = TicketingAuthorizer::default();
//! ```
//!
//! ```compile_fail,E0603
//! use omabotd::ticketing::{TicketingAuthorizer, TicketPermission};
//! let mut auth = TicketingAuthorizer::default();
//! let _ = auth.authorize(&mut omabotd::ticketing::MemoryTicketing::default(),
//!     &omabotd::ticketing::Destination::Linear { team_id: "equipo-falso".into(), state_id: "nuevo".into() },
//!     TicketPermission::Create);
//! ```
//!
//! ```compile_fail,E0451
//! use omabotd::ticketing::TicketingGrant;
//! let _ = TicketingGrant { instance: 1, nonce: 1 };
//! ```

use std::{
    collections::BTreeMap,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Provider {
    Jira,
    Linear,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CustomerData {
    pub name: Option<String>,
    pub contact: Option<String>,
}

macro_rules! redact_debug {
    ($($type:ty),+ $(,)?) => {$ (
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($type), "([oculto])"))
            }
        }
    )+ };
}
redact_debug!(CustomerData);

#[derive(Clone, Eq, PartialEq)]
pub struct RequestSummary {
    /// Identificador estable de la solicitud original, generado por quien la recibe.
    pub request_id: Option<String>,
    pub title: String,
    pub description: String,
    pub customer: Option<CustomerData>,
    /// Referencia interna a la solicitud original, si el bot aún puede acceder a ella.
    pub source_url: Option<String>,
}
redact_debug!(RequestSummary);

#[derive(Clone, Eq, PartialEq)]
pub struct JiraField {
    pub id: String,
    pub required: bool,
    pub known: bool,
    pub options: Vec<JiraOption>,
}
redact_debug!(JiraField);

#[derive(Clone, Eq, PartialEq)]
pub struct JiraOption {
    pub id: String,
    pub name: String,
}
redact_debug!(JiraOption);

#[derive(Clone, Eq, PartialEq)]
pub struct JiraIssueType {
    pub id: String,
    pub name: String,
    pub fields: Vec<JiraField>,
}
redact_debug!(JiraIssueType);

#[derive(Clone, Eq, PartialEq)]
pub struct JiraProject {
    pub id: String,
    pub name: String,
    pub issue_types: Vec<JiraIssueType>,
}
redact_debug!(JiraProject);

#[derive(Clone, Eq, PartialEq)]
pub struct LinearTeam {
    pub id: String,
    pub name: String,
    pub states: Vec<LinearState>,
}
redact_debug!(LinearTeam);

#[derive(Clone, Eq, PartialEq)]
pub struct LinearState {
    pub id: String,
    pub name: String,
}
redact_debug!(LinearState);

#[derive(Clone, Eq, PartialEq)]
pub enum Destination {
    Jira {
        project_id: String,
        issue_type_id: String,
    },
    Linear {
        team_id: String,
        state_id: String,
    },
}
redact_debug!(Destination);

#[derive(Clone, Eq, PartialEq)]
pub struct IssueDraft {
    pub provider: Provider,
    pub destination: Destination,
    pub summary: RequestSummary,
    /// Campos explícitos; el adaptador no debe inferir valores por nombre visible.
    pub fields: BTreeMap<String, String>,
    pub include_customer: bool,
}
redact_debug!(IssueDraft);

#[derive(Clone, Eq, PartialEq)]
pub struct Preview {
    pub provider: Provider,
    pub destination: Destination,
    pub destination_label: String,
    pub fields: BTreeMap<String, String>,
    pub customer_included: bool,
    pub source_url: Option<String>,
}
redact_debug!(Preview);

#[derive(Clone, Eq, PartialEq)]
pub struct CreatedIssue {
    pub id: String,
    pub url: String,
    pub source_url: Option<String>,
}
redact_debug!(CreatedIssue);

#[derive(Clone, Eq, PartialEq)]
pub struct GraphqlResponse {
    pub id: Option<String>,
    pub errors: Vec<String>,
}
redact_debug!(GraphqlResponse);

#[derive(Clone, Eq, PartialEq)]
pub enum TicketError {
    UnknownProject,
    UnknownIssueType,
    UnknownRequiredField,
    MissingRequiredField,
    InvalidOption,
    UnknownTeam,
    UnknownState,
    ProviderMismatch,
    InvalidGrant,
    MissingRequestId,
    IdempotencyConflict,
    EmptyTitle,
    ResponseLost,
    PartialResponseWithoutId,
}
redact_debug!(TicketError);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CreateFault {
    #[default]
    None,
    LoseResponseAfterCommit,
    GraphqlErrorsWithId,
    GraphqlErrorsWithoutId,
}

/// Contrato mínimo que puede implementar cada proveedor.
///
/// Cada operación valida una concesión local para la instancia, destino y permiso.
/// Esto no sustituye la autenticación que requerirá cada integración real.
pub trait TicketingStore {
    fn preview(&self, grant: &TicketingGrant, draft: &IssueDraft) -> Result<Preview, TicketError>;
    fn create(
        &mut self,
        grant: &TicketingGrant,
        draft: IssueDraft,
    ) -> Result<CreatedIssue, TicketError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TicketPermission {
    Preview,
    Create,
}

/// Concesión opaca emitida solo desde el lado de confianza interno.
pub struct TicketingGrant {
    instance: u64,
    nonce: u64,
}
impl fmt::Debug for TicketingGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TicketingGrant([oculto])")
    }
}

#[derive(Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct TicketingAuthorizer {
    next_nonce: u64,
}
#[cfg_attr(not(test), allow(dead_code))]
impl TicketingAuthorizer {
    pub(crate) fn authorize(
        &mut self,
        store: &mut MemoryTicketing,
        destination: &Destination,
        permission: TicketPermission,
    ) -> TicketingGrant {
        self.next_nonce += 1;
        let nonce = self.next_nonce;
        let scope = destination_key(destination);
        store.grants.insert(nonce, (scope, permission));
        TicketingGrant {
            instance: store.instance,
            nonce,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
enum DestinationKey {
    Jira {
        project_id: String,
        issue_type_id: String,
    },
    Linear {
        team_id: String,
        state_id: String,
    },
}

fn destination_key(destination: &Destination) -> DestinationKey {
    match destination {
        Destination::Jira {
            project_id,
            issue_type_id,
        } => DestinationKey::Jira {
            project_id: project_id.clone(),
            issue_type_id: issue_type_id.clone(),
        },
        Destination::Linear { team_id, state_id } => DestinationKey::Linear {
            team_id: team_id.clone(),
            state_id: state_id.clone(),
        },
    }
}

pub struct MemoryTicketing {
    jira_projects: BTreeMap<String, JiraProject>,
    linear_teams: BTreeMap<String, LinearTeam>,
    created_by_key: BTreeMap<String, StoredCreation>,
    fault: CreateFault,
    next_id: u64,
    instance: u64,
    grants: BTreeMap<u64, (DestinationKey, TicketPermission)>,
}

impl Default for MemoryTicketing {
    fn default() -> Self {
        Self {
            jira_projects: BTreeMap::new(),
            linear_teams: BTreeMap::new(),
            created_by_key: BTreeMap::new(),
            fault: CreateFault::None,
            next_id: 0,
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            grants: BTreeMap::new(),
        }
    }
}
impl fmt::Debug for MemoryTicketing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryTicketing([oculto])")
    }
}

#[derive(Clone)]
struct StoredCreation {
    payload_fingerprint: String,
    issue: CreatedIssue,
}

impl MemoryTicketing {
    pub fn add_jira_project(&mut self, project: JiraProject) {
        self.jira_projects.insert(project.id.clone(), project);
    }

    pub fn add_linear_team(&mut self, team: LinearTeam) {
        self.linear_teams.insert(team.id.clone(), team);
    }

    pub fn inject_fault(&mut self, fault: CreateFault) {
        self.fault = fault;
    }

    pub fn created_count(&self) -> usize {
        self.created_by_key.len()
    }

    fn validate(&self, draft: &IssueDraft) -> Result<String, TicketError> {
        if draft.summary.title.trim().is_empty() {
            return Err(TicketError::EmptyTitle);
        }
        match (&draft.provider, &draft.destination) {
            (
                Provider::Jira,
                Destination::Jira {
                    project_id,
                    issue_type_id,
                },
            ) => {
                let project = self
                    .jira_projects
                    .get(project_id)
                    .ok_or(TicketError::UnknownProject)?;
                let issue_type = project
                    .issue_types
                    .iter()
                    .find(|t| t.id == *issue_type_id)
                    .ok_or(TicketError::UnknownIssueType)?;
                for field in &issue_type.fields {
                    if field.required && !field.known {
                        return Err(TicketError::UnknownRequiredField);
                    }
                    if field.required && !draft.fields.contains_key(&field.id) {
                        return Err(TicketError::MissingRequiredField);
                    }
                    if let Some(value) = draft.fields.get(&field.id)
                        && !field.options.is_empty()
                        && !field.options.iter().any(|option| option.id == *value)
                    {
                        return Err(TicketError::InvalidOption);
                    }
                }
                Ok(format!("{} / {}", project.name, issue_type.name))
            }
            (Provider::Linear, Destination::Linear { team_id, state_id }) => {
                let team = self
                    .linear_teams
                    .get(team_id)
                    .ok_or(TicketError::UnknownTeam)?;
                if !team.states.iter().any(|state| state.id == *state_id) {
                    return Err(TicketError::UnknownState);
                }
                Ok(format!(
                    "{} / {}",
                    team.name,
                    team.states
                        .iter()
                        .find(|s| s.id == *state_id)
                        .map_or("", |s| s.name.as_str())
                ))
            }
            _ => Err(TicketError::ProviderMismatch),
        }
    }

    fn validate_grant(
        &self,
        grant: &TicketingGrant,
        draft: &IssueDraft,
        permission: TicketPermission,
    ) -> Result<(), TicketError> {
        let expected = destination_key(&draft.destination);
        match self.grants.get(&grant.nonce) {
            Some((destination, allowed))
                if grant.instance == self.instance
                    && *allowed == permission
                    && *destination == expected =>
            {
                Ok(())
            }
            _ => Err(TicketError::InvalidGrant),
        }
    }

    fn idempotency_key(draft: &IssueDraft) -> Result<String, TicketError> {
        let request_id = draft
            .summary
            .request_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .ok_or(TicketError::MissingRequestId)?;
        let destination = match &draft.destination {
            Destination::Jira {
                project_id,
                issue_type_id,
            } => format!("jira:{project_id}:{issue_type_id}"),
            Destination::Linear { team_id, state_id } => format!("linear:{team_id}:{state_id}"),
        };
        Ok(format!("{:?}:{destination}:{request_id}", draft.provider))
    }

    fn payload_fingerprint(draft: &IssueDraft) -> String {
        fn push_part(encoded: &mut String, value: &str) {
            encoded.push_str(&value.len().to_string());
            encoded.push(':');
            encoded.push_str(value);
        }

        fn push_optional(encoded: &mut String, value: Option<&str>) {
            match value {
                Some(value) => {
                    encoded.push('1');
                    push_part(encoded, value);
                }
                None => encoded.push('0'),
            }
        }

        let mut encoded = String::new();
        push_part(&mut encoded, &draft.summary.title);
        push_part(&mut encoded, &draft.summary.description);
        match &draft.summary.customer {
            Some(customer) => {
                encoded.push('1');
                push_optional(&mut encoded, customer.name.as_deref());
                push_optional(&mut encoded, customer.contact.as_deref());
            }
            None => encoded.push('0'),
        }
        push_optional(&mut encoded, draft.summary.source_url.as_deref());
        encoded.push(if draft.include_customer { '1' } else { '0' });
        encoded.push_str(&draft.fields.len().to_string());
        encoded.push(':');
        for (key, value) in &draft.fields {
            push_part(&mut encoded, key);
            push_part(&mut encoded, value);
        }
        encoded
    }
}

impl TicketingStore for MemoryTicketing {
    fn preview(&self, grant: &TicketingGrant, draft: &IssueDraft) -> Result<Preview, TicketError> {
        self.validate_grant(grant, draft, TicketPermission::Preview)?;
        let destination_label = self.validate(draft)?;
        let mut fields = draft.fields.clone();
        fields.insert("title".into(), draft.summary.title.clone());
        fields.insert("description".into(), draft.summary.description.clone());
        if draft.include_customer
            && let Some(customer) = &draft.summary.customer
        {
            if let Some(name) = &customer.name {
                fields.insert("customer_name".into(), name.clone());
            }
            if let Some(contact) = &customer.contact {
                fields.insert("customer_contact".into(), contact.clone());
            }
        }
        Ok(Preview {
            provider: draft.provider,
            destination: draft.destination.clone(),
            destination_label,
            fields,
            customer_included: draft.include_customer && draft.summary.customer.is_some(),
            source_url: draft.summary.source_url.clone(),
        })
    }

    fn create(
        &mut self,
        grant: &TicketingGrant,
        draft: IssueDraft,
    ) -> Result<CreatedIssue, TicketError> {
        self.validate_grant(grant, &draft, TicketPermission::Create)?;
        self.validate(&draft)?;
        let key = Self::idempotency_key(&draft)?;
        let payload_fingerprint = Self::payload_fingerprint(&draft);
        if let Some(previous) = self.created_by_key.get(&key) {
            return if previous.payload_fingerprint == payload_fingerprint {
                Ok(previous.issue.clone())
            } else {
                Err(TicketError::IdempotencyConflict)
            };
        }
        self.next_id += 1;
        let id = self.next_id.to_string();
        let created = CreatedIssue {
            id: id.clone(),
            url: match draft.provider {
                Provider::Jira => format!("https://jira.invalid/browse/{id}"),
                Provider::Linear => format!("https://linear.invalid/issue/{id}"),
            },
            source_url: draft.summary.source_url.clone(),
        };
        self.created_by_key.insert(
            key,
            StoredCreation {
                payload_fingerprint,
                issue: created.clone(),
            },
        );
        match std::mem::take(&mut self.fault) {
            CreateFault::LoseResponseAfterCommit => Err(TicketError::ResponseLost),
            CreateFault::GraphqlErrorsWithId => {
                let response = GraphqlResponse {
                    id: Some(created.id.clone()),
                    errors: vec!["partial".into()],
                };
                if response.id.is_some() {
                    Ok(created)
                } else {
                    Err(TicketError::PartialResponseWithoutId)
                }
            }
            CreateFault::GraphqlErrorsWithoutId => {
                let response = GraphqlResponse {
                    id: None,
                    errors: vec!["partial".into()],
                };
                if response.id.is_some() {
                    Ok(created)
                } else {
                    Err(TicketError::PartialResponseWithoutId)
                }
            }
            CreateFault::None => Ok(created),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jira(fields: Vec<JiraField>) -> JiraProject {
        JiraProject {
            id: "p1".into(),
            name: "Proyecto uno".into(),
            issue_types: vec![JiraIssueType {
                id: "bug".into(),
                name: "Error".into(),
                fields,
            }],
        }
    }

    fn draft(provider: Provider, destination: Destination) -> IssueDraft {
        IssueDraft {
            provider,
            destination,
            summary: RequestSummary {
                request_id: Some("request-7".into()),
                title: "Fallo reproducible".into(),
                description: "Pasos sintéticos".into(),
                customer: Some(CustomerData {
                    name: Some("Cliente ficticio".into()),
                    contact: Some("persona@example.invalid".into()),
                }),
                source_url: Some("local://request/7".into()),
            },
            fields: BTreeMap::new(),
            include_customer: false,
        }
    }

    fn jira_store(fields: Vec<JiraField>) -> MemoryTicketing {
        let mut store = MemoryTicketing::default();
        store.add_jira_project(jira(fields));
        store
    }

    fn preview(store: &mut MemoryTicketing, draft: &IssueDraft) -> Result<Preview, TicketError> {
        let mut auth = TicketingAuthorizer::default();
        let grant = auth.authorize(store, &draft.destination, TicketPermission::Preview);
        store.preview(&grant, draft)
    }

    fn create(store: &mut MemoryTicketing, draft: IssueDraft) -> Result<CreatedIssue, TicketError> {
        let mut auth = TicketingAuthorizer::default();
        let grant = auth.authorize(store, &draft.destination, TicketPermission::Create);
        store.create(&grant, draft)
    }

    #[test]
    fn jira_rejects_unknown_required_fields_and_scopes_options_by_project() {
        let mut store = jira_store(vec![JiraField {
            id: "custom".into(),
            required: true,
            known: false,
            options: vec![],
        }]);
        let draft = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "p1".into(),
                issue_type_id: "bug".into(),
            },
        );
        assert_eq!(
            preview(&mut store, &draft),
            Err(TicketError::UnknownRequiredField)
        );

        let field = JiraField {
            id: "priority".into(),
            required: true,
            known: true,
            options: vec![JiraOption {
                id: "p1-high".into(),
                name: "Alta".into(),
            }],
        };
        store = jira_store(vec![field]);
        let mut draft = draft;
        draft.fields.insert("priority".into(), "p2-high".into());
        assert!(matches!(
            preview(&mut store, &draft),
            Err(TicketError::InvalidOption)
        ));
    }

    #[test]
    fn linear_validates_team_and_state_and_partial_graphql_id() {
        let mut store = MemoryTicketing::default();
        store.add_linear_team(LinearTeam {
            id: "team".into(),
            name: "Equipo".into(),
            states: vec![LinearState {
                id: "todo".into(),
                name: "Por hacer".into(),
            }],
        });
        let invalid_draft = draft(
            Provider::Linear,
            Destination::Linear {
                team_id: "team".into(),
                state_id: "wrong".into(),
            },
        );
        assert_eq!(
            preview(&mut store, &invalid_draft),
            Err(TicketError::UnknownState)
        );

        let valid_draft = draft(
            Provider::Linear,
            Destination::Linear {
                team_id: "team".into(),
                state_id: "todo".into(),
            },
        );
        store.inject_fault(CreateFault::GraphqlErrorsWithId);
        assert!(create(&mut store, valid_draft).is_ok());

        let mut draft = draft(
            Provider::Linear,
            Destination::Linear {
                team_id: "team".into(),
                state_id: "todo".into(),
            },
        );
        draft.summary.request_id = Some("request-8".into());
        draft.summary.source_url = Some("local://request/8".into());
        store.inject_fault(CreateFault::GraphqlErrorsWithoutId);
        assert_eq!(
            create(&mut store, draft.clone()),
            Err(TicketError::PartialResponseWithoutId)
        );
        assert_eq!(create(&mut store, draft).unwrap().id, "2");
    }

    #[test]
    fn preview_omits_customer_data_and_resume_after_lost_response_does_not_duplicate() {
        let mut store = jira_store(vec![]);
        let draft = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "p1".into(),
                issue_type_id: "bug".into(),
            },
        );
        let preview = preview(&mut store, &draft).unwrap();
        assert_eq!(preview.destination_label, "Proyecto uno / Error");
        assert!(!preview.customer_included);
        assert!(!preview.fields.contains_key("customer_name"));
        assert_eq!(preview.source_url.as_deref(), Some("local://request/7"));

        store.inject_fault(CreateFault::LoseResponseAfterCommit);
        assert_eq!(
            create(&mut store, draft.clone()),
            Err(TicketError::ResponseLost)
        );
        let resumed = create(&mut store, draft).unwrap();
        assert_eq!(resumed.id, "1");
        assert_eq!(store.created_count(), 1);
    }

    #[test]
    fn idempotency_requires_request_id_and_is_scoped_to_destination() {
        let mut store = jira_store(vec![]);
        let mut first = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "p1".into(),
                issue_type_id: "bug".into(),
            },
        );
        first.summary.request_id = None;
        assert_eq!(
            create(&mut store, first.clone()),
            Err(TicketError::MissingRequestId)
        );

        first.summary.request_id = Some("stable-1".into());
        let created = create(&mut store, first.clone()).unwrap();
        let mut other = first;
        other.destination = Destination::Jira {
            project_id: "p2".into(),
            issue_type_id: "bug".into(),
        };
        store.add_jira_project(JiraProject {
            id: "p2".into(),
            name: "Proyecto dos".into(),
            issue_types: vec![JiraIssueType {
                id: "bug".into(),
                name: "Error".into(),
                fields: vec![],
            }],
        });
        assert_ne!(create(&mut store, other).unwrap().id, created.id);
    }

    #[test]
    fn idempotency_rejects_changed_payload_for_same_request_and_destination() {
        let mut store = jira_store(vec![]);
        let original = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "p1".into(),
                issue_type_id: "bug".into(),
            },
        );
        let created = create(&mut store, original.clone()).unwrap();
        assert_eq!(create(&mut store, original.clone()).unwrap(), created);

        let mut changed = original.clone();
        changed.summary.title = "Contenido distinto".into();
        assert_eq!(
            create(&mut store, changed),
            Err(TicketError::IdempotencyConflict)
        );
        assert_eq!(create(&mut store, original).unwrap(), created);
        assert_eq!(store.created_count(), 1);
    }

    #[test]
    fn grant_rejects_other_instance_and_debug_is_redacted_in_both_modes() {
        let destination = Destination::Jira {
            project_id: "proyecto-centinela".into(),
            issue_type_id: "tipo-centinela".into(),
        };
        let mut first = jira_store(vec![]);
        let mut auth = TicketingAuthorizer::default();
        let grant = auth.authorize(&mut first, &destination, TicketPermission::Preview);
        let other = jira_store(vec![]);
        let request = draft(Provider::Jira, destination.clone());
        assert_eq!(
            other.preview(&grant, &request),
            Err(TicketError::InvalidGrant)
        );
        assert_eq!(
            first.create(&grant, request.clone()),
            Err(TicketError::InvalidGrant)
        );
        let wrong_scope = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "otro-proyecto".into(),
                issue_type_id: "bug".into(),
            },
        );
        assert_eq!(
            first.preview(&grant, &wrong_scope),
            Err(TicketError::InvalidGrant)
        );

        // Los separadores de los IDs no pueden hacer equivalentes dos destinos.
        let collision_grant = auth.authorize(
            &mut first,
            &Destination::Jira {
                project_id: "a:b".into(),
                issue_type_id: "c".into(),
            },
            TicketPermission::Preview,
        );
        let colliding_request = draft(
            Provider::Jira,
            Destination::Jira {
                project_id: "a".into(),
                issue_type_id: "b:c".into(),
            },
        );
        assert_eq!(
            first.preview(&collision_grant, &colliding_request),
            Err(TicketError::InvalidGrant)
        );

        let objects = format!("{:?}\n{:#?}", request, request);
        for sentinel in [
            "Fallo reproducible",
            "Pasos sintéticos",
            "Cliente ficticio",
            "persona@example.invalid",
            "proyecto-centinela",
        ] {
            assert!(!objects.contains(sentinel), "salió {sentinel}: {objects}");
        }
        assert!(objects.contains("IssueDraft([oculto])"), "{objects}");
        let customer = CustomerData {
            name: Some("SENTINEL".into()),
            contact: Some("SENTINEL".into()),
        };
        let summary = RequestSummary {
            request_id: Some("SENTINEL".into()),
            title: "SENTINEL".into(),
            description: "SENTINEL".into(),
            customer: Some(customer.clone()),
            source_url: Some("SENTINEL".into()),
        };
        let field = JiraField {
            id: "SENTINEL".into(),
            required: true,
            known: true,
            options: vec![JiraOption {
                id: "SENTINEL".into(),
                name: "SENTINEL".into(),
            }],
        };
        let issue_type = JiraIssueType {
            id: "SENTINEL".into(),
            name: "SENTINEL".into(),
            fields: vec![field.clone()],
        };
        let project = JiraProject {
            id: "SENTINEL".into(),
            name: "SENTINEL".into(),
            issue_types: vec![issue_type.clone()],
        };
        let team = LinearTeam {
            id: "SENTINEL".into(),
            name: "SENTINEL".into(),
            states: vec![LinearState {
                id: "SENTINEL".into(),
                name: "SENTINEL".into(),
            }],
        };
        let destination = Destination::Linear {
            team_id: "SENTINEL".into(),
            state_id: "SENTINEL".into(),
        };
        let draft = IssueDraft {
            provider: Provider::Linear,
            destination: destination.clone(),
            summary: summary.clone(),
            fields: BTreeMap::from([("SENTINEL".into(), "SENTINEL".into())]),
            include_customer: true,
        };
        let preview = Preview {
            provider: Provider::Linear,
            destination: destination.clone(),
            destination_label: "SENTINEL".into(),
            fields: BTreeMap::from([("SENTINEL".into(), "SENTINEL".into())]),
            customer_included: true,
            source_url: Some("SENTINEL".into()),
        };
        let linear_state = LinearState {
            id: "SENTINEL".into(),
            name: "SENTINEL".into(),
        };
        let mut memory = MemoryTicketing::default();
        memory.add_jira_project(project.clone());
        let values = [
            format!("{:?} {:#?}", customer, customer),
            format!("{:?} {:#?}", summary, summary),
            format!("{:?} {:#?}", field, field),
            format!("{:?} {:#?}", field.options[0], field.options[0]),
            format!("{:?} {:#?}", issue_type, issue_type),
            format!("{:?} {:#?}", project, project),
            format!("{:?} {:#?}", team, team),
            format!("{:?} {:#?}", linear_state, linear_state),
            format!("{:?} {:#?}", destination, destination),
            format!("{:?} {:#?}", draft, draft),
            format!("{:?} {:#?}", preview, preview),
            format!(
                "{:?} {:#?}",
                CreatedIssue {
                    id: "SENTINEL".into(),
                    url: "SENTINEL".into(),
                    source_url: Some("SENTINEL".into())
                },
                CreatedIssue {
                    id: "SENTINEL".into(),
                    url: "SENTINEL".into(),
                    source_url: Some("SENTINEL".into())
                }
            ),
            format!(
                "{:?} {:#?}",
                GraphqlResponse {
                    id: Some("SENTINEL".into()),
                    errors: vec!["SENTINEL".into()]
                },
                GraphqlResponse {
                    id: Some("SENTINEL".into()),
                    errors: vec!["SENTINEL".into()]
                }
            ),
            format!(
                "{:?} {:#?}",
                TicketError::UnknownProject,
                TicketError::UnknownProject
            ),
            format!("{:?} {:#?}", memory, memory),
        ]
        .join("\n");
        assert!(!values.contains("SENTINEL"), "se filtró un dato: {values}");
        let grant_debug = format!("{:?} {:#?}", grant, grant);
        assert!(
            !grant_debug.contains("instance:") && grant_debug.contains("TicketingGrant([oculto])")
        );
    }
}
