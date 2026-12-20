//! Contrato local de solo lectura para metadatos sintéticos de reuniones Zoom.
//!
//! `MemoryZoom` no contiene transporte ni configuración de credenciales. La autorización
//! fija cuenta y selección; las referencias opacas solo son válidas dentro de ella.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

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
        formatter
            .debug_struct("MeetingMetadata")
            .field("reference", &self.reference)
            .field("topic", &self.topic)
            .field("start_time", &self.start_time)
            .field("duration_minutes", &self.duration_minutes)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    account: String,
    issuer: u64,
    scope: u64,
    meetings: Vec<MeetingRef>,
}

impl Selection {
    /// Referencias selladas que se emitieron para esta selección.
    pub fn references(&self) -> &[MeetingRef] {
        &self.meetings
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Permissions {
    pub list_meetings: bool,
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
    pub fn select(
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

    pub fn list(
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
    pub fn validate_reference(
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
}
