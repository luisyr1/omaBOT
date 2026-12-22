//! Contrato local para consultar disponibilidad, proponer y escribir eventos de calendario.
//!
//! Este módulo no implementa CalDAV ni analiza iCalendar. `MemoryCalendar` es un doble
//! determinista para fijar el contrato antes de añadir transporte y autenticación reales.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Instante UTC en segundos desde el epoch. Los rangos son semiabiertos `[start, end)`.
pub type Instant = i64;
/// Horizonte máximo aceptado tanto para consultas como para un evento individual.
pub const MAX_CALENDAR_HORIZON_SECONDS: i64 = 366 * 86_400;
/// Límite defensivo de ocurrencias expandidas en una consulta.
pub const MAX_OCCURRENCES: usize = 512;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimeRange {
    pub start: Instant,
    pub end: Instant,
}

impl TimeRange {
    fn validate(&self) -> Result<i64, CalendarError> {
        let duration = self
            .end
            .checked_sub(self.start)
            .ok_or(CalendarError::ArithmeticOverflow)?;
        if duration <= 0 {
            return Err(CalendarError::InvalidRange);
        }
        if duration > MAX_CALENDAR_HORIZON_SECONDS {
            return Err(CalendarError::RangeTooWide);
        }
        Ok(duration)
    }
    fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub time_zone: String,
    pub writable: bool,
}
impl fmt::Debug for Calendar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Calendar")
            .field("id", &"[redacted]")
            .field("name", &"[redacted]")
            .field("time_zone", &"[redacted]")
            .field("writable", &self.writable)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Event {
    pub uid: String,
    pub calendar_id: String,
    pub title: String,
    pub range: TimeRange,
    /// Zona IANA conservada para que el adaptador real pueda resolver cambios horarios.
    pub time_zone: String,
    pub privacy: Privacy,
    pub recurrence: Option<Recurrence>,
    /// Inicio local de una ocurrencia que sustituye o cancela una repetición.
    pub exceptions: Vec<OccurrenceException>,
    pub etag: String,
}
impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Event")
            .field("uid", &"[redacted]")
            .field("calendar_id", &"[redacted]")
            .field("title", &"[redacted]")
            .field("range", &"[redacted]")
            .field("time_zone", &"[redacted]")
            .field("privacy", &"[redacted]")
            .field("recurrence", &"[redacted]")
            .field("exceptions", &"[redacted]")
            .field("etag", &"[redacted]")
            .finish()
    }
}

/// Snapshot completo de una lectura remota, incluido el caso de UID aún inexistente.
/// Sus campos privados impiden construir una autorización solo a partir de un ETag.
#[derive(Clone, Eq, PartialEq)]
pub struct EventSnapshot {
    calendar_id: String,
    uid: String,
    event: Option<Event>,
}
impl fmt::Debug for EventSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EventSnapshot([redacted])")
    }
}

impl EventSnapshot {
    pub fn event(&self) -> Option<&Event> {
        self.event.as_ref()
    }

    pub fn matches_draft(&self, draft: &EventDraft) -> bool {
        self.event.as_ref().is_some_and(|event| {
            event.calendar_id == draft.calendar_id
                && event.uid == draft.uid
                && event.title == draft.title
                && event.range == draft.range
                && event.time_zone == draft.time_zone
                && event.recurrence == draft.recurrence
                && event.privacy == Privacy::Public
                && event.exceptions.is_empty()
        })
    }
}

/// Propuesta de escritura ligada al snapshot leído al crearla o conciliar un conflicto.
#[derive(Clone, Eq, PartialEq)]
pub struct CalendarProposal {
    draft: EventDraft,
    expected_snapshot: EventSnapshot,
}
impl fmt::Debug for CalendarProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CalendarProposal([redacted])")
    }
}

impl CalendarProposal {
    pub fn draft(&self) -> &EventDraft {
        &self.draft
    }

    pub fn expected_snapshot(&self) -> &EventSnapshot {
        &self.expected_snapshot
    }
}

/// Decisión que la persona toma después de comparar el evento externo con la propuesta.
#[derive(Clone, Eq, PartialEq)]
pub enum ConflictResolution {
    KeepProposal,
    ReplaceProposal(EventDraft),
}
impl fmt::Debug for ConflictResolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeepProposal => f.write_str("KeepProposal"),
            Self::ReplaceProposal(_) => f.write_str("ReplaceProposal([redacted])"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Privacy {
    Public,
    Private,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recurrence {
    pub frequency: Frequency,
    pub interval: u32,
    pub count: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Frequency {
    Daily,
    Weekly,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OccurrenceException {
    pub original_start: Instant,
    /// `None` cancela la ocurrencia; `Some` la mueve a otro intervalo.
    pub replacement: Option<TimeRange>,
}

#[derive(Clone, Eq, PartialEq)]
pub struct BusyPeriod {
    pub calendar_id: String,
    pub range: TimeRange,
    /// Los títulos y detalles privados nunca se incluyen en una respuesta de disponibilidad.
    pub title: Option<String>,
}
impl fmt::Debug for BusyPeriod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusyPeriod")
            .field("calendar_id", &"[redacted]")
            .field("range", &"[redacted]")
            .field("title", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Availability {
    pub busy: Vec<BusyPeriod>,
    pub unknown_calendars: Vec<String>,
}
impl fmt::Debug for Availability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Availability([redacted])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct EventDraft {
    pub calendar_id: String,
    pub uid: String,
    pub title: String,
    pub range: TimeRange,
    pub time_zone: String,
    pub recurrence: Option<Recurrence>,
    pub target: DraftTarget,
}
impl fmt::Debug for EventDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventDraft")
            .field("calendar_id", &"[redacted]")
            .field("uid", &"[redacted]")
            .field("title", &"[redacted]")
            .field("range", &"[redacted]")
            .field("time_zone", &"[redacted]")
            .field("recurrence", &"[redacted]")
            .field("target", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftTarget {
    Series,
    Occurrence { original_start: Instant },
}

/// Aprobación explícita de una persona, vinculada a una propuesta concreta.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteAuthorization {
    proposal: CalendarProposal,
    approved: bool,
}

impl WriteAuthorization {
    /// La autorización hereda el snapshot inmutable de la propuesta.
    pub fn approve(proposal: &CalendarProposal, explicit: bool) -> Option<Self> {
        (explicit && validate_draft(&proposal.draft).is_ok()).then(|| Self {
            proposal: proposal.clone(),
            approved: true,
        })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum CalendarError {
    InvalidRange,
    RangeTooWide,
    TooManyOccurrences,
    InvalidRecurrence,
    ArithmeticOverflow,
    UnknownCalendar(String),
    InaccessibleCalendar(String),
    ReadOnlyCalendar(String),
    MissingAuthorization,
    StaleAuthorization,
    PreconditionFailed { current_etag: String },
    ConflictNotChanged,
    ConflictRequiresReview,
    ResponseLost,
}
impl fmt::Debug for CalendarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // El tipo de error sí se ve, para poder diagnosticar; el calendario y el etag, no.
        f.write_str(match self {
            Self::InvalidRange => "InvalidRange",
            Self::RangeTooWide => "RangeTooWide",
            Self::TooManyOccurrences => "TooManyOccurrences",
            Self::InvalidRecurrence => "InvalidRecurrence",
            Self::ArithmeticOverflow => "ArithmeticOverflow",
            Self::UnknownCalendar(_) => "UnknownCalendar([redacted])",
            Self::InaccessibleCalendar(_) => "InaccessibleCalendar([redacted])",
            Self::ReadOnlyCalendar(_) => "ReadOnlyCalendar([redacted])",
            Self::MissingAuthorization => "MissingAuthorization",
            Self::StaleAuthorization => "StaleAuthorization",
            Self::PreconditionFailed { .. } => "PreconditionFailed([redacted])",
            Self::ConflictNotChanged => "ConflictNotChanged",
            Self::ConflictRequiresReview => "ConflictRequiresReview",
            Self::ResponseLost => "ResponseLost",
        })
    }
}

/// Lectura y escritura están separadas; proponer un borrador no invoca este trait.
pub trait CalendarStore {
    fn read_event(&self, calendar_id: &str, uid: &str) -> Result<EventSnapshot, CalendarError>;
    fn propose(&self, draft: EventDraft) -> Result<CalendarProposal, CalendarError>;
    fn review_conflict(
        &mut self,
        proposal: &CalendarProposal,
        reviewed_snapshot: &EventSnapshot,
        resolution: ConflictResolution,
    ) -> Result<CalendarProposal, CalendarError>;
    fn availability(
        &self,
        range: &TimeRange,
        calendars: &[String],
    ) -> Result<Availability, CalendarError>;
    fn write(
        &mut self,
        proposal: &CalendarProposal,
        authorization: &WriteAuthorization,
    ) -> Result<String, CalendarError>;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WriteFault {
    #[default]
    None,
    PreconditionFailed,
    LoseResponseAfterCommit,
}

/// Doble en memoria. Modela fallos de lectura, ETag y pérdida de respuesta tras confirmar.
#[derive(Default)]
pub struct MemoryCalendar {
    calendars: BTreeMap<String, Calendar>,
    events: BTreeMap<String, Event>,
    inaccessible: BTreeSet<String>,
    writes: usize,
    next_fault: WriteFault,
    pending_conflicts: BTreeMap<String, EventSnapshot>,
}

impl MemoryCalendar {
    pub fn add_calendar(&mut self, calendar: Calendar) {
        self.calendars.insert(calendar.id.clone(), calendar);
    }
    pub fn add_event(&mut self, event: Event) -> Result<(), CalendarError> {
        validate_event(&event)?;
        self.events.insert(event.uid.clone(), event);
        Ok(())
    }
    pub fn set_inaccessible(&mut self, id: impl Into<String>) {
        self.inaccessible.insert(id.into());
    }
    pub fn inject_write_fault(&mut self, fault: WriteFault) {
        self.next_fault = fault;
    }
    pub fn write_count(&self) -> usize {
        self.writes
    }
    pub fn event(&self, uid: &str) -> Option<&Event> {
        self.events.get(uid)
    }

    /// Relee el estado completo asociado a calendario y UID.
    pub fn read_event(&self, calendar_id: &str, uid: &str) -> Result<EventSnapshot, CalendarError> {
        let calendar = self
            .calendars
            .get(calendar_id)
            .ok_or_else(|| CalendarError::UnknownCalendar(calendar_id.to_owned()))?;
        if self.inaccessible.contains(calendar_id) {
            return Err(CalendarError::InaccessibleCalendar(calendar_id.to_owned()));
        }
        let event = self
            .events
            .get(uid)
            .filter(|event| event.calendar_id == calendar.id)
            .cloned();
        Ok(EventSnapshot {
            calendar_id: calendar_id.to_owned(),
            uid: uid.to_owned(),
            event,
        })
    }

    pub fn propose(&self, draft: EventDraft) -> Result<CalendarProposal, CalendarError> {
        validate_draft(&draft)?;
        if self.pending_conflicts.contains_key(&draft.uid) {
            return Err(CalendarError::ConflictRequiresReview);
        }
        let calendar = self
            .calendars
            .get(&draft.calendar_id)
            .ok_or_else(|| CalendarError::UnknownCalendar(draft.calendar_id.clone()))?;
        if self.inaccessible.contains(&calendar.id) {
            return Err(CalendarError::InaccessibleCalendar(calendar.id.clone()));
        }
        let expected_snapshot = self.read_event(&draft.calendar_id, &draft.uid)?;
        Ok(CalendarProposal {
            draft,
            expected_snapshot,
        })
    }

    /// Conciliar requiere una lectura fresca y una decisión explícita sobre el borrador.
    pub fn review_conflict(
        &mut self,
        proposal: &CalendarProposal,
        reviewed_snapshot: &EventSnapshot,
        resolution: ConflictResolution,
    ) -> Result<CalendarProposal, CalendarError> {
        if reviewed_snapshot.calendar_id != proposal.draft.calendar_id
            || reviewed_snapshot.uid != proposal.draft.uid
        {
            return Err(CalendarError::StaleAuthorization);
        }
        let current = self.read_event(&proposal.draft.calendar_id, &proposal.draft.uid)?;
        if current != *reviewed_snapshot {
            return Err(CalendarError::PreconditionFailed {
                current_etag: current
                    .event
                    .map(|event| event.etag)
                    .unwrap_or_else(|| "missing".into()),
            });
        }
        if current == proposal.expected_snapshot {
            return Err(CalendarError::ConflictNotChanged);
        }
        if !self.pending_conflicts.contains_key(&proposal.draft.uid) {
            return Err(CalendarError::ConflictRequiresReview);
        }
        let draft = match resolution {
            ConflictResolution::KeepProposal => proposal.draft.clone(),
            ConflictResolution::ReplaceProposal(draft) => draft,
        };
        validate_draft(&draft)?;
        if draft.calendar_id != proposal.draft.calendar_id || draft.uid != proposal.draft.uid {
            return Err(CalendarError::StaleAuthorization);
        }
        self.pending_conflicts.remove(&proposal.draft.uid);
        Ok(CalendarProposal {
            draft,
            expected_snapshot: current,
        })
    }
}

impl CalendarStore for MemoryCalendar {
    fn read_event(&self, calendar_id: &str, uid: &str) -> Result<EventSnapshot, CalendarError> {
        MemoryCalendar::read_event(self, calendar_id, uid)
    }

    fn propose(&self, draft: EventDraft) -> Result<CalendarProposal, CalendarError> {
        MemoryCalendar::propose(self, draft)
    }

    fn review_conflict(
        &mut self,
        proposal: &CalendarProposal,
        reviewed_snapshot: &EventSnapshot,
        resolution: ConflictResolution,
    ) -> Result<CalendarProposal, CalendarError> {
        MemoryCalendar::review_conflict(self, proposal, reviewed_snapshot, resolution)
    }

    fn availability(
        &self,
        range: &TimeRange,
        calendars: &[String],
    ) -> Result<Availability, CalendarError> {
        range.validate()?;
        let mut result = Availability {
            busy: Vec::new(),
            unknown_calendars: Vec::new(),
        };
        for id in calendars {
            if !self.calendars.contains_key(id) {
                result.unknown_calendars.push(id.clone());
                continue;
            }
            if self.inaccessible.contains(id) {
                result.unknown_calendars.push(id.clone());
                continue;
            }
            for event in self
                .events
                .values()
                .filter(|event| event.calendar_id == *id)
            {
                for occurrence in occurrences(event, range)? {
                    result.busy.push(BusyPeriod {
                        calendar_id: id.clone(),
                        range: occurrence,
                        title: (event.privacy == Privacy::Public).then(|| event.title.clone()),
                    });
                }
            }
        }
        result.busy.sort_by_key(|period| period.range.start);
        Ok(result)
    }

    fn write(
        &mut self,
        proposal: &CalendarProposal,
        authorization: &WriteAuthorization,
    ) -> Result<String, CalendarError> {
        if !authorization.approved {
            return Err(CalendarError::MissingAuthorization);
        }
        if authorization.proposal != *proposal {
            return Err(CalendarError::StaleAuthorization);
        }
        let draft = &proposal.draft;
        validate_draft(draft)?;
        let calendar = self
            .calendars
            .get(&draft.calendar_id)
            .ok_or_else(|| CalendarError::UnknownCalendar(draft.calendar_id.clone()))?;
        if self.inaccessible.contains(&calendar.id) {
            return Err(CalendarError::InaccessibleCalendar(calendar.id.clone()));
        }
        if !calendar.writable {
            return Err(CalendarError::ReadOnlyCalendar(calendar.id.clone()));
        }
        if self.next_fault == WriteFault::PreconditionFailed {
            self.next_fault = WriteFault::None;
            let etag = "external-v2".to_owned();
            let mut changed = self
                .events
                .get(&draft.uid)
                .cloned()
                .unwrap_or_else(|| Event {
                    uid: draft.uid.clone(),
                    calendar_id: draft.calendar_id.clone(),
                    title: "Cambio externo".into(),
                    range: draft.range.clone(),
                    time_zone: draft.time_zone.clone(),
                    privacy: Privacy::Public,
                    recurrence: draft.recurrence.clone(),
                    exceptions: Vec::new(),
                    etag: etag.clone(),
                });
            changed.etag = etag.clone();
            changed.title = "Cambio externo".into();
            self.events.insert(draft.uid.clone(), changed);
            let snapshot = self.read_event(&draft.calendar_id, &draft.uid)?;
            self.pending_conflicts.insert(draft.uid.clone(), snapshot);
            return Err(CalendarError::PreconditionFailed { current_etag: etag });
        }
        let current_snapshot = self.read_event(&draft.calendar_id, &draft.uid)?;
        if current_snapshot != proposal.expected_snapshot {
            self.pending_conflicts
                .insert(draft.uid.clone(), current_snapshot.clone());
            return Err(CalendarError::PreconditionFailed {
                current_etag: current_snapshot
                    .event
                    .map(|event| event.etag)
                    .unwrap_or_else(|| "missing".into()),
            });
        }
        let etag = format!("v{}", self.writes + 2);
        self.events.insert(
            draft.uid.clone(),
            Event {
                uid: draft.uid.clone(),
                calendar_id: draft.calendar_id.clone(),
                title: draft.title.clone(),
                range: draft.range.clone(),
                time_zone: draft.time_zone.clone(),
                privacy: Privacy::Public,
                recurrence: draft.recurrence.clone(),
                exceptions: Vec::new(),
                etag: etag.clone(),
            },
        );
        self.writes += 1;
        if self.next_fault == WriteFault::LoseResponseAfterCommit {
            self.next_fault = WriteFault::None;
            return Err(CalendarError::ResponseLost);
        }
        Ok(etag)
    }
}

fn validate_event(event: &Event) -> Result<(), CalendarError> {
    event.range.validate()?;
    if let Some(recurrence) = &event.recurrence
        && recurrence.interval == 0
    {
        return Err(CalendarError::InvalidRecurrence);
    }
    if event.exceptions.len() > MAX_OCCURRENCES {
        return Err(CalendarError::TooManyOccurrences);
    }
    for exception in &event.exceptions {
        if let Some(replacement) = &exception.replacement {
            replacement.validate()?;
        }
    }
    Ok(())
}

fn validate_draft(draft: &EventDraft) -> Result<(), CalendarError> {
    draft.range.validate()?;
    if let Some(recurrence) = &draft.recurrence
        && recurrence.interval == 0
    {
        return Err(CalendarError::InvalidRecurrence);
    }
    Ok(())
}

fn occurrences(event: &Event, query: &TimeRange) -> Result<Vec<TimeRange>, CalendarError> {
    validate_event(event)?;
    query.validate()?;
    let Some(rule) = &event.recurrence else {
        return if event.range.overlaps(query) {
            Ok(vec![event.range.clone()])
        } else {
            Ok(Vec::new())
        };
    };
    let base_step: i64 = match rule.frequency {
        Frequency::Daily => 86_400,
        Frequency::Weekly => 604_800,
    };
    let step = base_step
        .checked_mul(i64::from(rule.interval))
        .ok_or(CalendarError::ArithmeticOverflow)?;
    let duration = event.range.validate()?;
    let elapsed = if query.start > event.range.start {
        query
            .start
            .checked_sub(event.range.start)
            .ok_or(CalendarError::ArithmeticOverflow)?
    } else {
        0
    };
    let before_window = if elapsed > duration {
        elapsed - duration
    } else {
        0
    };
    let mut index = before_window / step;
    let offset = step
        .checked_mul(index)
        .ok_or(CalendarError::ArithmeticOverflow)?;
    let mut start = event
        .range
        .start
        .checked_add(offset)
        .ok_or(CalendarError::ArithmeticOverflow)?;
    let mut result = Vec::new();
    let mut examined = 0;
    while start < query.end && rule.count.is_none_or(|count| index < i64::from(count)) {
        examined += 1;
        if examined > MAX_OCCURRENCES {
            return Err(CalendarError::TooManyOccurrences);
        }
        let original_start = start;
        if event
            .exceptions
            .iter()
            .any(|exception| exception.original_start == original_start)
        {
            // Las sustituciones se agregan en el barrido de excepciones, incluso si
            // la ocurrencia original queda fuera de esta ventana.
        } else {
            let occurrence = TimeRange {
                start,
                end: start
                    .checked_add(duration)
                    .ok_or(CalendarError::ArithmeticOverflow)?,
            };
            if occurrence.overlaps(query) {
                result.push(occurrence);
            }
        }
        start = start
            .checked_add(step)
            .ok_or(CalendarError::ArithmeticOverflow)?;
        index = index
            .checked_add(1)
            .ok_or(CalendarError::ArithmeticOverflow)?;
    }
    for exception in &event.exceptions {
        if let Some(replacement) = &exception.replacement
            && replacement.overlaps(query)
        {
            result.push(replacement.clone());
            if result.len() > MAX_OCCURRENCES {
                return Err(CalendarError::TooManyOccurrences);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_calendar_and_event_sentinels() {
        let dump = format!(
            "{:?} {:?}",
            Calendar {
                id: "calendar-sentinel".into(),
                name: "name-sentinel".into(),
                time_zone: "zone-sentinel".into(),
                writable: true
            },
            Event {
                uid: "uid-sentinel".into(),
                calendar_id: "calendar-sentinel".into(),
                title: "title-sentinel".into(),
                range: TimeRange { start: 1, end: 2 },
                time_zone: "zone-sentinel".into(),
                privacy: Privacy::Private,
                recurrence: None,
                exceptions: vec![],
                etag: "etag-sentinel".into()
            }
        );
        for sentinel in [
            "calendar-sentinel",
            "name-sentinel",
            "zone-sentinel",
            "uid-sentinel",
            "title-sentinel",
            "etag-sentinel",
        ] {
            assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
        }
    }

    fn cal(id: &str, zone: &str, writable: bool) -> Calendar {
        Calendar {
            id: id.into(),
            name: id.into(),
            time_zone: zone.into(),
            writable,
        }
    }
    fn event(uid: &str, calendar_id: &str, start: i64, privacy: Privacy) -> Event {
        Event {
            uid: uid.into(),
            calendar_id: calendar_id.into(),
            title: "Reunión privada".into(),
            range: TimeRange {
                start,
                end: start + 1800,
            },
            time_zone: "Europe/Madrid".into(),
            privacy,
            recurrence: None,
            exceptions: vec![],
            etag: "v1".into(),
        }
    }
    fn draft(uid: &str) -> EventDraft {
        EventDraft {
            calendar_id: "work".into(),
            uid: uid.into(),
            title: "Propuesta".into(),
            range: TimeRange {
                start: 200,
                end: 200 + 1800,
            },
            time_zone: "Europe/Madrid".into(),
            recurrence: None,
            target: DraftTarget::Series,
        }
    }

    #[test]
    fn consulta_oculta_detalles_privados_y_calendarios_inaccesibles_son_desconocidos() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        store.add_calendar(cal("shared", "America/New_York", false));
        store
            .add_event(event("secret", "work", 100, Privacy::Private))
            .unwrap();
        store.set_inaccessible("shared");
        let result = store
            .availability(
                &TimeRange {
                    start: 0,
                    end: 1000,
                },
                &["work".into(), "shared".into(), "missing".into()],
            )
            .unwrap();
        assert_eq!(result.busy.len(), 1);
        assert_eq!(result.busy[0].title, None);
        assert_eq!(result.unknown_calendars, ["shared", "missing"]);
    }

    #[test]
    fn expande_recurrencia_aplica_excepcion_y_respeta_ventana_vacia() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        store.add_calendar(cal("shared", "America/New_York", false));
        let mut recurring = event("weekly", "work", 0, Privacy::Public);
        recurring.recurrence = Some(Recurrence {
            frequency: Frequency::Weekly,
            interval: 1,
            count: Some(3),
        });
        recurring.exceptions.push(OccurrenceException {
            original_start: 604800,
            replacement: None,
        });
        recurring.exceptions.push(OccurrenceException {
            original_start: 1209600,
            replacement: Some(TimeRange {
                start: 1300000,
                end: 1301800,
            }),
        });
        store.add_event(recurring).unwrap();
        store
            .add_event(Event {
                uid: "all-day".into(),
                calendar_id: "shared".into(),
                title: "Día ocupado".into(),
                range: TimeRange {
                    start: 172800,
                    end: 259200,
                },
                time_zone: "America/New_York".into(),
                privacy: Privacy::Public,
                recurrence: None,
                exceptions: Vec::new(),
                etag: "v1".into(),
            })
            .unwrap();
        let items = store
            .availability(
                &TimeRange {
                    start: 0,
                    end: 2_000_000,
                },
                &["work".into(), "shared".into()],
            )
            .unwrap()
            .busy;
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[1].range,
            TimeRange {
                start: 172800,
                end: 259200
            }
        );
        assert_eq!(items[1].calendar_id, "shared");
        assert_eq!(items[2].range.start, 1300000);
        assert!(
            store
                .availability(
                    &TimeRange {
                        start: 4_000_000,
                        end: 5_000_000
                    },
                    &["work".into()]
                )
                .unwrap()
                .busy
                .is_empty()
        );
    }

    #[test]
    fn propuesta_es_local_y_sin_aprobacion_no_hay_escritura() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        let proposal = store.propose(draft("new")).unwrap();
        assert_eq!(store.write_count(), 0);
        assert_eq!(
            store.write(
                &proposal,
                &WriteAuthorization {
                    proposal: proposal.clone(),
                    approved: false
                }
            ),
            Err(CalendarError::MissingAuthorization)
        );
        assert_eq!(store.write_count(), 0);
    }

    #[test]
    fn calendario_compartido_solo_lectura_acepta_borrador_local_pero_no_escritura() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("shared", "America/New_York", false));
        let mut proposed = draft("shared-invite");
        proposed.calendar_id = "shared".into();
        let proposed = store.propose(proposed).unwrap();
        let authorization = WriteAuthorization::approve(&proposed, true).unwrap();
        assert_eq!(
            store.write(&proposed, &authorization),
            Err(CalendarError::ReadOnlyCalendar("shared".into()))
        );
        assert_eq!(store.write_count(), 0);
        assert!(store.event("shared-invite").is_none());
    }

    #[test]
    fn precondicion_y_respuesta_perdida_requieren_releer_uid_antes_de_reintentar() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        let proposal = store.propose(draft("same-uid")).unwrap();
        let auth = WriteAuthorization::approve(&proposal, true).unwrap();
        store.inject_write_fault(WriteFault::PreconditionFailed);
        assert!(matches!(
            store.write(&proposal, &auth),
            Err(CalendarError::PreconditionFailed { .. })
        ));

        let external = store.read_event("work", &proposal.draft().uid).unwrap();
        assert_eq!(external.event().unwrap().title, "Cambio externo");
        assert!(WriteAuthorization::approve(&proposal, false).is_none());
        // Una autorización nueva sobre la propuesta original sigue ligada al snapshot antiguo.
        let unreviewed = WriteAuthorization::approve(&proposal, true).unwrap();
        assert!(matches!(
            store.write(&proposal, &unreviewed),
            Err(CalendarError::PreconditionFailed { .. })
        ));
        assert_eq!(store.event("same-uid").unwrap().title, "Cambio externo");
        assert_eq!(
            store.propose(draft("same-uid")),
            Err(CalendarError::ConflictRequiresReview)
        );

        let reviewed_draft = EventDraft {
            title: "Propuesta tras comparar: Cambio externo".into(),
            ..proposal.draft().clone()
        };
        let reconciled = store
            .review_conflict(
                &proposal,
                &external,
                ConflictResolution::ReplaceProposal(reviewed_draft),
            )
            .unwrap();
        let refreshed = WriteAuthorization::approve(&reconciled, true).unwrap();
        store.inject_write_fault(WriteFault::LoseResponseAfterCommit);
        assert_eq!(
            store.write(&reconciled, &refreshed),
            Err(CalendarError::ResponseLost)
        );
        let after_lost_response = store.read_event("work", "same-uid").unwrap();
        assert!(after_lost_response.matches_draft(reconciled.draft()));
        let mut divergent = after_lost_response.clone();
        divergent.event.as_mut().unwrap().privacy = Privacy::Private;
        assert!(!divergent.matches_draft(reconciled.draft()));
        let mut divergent = after_lost_response.clone();
        divergent
            .event
            .as_mut()
            .unwrap()
            .exceptions
            .push(OccurrenceException {
                original_start: 10,
                replacement: None,
            });
        assert!(!divergent.matches_draft(reconciled.draft()));
        assert_eq!(store.write_count(), 1);
        let current = WriteAuthorization::approve(&reconciled, true).unwrap();
        assert!(matches!(
            store.write(&reconciled, &current),
            Err(CalendarError::PreconditionFailed { .. })
        ));
        assert_eq!(store.write_count(), 1);
    }

    #[test]
    fn rechaza_consultas_demasiado_grandes_y_overflow_de_diferencia_temporal() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        assert_eq!(
            store.availability(
                &TimeRange {
                    start: 0,
                    end: MAX_CALENDAR_HORIZON_SECONDS + 1,
                },
                &["work".into()]
            ),
            Err(CalendarError::RangeTooWide)
        );

        store
            .add_event(Event {
                uid: "ancient".into(),
                calendar_id: "work".into(),
                title: "Evento antiguo".into(),
                range: TimeRange {
                    start: i64::MIN,
                    end: i64::MIN + 1800,
                },
                time_zone: "Europe/Madrid".into(),
                privacy: Privacy::Public,
                recurrence: Some(Recurrence {
                    frequency: Frequency::Daily,
                    interval: 1,
                    count: None,
                }),
                exceptions: Vec::new(),
                etag: "v1".into(),
            })
            .unwrap();
        assert_eq!(
            store.availability(
                &TimeRange {
                    start: i64::MAX - 3600,
                    end: i64::MAX,
                },
                &["work".into()]
            ),
            Err(CalendarError::ArithmeticOverflow)
        );

        assert_eq!(
            store.availability(
                &TimeRange {
                    start: i64::MIN,
                    end: i64::MAX,
                },
                &["work".into()]
            ),
            Err(CalendarError::ArithmeticOverflow)
        );

        let mut edge_store = MemoryCalendar::default();
        edge_store.add_calendar(cal("edge", "UTC", true));
        edge_store
            .add_event(Event {
                uid: "edge-series".into(),
                calendar_id: "edge".into(),
                title: "Serie al límite".into(),
                range: TimeRange {
                    start: i64::MAX - 1800,
                    end: i64::MAX,
                },
                time_zone: "UTC".into(),
                privacy: Privacy::Public,
                recurrence: Some(Recurrence {
                    frequency: Frequency::Daily,
                    interval: 1,
                    count: None,
                }),
                exceptions: Vec::new(),
                etag: "v1".into(),
            })
            .unwrap();
        assert_eq!(
            edge_store.availability(
                &TimeRange {
                    start: i64::MAX - 3600,
                    end: i64::MAX,
                },
                &["edge".into()]
            ),
            Err(CalendarError::ArithmeticOverflow)
        );
    }

    #[test]
    fn limita_el_numero_de_ocurrencias_expandidas() {
        let mut store = MemoryCalendar::default();
        store.add_calendar(cal("work", "Europe/Madrid", true));
        store
            .add_event(Event {
                uid: "dense".into(),
                calendar_id: "work".into(),
                title: "Serie densa".into(),
                range: TimeRange {
                    start: -MAX_CALENDAR_HORIZON_SECONDS,
                    end: 0,
                },
                time_zone: "Europe/Madrid".into(),
                privacy: Privacy::Public,
                recurrence: Some(Recurrence {
                    frequency: Frequency::Daily,
                    interval: 1,
                    count: None,
                }),
                exceptions: Vec::new(),
                etag: "v1".into(),
            })
            .unwrap();
        assert_eq!(
            store.availability(
                &TimeRange {
                    start: 0,
                    end: MAX_CALENDAR_HORIZON_SECONDS,
                },
                &["work".into()]
            ),
            Err(CalendarError::TooManyOccurrences)
        );
    }
}
