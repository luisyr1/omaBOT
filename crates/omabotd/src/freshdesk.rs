//! Contrato local de solo lectura para Freshdesk (#961).
//!
//! No integra la API, red ni credenciales. El lector está separado del autorizador; el doble
//! determinista solo devuelve metadatos sintéticos y valida cada concesión antes de leer.
//!
//! Límite de confianza: el dueño del doble configura cuentas, selecciones autorizadas y tickets
//! con [`FreshdeskDoubleBuilder`] y después entrega solo un [`FreshdeskDouble`]. Ese tipo no
//! tiene métodos para ampliar ámbitos ni sembrar tickets, así que el consumidor solo puede
//! pedir concesiones para lo que el dueño autorizó.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    ReadTickets,
    WriteTickets,
}

#[derive(Clone, Eq, PartialEq)]
pub struct FreshdeskGrant {
    instance: u64,
    account: String,
    selection: String,
    permission: Permission,
    nonce: u64,
}

impl fmt::Debug for FreshdeskGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FreshdeskGrant([oculta])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct TicketRef(String);

impl fmt::Debug for TicketRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TicketRef([opaca])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum ConversationPart {
    AgentReply { text: String },
    PrivateNote { text: String },
    RequesterMessage { text: String },
}
impl fmt::Debug for ConversationPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AgentReply { .. } => f.write_str("AgentReply([redacted])"),
            Self::PrivateNote { .. } => f.write_str("PrivateNote([redacted])"),
            Self::RequesterMessage { .. } => f.write_str("RequesterMessage([redacted])"),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Ticket {
    pub reference: TicketRef,
    pub status: String,
    pub source: String,
    pub age_minutes: Option<u64>,
    pub service_deadline: Option<String>,
    pub parts: Vec<ConversationPart>,
}
impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket")
            .field("reference", &"[redacted]")
            .field("status", &"[redacted]")
            .field("source", &"[redacted]")
            .field("age_minutes", &"[redacted]")
            .field("service_deadline", &"[redacted]")
            .field("parts", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FreshdeskError {
    InvalidGrant,
    /// La cuenta o la selección no están autorizadas previamente en el doble.
    GrantRejected,
    OutOfScope,
    NotFound,
}

/// Lector de metadatos autorizado; no ofrece operaciones de escritura.
pub trait FreshdeskReader {
    fn list(&self, grant: &FreshdeskGrant) -> Result<Vec<Ticket>, FreshdeskError>;
    fn conversation(
        &self,
        grant: &FreshdeskGrant,
        ticket: &TicketRef,
    ) -> Result<Vec<ConversationPart>, FreshdeskError>;
}

/// Autoriza explícitamente una cuenta y selección para lectura.
pub trait FreshdeskAuthorizer {
    fn authorize(
        &self,
        account: &str,
        selection: &str,
        permission: Permission,
    ) -> Result<FreshdeskGrant, FreshdeskError>;
}

/// Configuración del doble, solo para el dueño. No implementa lectura ni autorización:
/// se convierte en [`FreshdeskDouble`] con [`FreshdeskDoubleBuilder::build`].
#[derive(Default)]
pub struct FreshdeskDoubleBuilder {
    authorized: BTreeSet<(String, String)>,
    tickets: BTreeMap<(String, String, String), Vec<ConversationPart>>,
}

impl FreshdeskDoubleBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Autoriza una cuenta y selección en el doble, sin tickets.
    pub fn allow_scope(&mut self, account: impl Into<String>, selection: impl Into<String>) {
        self.authorized.insert((account.into(), selection.into()));
    }

    /// Añade una conversación ficticia a una selección; el ID del proveedor queda interno.
    /// Autoriza también la cuenta y la selección en el doble.
    pub fn insert_ticket(
        &mut self,
        account: impl Into<String>,
        selection: impl Into<String>,
        provider_id: impl Into<String>,
        parts: Vec<ConversationPart>,
    ) {
        let account = account.into();
        let selection = selection.into();
        self.authorized.insert((account.clone(), selection.clone()));
        self.tickets
            .insert((account, selection, provider_id.into()), parts);
    }

    /// Entrega el doble al consumidor. Desde aquí no hay métodos para ampliar ámbitos.
    pub fn build(self) -> FreshdeskDouble {
        FreshdeskDouble {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            next_nonce: AtomicU64::new(1),
            grants: Default::default(),
            references: Default::default(),
            authorized: self.authorized,
            tickets: self.tickets,
        }
    }
}

/// Doble local sintético que ve el consumidor. Solo autoriza pares que el dueño configuró y
/// contrasta cada concesión emitida en cada lectura.
pub struct FreshdeskDouble {
    instance: u64,
    next_nonce: AtomicU64,
    grants: std::sync::Mutex<BTreeMap<u64, (String, String, Permission)>>,
    references: std::sync::Mutex<BTreeMap<String, (u64, String, String, String)>>,
    authorized: BTreeSet<(String, String)>,
    tickets: BTreeMap<(String, String, String), Vec<ConversationPart>>,
}

impl FreshdeskDouble {
    fn validate(&self, grant: &FreshdeskGrant) -> Result<(), FreshdeskError> {
        if grant.instance != self.instance
            || grant.permission != Permission::ReadTickets
            || self
                .grants
                .lock()
                .map_err(|_| FreshdeskError::InvalidGrant)?
                .get(&grant.nonce)
                != Some(&(
                    grant.account.clone(),
                    grant.selection.clone(),
                    grant.permission,
                ))
        {
            return Err(FreshdeskError::InvalidGrant);
        }
        Ok(())
    }
}

impl FreshdeskAuthorizer for FreshdeskDouble {
    fn authorize(
        &self,
        account: &str,
        selection: &str,
        permission: Permission,
    ) -> Result<FreshdeskGrant, FreshdeskError> {
        if account.is_empty() || selection.is_empty() || permission != Permission::ReadTickets {
            return Err(FreshdeskError::OutOfScope);
        }
        if !self
            .authorized
            .contains(&(account.to_string(), selection.to_string()))
        {
            // Se rechaza antes de reservar nonce o guardar concesión: sin efectos.
            return Err(FreshdeskError::GrantRejected);
        }
        let nonce = self.next_nonce.fetch_add(1, Ordering::Relaxed);
        let grant = FreshdeskGrant {
            instance: self.instance,
            account: account.into(),
            selection: selection.into(),
            permission,
            nonce,
        };
        self.grants
            .lock()
            .map_err(|_| FreshdeskError::InvalidGrant)?
            .insert(nonce, (account.into(), selection.into(), permission));
        Ok(grant)
    }
}

impl FreshdeskReader for FreshdeskDouble {
    fn list(&self, grant: &FreshdeskGrant) -> Result<Vec<Ticket>, FreshdeskError> {
        self.validate(grant)?;
        let mut references = self
            .references
            .lock()
            .map_err(|_| FreshdeskError::InvalidGrant)?;
        Ok(self
            .tickets
            .iter()
            .filter(|((account, selection, _), _)| {
                account == &grant.account && selection == &grant.selection
            })
            .map(|((account, selection, id), parts)| {
                let handle = format!("ref-{}-{}", grant.nonce, references.len() + 1);
                references.insert(
                    handle.clone(),
                    (grant.nonce, account.clone(), selection.clone(), id.clone()),
                );
                Ticket {
                    reference: TicketRef(handle),
                    status: "open".into(),
                    source: "Freshdesk local ficticio".into(),
                    age_minutes: Some(30),
                    service_deadline: None,
                    parts: parts.clone(),
                }
            })
            .collect())
    }
    fn conversation(
        &self,
        grant: &FreshdeskGrant,
        ticket: &TicketRef,
    ) -> Result<Vec<ConversationPart>, FreshdeskError> {
        self.validate(grant)?;
        let references = self
            .references
            .lock()
            .map_err(|_| FreshdeskError::InvalidGrant)?;
        let (nonce, account, selection, id) = references
            .get(&ticket.0)
            .ok_or(FreshdeskError::OutOfScope)?;
        if *nonce != grant.nonce || account != &grant.account || selection != &grant.selection {
            return Err(FreshdeskError::OutOfScope);
        }
        self.tickets
            .get(&(account.clone(), selection.clone(), id.clone()))
            .cloned()
            .ok_or(FreshdeskError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_ticket_and_conversation_sentinels() {
        let dump = format!(
            "{:?}",
            Ticket {
                reference: TicketRef("ticket-sentinel".into()),
                status: "status-sentinel".into(),
                source: "source-sentinel".into(),
                age_minutes: Some(12),
                service_deadline: Some("deadline-sentinel".into()),
                parts: vec![ConversationPart::PrivateNote {
                    text: "note-sentinel".into()
                }]
            }
        );
        for sentinel in [
            "ticket-sentinel",
            "status-sentinel",
            "source-sentinel",
            "deadline-sentinel",
            "note-sentinel",
        ] {
            assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
        }
    }

    #[test]
    fn grants_are_issued_and_checked_per_instance_and_selection() {
        let mut setup = FreshdeskDoubleBuilder::new();
        setup.insert_ticket(
            "cuenta",
            "cola-elegida",
            "provider-secret-42",
            vec![ConversationPart::PrivateNote {
                text: "interno".into(),
            }],
        );
        // Un doble sin "otra-cola" autorizada rechaza esa selección sin efectos.
        let limited = {
            let mut s = FreshdeskDoubleBuilder::new();
            s.insert_ticket("cuenta", "cola-elegida", "provider-secret-42", vec![]);
            s.build()
        };
        assert_eq!(
            limited.authorize("cuenta", "otra-cola", Permission::ReadTickets),
            Err(FreshdeskError::GrantRejected),
            "una selección no autorizada no genera concesión"
        );
        setup.allow_scope("cuenta", "otra-cola");
        let reader = setup.build();
        let grant = reader
            .authorize("cuenta", "cola-elegida", Permission::ReadTickets)
            .unwrap();
        let ticket = reader.list(&grant).unwrap().remove(0);
        assert_eq!(
            reader
                .conversation(&grant, &ticket.reference)
                .unwrap()
                .len(),
            1
        );
        let other_selection = reader
            .authorize("cuenta", "otra-cola", Permission::ReadTickets)
            .unwrap();
        assert!(reader.list(&other_selection).unwrap().is_empty());
        assert_eq!(
            reader.conversation(&other_selection, &ticket.reference),
            Err(FreshdeskError::OutOfScope)
        );
        assert_eq!(
            reader.conversation(&grant, &TicketRef("fabricada".into())),
            Err(FreshdeskError::OutOfScope)
        );
        let mut changed = grant.clone();
        changed.selection = "otra-cola".into();
        assert_eq!(reader.list(&changed), Err(FreshdeskError::InvalidGrant));
        let mut fabricated = grant.clone();
        fabricated.nonce = u64::MAX;
        assert_eq!(reader.list(&fabricated), Err(FreshdeskError::InvalidGrant));
        let mut wrong_permission = grant.clone();
        wrong_permission.permission = Permission::WriteTickets;
        assert_eq!(
            reader.list(&wrong_permission),
            Err(FreshdeskError::InvalidGrant)
        );
        let other = FreshdeskDoubleBuilder::new().build();
        assert_eq!(other.list(&grant), Err(FreshdeskError::InvalidGrant));
        assert_eq!(
            reader.tickets.len(),
            1,
            "las lecturas rechazadas no alteran recursos"
        );
        assert!(!format!("{ticket:?}").contains("provider-secret-42"));
        assert!(!format!("{grant:?}").contains("cuenta"));
    }
}
