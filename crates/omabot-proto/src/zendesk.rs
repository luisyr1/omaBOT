//! Contrato preparatorio de lectura local para un futuro conector Zendesk.
//!
//! No implementa API, red ni credenciales. El doble usa datos sintéticos en memoria y
//! excluye siempre las notas internas de las respuestas destinadas al consumidor.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

fn next_instance_id() -> u64 {
    NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

pub type AccountId = String;
pub type TicketId = String;

/// Alcance y permisos solicitados al autorizador para una consulta.
#[derive(Clone, PartialEq, Eq)]
pub struct ZendeskSelection {
    selection_id: String,
    ticket_ids: BTreeSet<TicketId>,
    group_id: String,
    status: String,
    allow_metadata: bool,
    allow_comments: bool,
}

impl fmt::Debug for ZendeskSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZendeskSelection")
            .field("selection_id", &"[redacted]")
            .field("ticket_ids", &"[redacted]")
            .field("group_id", &"[redacted]")
            .field("status", &"[redacted]")
            .field("allow_metadata", &self.allow_metadata)
            .field("allow_comments", &self.allow_comments)
            .finish()
    }
}

/// Concesión opaca creada por el autorizador y validada en cada operación.
#[derive(Clone, PartialEq, Eq)]
pub struct ZendeskGrant {
    account_id: AccountId,
    selection_id: String,
    ticket_ids: BTreeSet<TicketId>,
    group_id: String,
    status: String,
    allow_metadata: bool,
    allow_comments: bool,
    instance_id: u64,
    authorization_id: u64,
}

impl fmt::Debug for ZendeskGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZendeskGrant")
            .field("account_id", &"[redacted]")
            .field("selection_id", &"[redacted]")
            .field("ticket_ids", &"[redacted]")
            .field("group_id", &"[redacted]")
            .field("status", &"[redacted]")
            .field("allow_metadata", &self.allow_metadata)
            .field("allow_comments", &self.allow_comments)
            .finish()
    }
}

/// Referencia opaca a un ticket; el ID interno del proveedor no se expone.
#[derive(Clone, PartialEq, Eq)]
pub struct TicketReference {
    account_id: AccountId,
    selection_id: String,
    ticket_id: TicketId,
    instance_id: u64,
    authorization_id: u64,
}

impl fmt::Debug for TicketReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TicketReference([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PublicComment {
    pub author: String,
    pub body: String,
}

impl fmt::Debug for PublicComment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PublicComment([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TicketSummary {
    pub subject: String,
    pub status: String,
    pub comments: Vec<PublicComment>,
}

impl fmt::Debug for TicketSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TicketSummary([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    MetadataDenied,
    CommentsDenied,
    WrongAccount,
    WrongSelection,
    NotSelected,
    InvalidGrant,
    InvalidReference,
}

/// Interfaz de solo lectura disponible al consumidor.
///
/// ```compile_fail
/// use omabot_proto::zendesk::{InMemoryZendesk, ZendeskAuthorizer, ZendeskSelection};
/// fn consumer() {
///     let mut reader = InMemoryZendesk::new();
///     let selection = ZendeskSelection {
///         selection_id: "selection".into(), ticket_ids: Default::default(),
///         group_id: "group".into(), status: "open".into(),
///         allow_metadata: true, allow_comments: true,
///     };
///     reader.authorize_selection("account".into(), selection);
/// }
/// ```
pub trait ZendeskReader {
    fn list(
        &self,
        account_id: &str,
        grant: &ZendeskGrant,
    ) -> Result<Vec<(TicketSummary, TicketReference)>, ReadError>;
    fn read(
        &self,
        account_id: &str,
        grant: &ZendeskGrant,
        reference: &TicketReference,
    ) -> Result<TicketSummary, ReadError>;
}

/// Lado de autorización, reservado al daemon o al doble local.
#[cfg(test)]
trait ZendeskAuthorizer {
    fn authorize_selection(
        &mut self,
        account_id: AccountId,
        selection: ZendeskSelection,
    ) -> ZendeskGrant;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Comment {
    author: String,
    body: String,
    internal: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct StoredTicket {
    subject: String,
    group_id: String,
    status: String,
    comments: Vec<Comment>,
}

/// Doble determinista, local y de solo lectura durante las operaciones.
pub struct InMemoryZendesk {
    tickets: BTreeMap<(AccountId, TicketId), StoredTicket>,
    grants: BTreeMap<(AccountId, String), ZendeskGrant>,
    instance_id: u64,
    #[cfg(test)]
    next_authorization_id: u64,
}

impl Default for InMemoryZendesk {
    fn default() -> Self {
        Self {
            tickets: BTreeMap::new(),
            grants: BTreeMap::new(),
            instance_id: next_instance_id(),
            #[cfg(test)]
            next_authorization_id: 0,
        }
    }
}

impl Clone for InMemoryZendesk {
    fn clone(&self) -> Self {
        Self {
            tickets: self.tickets.clone(),
            grants: BTreeMap::new(),
            instance_id: next_instance_id(),
            #[cfg(test)]
            next_authorization_id: 0,
        }
    }
}

impl fmt::Debug for InMemoryZendesk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryZendesk")
            .field("ticket_count", &self.tickets.len())
            .field("grant_count", &self.grants.len())
            .finish()
    }
}

impl InMemoryZendesk {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade un ticket sintético antes de las lecturas. El booleano marca nota interna.
    pub fn with_ticket(
        mut self,
        account: impl Into<AccountId>,
        id: impl Into<TicketId>,
        subject: impl Into<String>,
        group_id: impl Into<String>,
        status: impl Into<String>,
        comments: impl IntoIterator<Item = (String, String, bool)>,
    ) -> Self {
        let account = account.into();
        let id = id.into();
        let ticket = StoredTicket {
            subject: subject.into(),
            group_id: group_id.into(),
            status: status.into(),
            comments: comments
                .into_iter()
                .map(|(author, body, internal)| Comment {
                    author,
                    body,
                    internal,
                })
                .collect(),
        };
        self.tickets.insert((account, id), ticket);
        self
    }

    fn summary(ticket: &StoredTicket, grant: &ZendeskGrant) -> TicketSummary {
        TicketSummary {
            subject: ticket.subject.clone(),
            status: ticket.status.clone(),
            comments: if grant.allow_comments {
                ticket
                    .comments
                    .iter()
                    .filter(|c| !c.internal)
                    .map(|c| PublicComment {
                        author: c.author.clone(),
                        body: c.body.clone(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    fn validate(&self, account: &str, grant: &ZendeskGrant) -> Result<(), ReadError> {
        if grant.account_id != account {
            return Err(ReadError::WrongAccount);
        }
        if grant.instance_id != self.instance_id {
            return Err(ReadError::InvalidGrant);
        }
        if self
            .grants
            .get(&(grant.account_id.clone(), grant.selection_id.clone()))
            != Some(grant)
        {
            return Err(ReadError::InvalidGrant);
        }
        Ok(())
    }
}

#[cfg(test)]
impl ZendeskAuthorizer for InMemoryZendesk {
    fn authorize_selection(
        &mut self,
        account_id: AccountId,
        selection: ZendeskSelection,
    ) -> ZendeskGrant {
        self.next_authorization_id = self.next_authorization_id.wrapping_add(1);
        let grant = ZendeskGrant {
            account_id,
            selection_id: selection.selection_id,
            ticket_ids: selection.ticket_ids,
            group_id: selection.group_id,
            status: selection.status,
            allow_metadata: selection.allow_metadata,
            allow_comments: selection.allow_comments,
            instance_id: self.instance_id,
            authorization_id: self.next_authorization_id,
        };
        self.grants.insert(
            (grant.account_id.clone(), grant.selection_id.clone()),
            grant.clone(),
        );
        grant
    }
}

impl ZendeskReader for InMemoryZendesk {
    fn list(
        &self,
        account_id: &str,
        grant: &ZendeskGrant,
    ) -> Result<Vec<(TicketSummary, TicketReference)>, ReadError> {
        self.validate(account_id, grant)?;
        if !grant.allow_metadata {
            return Err(ReadError::MetadataDenied);
        }
        Ok(grant
            .ticket_ids
            .iter()
            .filter_map(|id| {
                let ticket = self.tickets.get(&(account_id.to_owned(), id.clone()))?;
                // Grupo y estado se comprueban antes de devolver cualquier ticket.
                if ticket.group_id != grant.group_id || ticket.status != grant.status {
                    return None;
                }
                Some((
                    Self::summary(ticket, grant),
                    TicketReference {
                        account_id: account_id.to_owned(),
                        selection_id: grant.selection_id.clone(),
                        ticket_id: id.clone(),
                        instance_id: self.instance_id,
                        authorization_id: grant.authorization_id,
                    },
                ))
            })
            .collect())
    }

    fn read(
        &self,
        account_id: &str,
        grant: &ZendeskGrant,
        reference: &TicketReference,
    ) -> Result<TicketSummary, ReadError> {
        self.validate(account_id, grant)?;
        if !grant.allow_metadata {
            return Err(ReadError::MetadataDenied);
        }
        if !grant.allow_comments {
            return Err(ReadError::CommentsDenied);
        }
        if reference.account_id != account_id {
            return Err(ReadError::WrongAccount);
        }
        if reference.selection_id != grant.selection_id {
            return Err(ReadError::WrongSelection);
        }
        if reference.authorization_id != grant.authorization_id {
            return Err(ReadError::InvalidReference);
        }
        if reference.instance_id != self.instance_id {
            return Err(ReadError::InvalidReference);
        }
        if !grant.ticket_ids.contains(&reference.ticket_id) {
            return Err(ReadError::NotSelected);
        }
        let ticket = self
            .tickets
            .get(&(account_id.to_owned(), reference.ticket_id.clone()))
            .ok_or(ReadError::InvalidReference)?;
        if ticket.group_id != grant.group_id || ticket.status != grant.status {
            return Err(ReadError::InvalidReference);
        }
        Ok(Self::summary(ticket, grant))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> InMemoryZendesk {
        InMemoryZendesk::new()
            .with_ticket(
                "acct",
                "TICKET-SECRET-1",
                "SUBJECT-SECRET",
                "soporte",
                "open",
                [
                    ("AUTHOR-SECRET".into(), "BODY-SECRET".into(), false),
                    ("agente".into(), "Nota interna privada".into(), true),
                ],
            )
            .with_ticket(
                "acct",
                "TICKET-SECRET-2",
                "Otro grupo",
                "ventas",
                "open",
                [],
            )
            .with_ticket(
                "acct",
                "TICKET-SECRET-3",
                "Cerrado",
                "soporte",
                "closed",
                [],
            )
    }

    fn grant(
        s: &mut InMemoryZendesk,
        tickets: &[&str],
        metadata: bool,
        comments: bool,
    ) -> ZendeskGrant {
        s.authorize_selection(
            "acct".into(),
            ZendeskSelection {
                selection_id: "sel".into(),
                ticket_ids: tickets.iter().map(|s| (*s).into()).collect(),
                group_id: "soporte".into(),
                status: "open".into(),
                allow_metadata: metadata,
                allow_comments: comments,
            },
        )
    }

    #[test]
    fn solo_lista_alcance_grupo_estado_y_notas_publicas() {
        let mut s = fixture();
        let g = grant(
            &mut s,
            &["TICKET-SECRET-1", "TICKET-SECRET-2", "TICKET-SECRET-3"],
            true,
            true,
        );
        let rows = s.list("acct", &g).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.comments.len(), 1);
        assert_eq!(rows[0].0.comments[0].body, "BODY-SECRET");
        assert!(!format!("{:?}", rows).contains("TICKET-SECRET"));
        let debug = format!("{:?}", rows);
        assert!(!debug.contains("Nota interna"));
        assert!(!debug.contains("SUBJECT-SECRET"));
        assert!(!debug.contains("AUTHOR-SECRET"));
        assert!(!debug.contains("BODY-SECRET"));
    }

    #[test]
    fn concesion_alterada_no_emitida_sustituida_y_permiso_se_revalidan() {
        let mut s = fixture();
        let g = grant(&mut s, &["TICKET-SECRET-1"], true, true);
        let rows = s.list("acct", &g).unwrap();
        let mut altered = g.clone();
        altered.ticket_ids.insert("TICKET-SECRET-2".into());
        assert_eq!(s.list("acct", &altered), Err(ReadError::InvalidGrant));
        let forged = ZendeskGrant {
            account_id: "acct".into(),
            selection_id: "fake".into(),
            ticket_ids: BTreeSet::new(),
            group_id: "soporte".into(),
            status: "open".into(),
            allow_metadata: true,
            allow_comments: true,
            instance_id: u64::MAX,
            authorization_id: u64::MAX,
        };
        assert_eq!(s.list("acct", &forged), Err(ReadError::InvalidGrant));
        let denied = s.authorize_selection(
            "acct".into(),
            ZendeskSelection {
                selection_id: "sel-denied".into(),
                ticket_ids: ["TICKET-SECRET-1".into()].into_iter().collect(),
                group_id: "soporte".into(),
                status: "open".into(),
                allow_metadata: true,
                allow_comments: false,
            },
        );
        assert_eq!(
            s.read("acct", &denied, &rows[0].1),
            Err(ReadError::CommentsDenied)
        );
        assert_eq!(s.read("acct", &g, &rows[0].1).unwrap().comments.len(), 1);
        let replacement = grant(&mut s, &["TICKET-SECRET-2"], true, true);
        assert_eq!(s.list("acct", &g), Err(ReadError::InvalidGrant));
        assert_eq!(s.list("acct", &replacement).unwrap().len(), 0);
    }

    #[test]
    fn concesiones_y_referencias_quedan_aisladas_por_instancia_y_clon() {
        let mut first = fixture();
        let first_grant = grant(&mut first, &["TICKET-SECRET-1"], true, true);
        let first_reference = first.list("acct", &first_grant).unwrap()[0].1.clone();

        let mut second = InMemoryZendesk::new().with_ticket(
            "acct",
            "TICKET-SECRET-1",
            "Contenido segundo",
            "soporte",
            "open",
            [],
        );
        let second_grant = grant(&mut second, &["TICKET-SECRET-1"], true, true);
        assert_eq!(
            second.list("acct", &first_grant),
            Err(ReadError::InvalidGrant)
        );
        assert_eq!(
            second.read("acct", &second_grant, &first_reference),
            Err(ReadError::InvalidReference)
        );

        let mut cloned = first.clone();
        let cloned_grant = grant(&mut cloned, &["TICKET-SECRET-1"], true, true);
        assert_eq!(
            cloned.list("acct", &first_grant),
            Err(ReadError::InvalidGrant)
        );
        assert_eq!(
            cloned.read("acct", &cloned_grant, &first_reference),
            Err(ReadError::InvalidReference)
        );
    }

    #[test]
    fn cuenta_seleccion_y_debug_no_filtran_ids_internos() {
        let mut s = InMemoryZendesk::new().with_ticket(
            "ACCOUNT-SECRET",
            "TICKET-SECRET-1",
            "SUBJECT-SECRET",
            "GROUP-SECRET",
            "open",
            [("AUTHOR-SECRET".into(), "BODY-SECRET".into(), false)],
        );
        let selection = ZendeskSelection {
            selection_id: "SELECTION-SECRET".into(),
            ticket_ids: ["TICKET-SECRET-1".into()].into_iter().collect(),
            group_id: "GROUP-SECRET".into(),
            status: "open".into(),
            allow_metadata: true,
            allow_comments: true,
        };
        let selection_debug = format!("{selection:?}");
        assert!(!selection_debug.contains("TICKET-SECRET-1"));
        assert!(!selection_debug.contains("GROUP-SECRET"));
        let g = s.authorize_selection("ACCOUNT-SECRET".into(), selection);
        let grant_debug = format!("{g:?}");
        for secret in ["ACCOUNT-SECRET", "SELECTION-SECRET", "open"] {
            assert!(!grant_debug.contains(secret));
        }
        assert!(!selection_debug.contains("SELECTION-SECRET"));
        assert!(!selection_debug.contains("open"));
        let rows = s.list("ACCOUNT-SECRET", &g).unwrap();
        assert_eq!(rows.len(), 1);
        let read = s.read("ACCOUNT-SECRET", &g, &rows[0].1).unwrap();
        let summary_debug = format!("{read:?}");
        for secret in ["SUBJECT-SECRET", "AUTHOR-SECRET", "BODY-SECRET"] {
            assert!(!summary_debug.contains(secret));
        }
        assert_eq!(format!("{:?}", rows[0].1), "TicketReference([redacted])");
        assert!(!format!("{s:?}").contains("TICKET-SECRET"));
        assert!(!format!("{g:?}").contains("TICKET-SECRET"));
        let other = s.authorize_selection(
            "other".into(),
            ZendeskSelection {
                selection_id: "sel".into(),
                ticket_ids: BTreeSet::new(),
                group_id: "soporte".into(),
                status: "open".into(),
                allow_metadata: true,
                allow_comments: true,
            },
        );
        assert_eq!(s.list("other", &other).unwrap().len(), 0);
        assert_eq!(
            s.read("acct", &other, &rows[0].1),
            Err(ReadError::WrongAccount)
        );
    }
}
