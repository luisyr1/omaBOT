//! Contrato local de solo lectura para metadatos sintéticos de reuniones Zoom.
//!
//! `MemoryZoom` no contiene transporte ni configuración de credenciales. La autorización
//! fija cuenta y selección; las referencias opacas solo son válidas dentro de ella.

//! Los consumidores reciben un cliente y una concesión ya emitida. Solo el autorizador
//! interno del crate puede crear selecciones o concesiones.
//!
//! ```compile_fail
//! use omabotd::zoom::Selection;
//! let _ = Selection { account: "cuenta".into(), issuer: 1, scope: 1, meetings: vec![] };
//! ```
//!
//! ```compile_fail
//! use omabotd::zoom::ZoomGrant;
//! let _ = ZoomGrant { issuer: 1, nonce: 1 };
//! ```
//!
//! ```compile_fail
//! use omabotd::zoom::{MemoryZoom, ZoomAuthorizer};
//! let _ = ZoomAuthorizer::new();
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_ISSUER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, PartialEq)]
pub struct MeetingMetadata {
    pub reference: MeetingRef,
    pub topic: String,
    pub start_time: String,
    pub duration_minutes: u16,
}

/// Identificador opaco, distinto de cualquier ID de Zoom.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct MeetingRef(String, u64, u64);

impl MeetingRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Handle local para que un consumidor del doble proponga una reunión sintética.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct MeetingSeed(String, u64);

impl fmt::Debug for MeetingSeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MeetingSeed(<opaca>)")
    }
}

impl fmt::Debug for MeetingRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MeetingRef(<opaca>)")
    }
}

impl fmt::Debug for MeetingMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MeetingMetadata([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Selection {
    account: String,
    issuer: u64,
    scope: u64,
    meetings: Vec<MeetingRef>,
}

impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selection([oculta])")
    }
}

/// Concesión opaca emitida por el autorizador interno.
pub struct ZoomGrant {
    issuer: u64,
    nonce: u64,
}

impl fmt::Debug for ZoomGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZoomGrant([oculta])")
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Permissions {
    list_meetings: bool,
}

impl Selection {
    /// Referencias selladas que se emitieron para esta selección.
    pub fn references(&self) -> &[MeetingRef] {
        &self.meetings
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ZoomError {
    PermissionDenied,
    MeetingOutOfSelection,
    InvalidReference,
}

/// Doble determinista en memoria; los IDs de origen no se exponen como referencias.
pub struct MemoryZoom {
    meetings: BTreeMap<(String, MeetingSeed), MeetingRecord>,
    selected: BTreeMap<(String, MeetingRef), MeetingMetadata>,
    next_reference: u64,
    next_selection: u64,
    issuer: u64,
}

impl fmt::Debug for MemoryZoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryZoom([oculto])")
    }
}

struct GrantScope {
    account: String,
    selection: Selection,
    permissions: Permissions,
}
struct Registry {
    issuer: u64,
    next: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

/// Lado de confianza; no forma parte de la API externa.
pub(crate) struct ZoomAuthorizer {
    registry: Arc<Registry>,
}

impl fmt::Debug for ZoomAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZoomAuthorizer([oculto])")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl ZoomAuthorizer {
    pub(crate) fn new() -> Self {
        Self {
            registry: Arc::new(Registry {
                issuer: NEXT_ISSUER.fetch_add(1, Ordering::Relaxed),
                next: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }
    pub(crate) fn authorize(
        &self,
        memory: &mut MemoryZoom,
        account: &str,
        seeds: &[MeetingSeed],
        permissions: Permissions,
    ) -> Result<(ZoomClient, ZoomGrant), ZoomError> {
        let selection = memory.select(account, seeds.iter().cloned())?;
        let nonce = self.registry.next.fetch_add(1, Ordering::Relaxed);
        self.registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                nonce,
                GrantScope {
                    account: account.into(),
                    selection,
                    permissions,
                },
            );
        Ok((
            ZoomClient {
                registry: Arc::clone(&self.registry),
                memory: Arc::new(Mutex::new(memory.clone_for_client())),
            },
            ZoomGrant {
                issuer: self.registry.issuer,
                nonce,
            },
        ))
    }
}

/// Consumidor de lectura: cada operación vuelve a validar concesión y selección.
pub struct ZoomClient {
    registry: Arc<Registry>,
    memory: Arc<Mutex<MemoryZoom>>,
}

impl ZoomClient {
    pub fn list(
        &self,
        grant: &ZoomGrant,
        account: &str,
    ) -> Result<Vec<MeetingMetadata>, ZoomError> {
        if grant.issuer != self.registry.issuer {
            return Err(ZoomError::InvalidReference);
        }
        let grants = self
            .registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let scope = grants
            .get(&grant.nonce)
            .ok_or(ZoomError::InvalidReference)?;
        if scope.account != account {
            return Err(ZoomError::InvalidReference);
        }
        if !scope.permissions.list_meetings {
            return Err(ZoomError::PermissionDenied);
        }
        self.memory
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .list(&scope.selection, scope.permissions)
    }
}

struct MeetingRecord {
    topic: String,
    start_time: String,
    duration_minutes: u16,
}

impl Default for MemoryZoom {
    fn default() -> Self {
        Self {
            meetings: BTreeMap::new(),
            selected: BTreeMap::new(),
            next_reference: 0,
            next_selection: 0,
            issuer: NEXT_ISSUER.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl MemoryZoom {
    fn clone_for_client(&self) -> Self {
        Self {
            meetings: self
                .meetings
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        MeetingRecord {
                            topic: v.topic.clone(),
                            start_time: v.start_time.clone(),
                            duration_minutes: v.duration_minutes,
                        },
                    )
                })
                .collect(),
            selected: self.selected.clone(),
            next_reference: self.next_reference,
            next_selection: self.next_selection,
            issuer: self.issuer,
        }
    }
    pub fn add_meeting(
        &mut self,
        account: impl Into<String>,
        topic: impl Into<String>,
        start_time: impl Into<String>,
        duration_minutes: u16,
    ) -> MeetingSeed {
        self.next_reference += 1;
        let seed = MeetingSeed(format!("local-{}", self.next_reference), self.issuer);
        let account = account.into();
        let meeting = MeetingRecord {
            topic: topic.into(),
            start_time: start_time.into(),
            duration_minutes,
        };
        self.meetings.insert((account, seed.clone()), meeting);
        seed
    }

    /// Autoriza una selección compuesta por referencias emitidas por este doble y cuenta.
    fn select(
        &mut self,
        account: impl Into<String>,
        meetings: impl IntoIterator<Item = MeetingSeed>,
    ) -> Result<Selection, ZoomError> {
        let account = account.into();
        let seeds: Vec<_> = meetings.into_iter().collect();
        if seeds.iter().any(|seed| {
            seed.1 != self.issuer || !self.meetings.contains_key(&(account.clone(), seed.clone()))
        }) {
            return Err(ZoomError::InvalidReference);
        }
        self.next_selection += 1;
        let scope = self.next_selection;
        let mut references = Vec::with_capacity(seeds.len());
        for seed in seeds {
            let record = self
                .meetings
                .get(&(account.clone(), seed.clone()))
                .ok_or(ZoomError::InvalidReference)?;
            let reference = MeetingRef(format!("{}-selection-{scope}", seed.0), self.issuer, scope);
            let metadata = MeetingMetadata {
                reference: reference.clone(),
                topic: record.topic.clone(),
                start_time: record.start_time.clone(),
                duration_minutes: record.duration_minutes,
            };
            self.selected
                .insert((account.clone(), reference.clone()), metadata);
            references.push(reference);
        }
        Ok(Selection {
            account,
            issuer: self.issuer,
            scope,
            meetings: references,
        })
    }

    fn list(
        &self,
        selection: &Selection,
        permissions: Permissions,
    ) -> Result<Vec<MeetingMetadata>, ZoomError> {
        if !permissions.list_meetings {
            return Err(ZoomError::PermissionDenied);
        }
        if selection.issuer != self.issuer {
            return Err(ZoomError::InvalidReference);
        }
        let mut result = Vec::new();
        for reference in &selection.meetings {
            if reference.1 != self.issuer || reference.2 != selection.scope {
                return Err(ZoomError::InvalidReference);
            }
            let meeting = self
                .selected
                .get(&(selection.account.clone(), reference.clone()))
                .ok_or(ZoomError::MeetingOutOfSelection)?;
            result.push(meeting.clone());
        }
        Ok(result)
    }

    /// Validación explícita de una referencia antes de una operación que la consuma.
    #[cfg(test)]
    fn validate_reference(
        &self,
        selection: &Selection,
        reference: &MeetingRef,
        permissions: Permissions,
    ) -> Result<(), ZoomError> {
        if !permissions.list_meetings {
            return Err(ZoomError::PermissionDenied);
        }
        if !selection.meetings.contains(reference) {
            return Err(ZoomError::InvalidReference);
        }
        if reference.1 != self.issuer || reference.2 != selection.scope {
            return Err(ZoomError::InvalidReference);
        }
        if !self
            .selected
            .contains_key(&(selection.account.clone(), reference.clone()))
        {
            return Err(ZoomError::MeetingOutOfSelection);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow() -> Permissions {
        Permissions {
            list_meetings: true,
        }
    }

    #[test]
    fn lists_only_selected_metadata_and_isolates_account_and_permission() {
        let mut zoom = MemoryZoom::default();
        let selected = zoom.add_meeting("acct-a", "Planificación", "2030-01-02T10:00:00Z", 30);
        let outside = zoom.add_meeting("acct-a", "Fuera", "2030-01-03T10:00:00Z", 60);
        let selection = zoom.select("acct-a", [selected.clone()]).unwrap();
        let outside_selection = zoom.select("acct-a", [outside]).unwrap();
        assert_eq!(
            zoom.list(&selection, allow()).unwrap()[0].topic,
            "Planificación"
        );
        assert_eq!(
            zoom.select("acct-b", [selected.clone()]),
            Err(ZoomError::InvalidReference)
        );
        assert_eq!(
            zoom.list(
                &selection,
                Permissions {
                    list_meetings: false
                }
            ),
            Err(ZoomError::PermissionDenied)
        );
        assert_eq!(
            zoom.validate_reference(&selection, &outside_selection.references()[0], allow()),
            Err(ZoomError::InvalidReference)
        );
    }

    #[test]
    fn rejects_invalid_selection_without_partial_results() {
        let mut zoom = MemoryZoom::default();
        let selected = zoom.add_meeting("acct-a", "A", "2030-01-02T10:00:00Z", 30);
        let selection = zoom.select("acct-a", [selected.clone()]).unwrap();
        assert_eq!(zoom.list(&selection, allow()).unwrap().len(), 1);
        let mut other_double = MemoryZoom::default();
        assert_eq!(
            other_double.select("acct-a", [selected]),
            Err(ZoomError::InvalidReference)
        );
    }

    #[test]
    fn authorized_client_revalidates_scope_and_redacts_debug() {
        let mut memory = MemoryZoom::default();
        let seed = memory.add_meeting("cuenta-ficticia", "TOPIC_SENTINEL", "TIME_SENTINEL", 73);
        let authorizer = ZoomAuthorizer::new();
        let (client, grant) = authorizer
            .authorize(&mut memory, "cuenta-ficticia", &[seed], allow())
            .unwrap();
        assert_eq!(
            client.list(&grant, "otra-cuenta"),
            Err(ZoomError::InvalidReference)
        );
        let selection = authorizer
            .registry
            .grants
            .lock()
            .unwrap()
            .get(&grant.nonce)
            .unwrap()
            .selection
            .clone();
        let output = format!(
            "{grant:?} {:?} {:?} {:?} {:?}",
            authorizer,
            memory,
            selection,
            client.list(&grant, "cuenta-ficticia").unwrap()
        );
        assert!(!output.contains("TOPIC_SENTINEL"));
        assert!(!output.contains("TIME_SENTINEL"));
        assert!(!output.contains("cuenta-ficticia"));
        assert!(!output.contains("73"));
        assert!(!format!("{grant:?}").contains(&grant.nonce.to_string()));
    }

    #[test]
    fn authorized_client_rejects_grant_without_list_permission() {
        let mut memory = MemoryZoom::default();
        let seed = memory.add_meeting("acct", "TOPIC", "TIME", 30);
        let authorizer = ZoomAuthorizer::new();
        let (client, grant) = authorizer
            .authorize(
                &mut memory,
                "acct",
                &[seed],
                Permissions {
                    list_meetings: false,
                },
            )
            .unwrap();
        assert_eq!(
            client.list(&grant, "acct"),
            Err(ZoomError::PermissionDenied)
        );
    }

    #[test]
    fn authorized_client_revalidates_current_permission_on_each_read() {
        let mut memory = MemoryZoom::default();
        let seed = memory.add_meeting("acct", "TOPIC", "TIME", 30);
        let authorizer = ZoomAuthorizer::new();
        let (client, grant) = authorizer
            .authorize(&mut memory, "acct", &[seed], allow())
            .unwrap();

        assert_eq!(client.list(&grant, "acct").unwrap().len(), 1);
        authorizer
            .registry
            .grants
            .lock()
            .unwrap()
            .get_mut(&grant.nonce)
            .unwrap()
            .permissions = Permissions {
            list_meetings: false,
        };

        assert_eq!(
            client.list(&grant, "acct"),
            Err(ZoomError::PermissionDenied)
        );
    }
}
