//! Corte local de lectura y borradores de Google Calendar (#1436, #1438, #1476).
//!
//! `MemoryGoogleCalendar` es un doble determinista con datos sintéticos: no conecta con
//! Google, no hay OAuth, transporte, autenticación ni credenciales, y no valida la semántica
//! del servicio real. El contrato lee eventos y disponibilidad (ocupado/libre) y crea,
//! recupera, edita y elimina borradores solo en memoria; no publica, no edita ni borra
//! eventos publicados y no responde a invitaciones.
//!
//! # Fronteras
//!
//! - [`GoogleCalendarAuthorizer`] es interno del crate (`pub(crate)`) y es lo único que
//!   emite concesiones ([`GoogleCalendarGrant`]). Su política nombra de forma explícita
//!   cada par calendario-operación; el calendario ([`CalendarRef`]) incluye su cuenta, así
//!   que una concesión nunca vale para otra cuenta ni para otro calendario de la misma.
//! - [`GoogleCalendarCatalog`] es lo que recibe el consumidor. No emite concesiones y
//!   revalida la concesión, alcance y acceso actual en cada lectura o borrador antes de
//!   tocar los datos del doble.
//! - Las referencias ([`AccountRef`], [`CalendarRef`], [`EventRef`]) son opacas: solo las
//!   emite el doble al sembrarse o al listar, no se construyen fuera del crate y su `Debug`
//!   está redactado, igual que el de los tipos con títulos, ubicaciones, asistentes o
//!   descripciones. Una prueba centinela lo verifica.
//!
//! Uso desde el consumidor, que recibe del lado de confianza el catálogo, el calendario y
//! la concesión ya emitida:
//!
//! ```
//! use omabotd::google_calendar::{
//!     CalendarEvent, CalendarRef, GoogleCalendarCatalog, GoogleCalendarError,
//!     GoogleCalendarGrant, TimeRange,
//! };
//! fn agenda(
//!     catalog: &GoogleCalendarCatalog,
//!     grant: &GoogleCalendarGrant,
//!     calendar: &CalendarRef,
//! ) -> Result<Vec<CalendarEvent>, GoogleCalendarError> {
//!     catalog.list_events(grant, calendar, &TimeRange::new(0, 86_400)?)
//! }
//! ```
//!
//! El consumidor no puede crear el autorizador (es `pub(crate)`):
//!
//! ```compile_fail
//! use omabotd::google_calendar::GoogleCalendarAuthorizer;
//! let _ = GoogleCalendarAuthorizer::new([]);
//! ```
//!
//! Ni fabricar una concesión (campos privados, sin constructor ni `Default`):
//!
//! ```compile_fail
//! use omabotd::google_calendar::GoogleCalendarGrant;
//! let _ = GoogleCalendarGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni fabricar una referencia de calendario:
//!
//! ```compile_fail
//! use omabotd::google_calendar::CalendarRef;
//! let _ = CalendarRef { account_id: String::new(), calendar_id: String::new() };
//! ```
//!
//! Ni publicar eventos en Google: solo existe una operación explícita para borradores
//! locales en memoria.
//!
//! ```compile_fail
//! use omabotd::google_calendar::{CalendarRef, GoogleCalendarCatalog, GoogleCalendarGrant};
//! fn write(catalog: &GoogleCalendarCatalog, grant: &GoogleCalendarGrant, calendar: &CalendarRef) {
//!     let _ = catalog.publish_event(grant, calendar);
//! }
//! ```

// El autorizador y la siembra solo se usan, de momento, desde las pruebas.
#![cfg_attr(not(test), allow(dead_code))]

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use crate::calendar::{Instant, MAX_CALENDAR_HORIZON_SECONDS};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

const HIDDEN: &str = "[oculto]";

/// Error del contrato. No lleva datos: su `Debug` y su `Display` no exponen nada sembrado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GoogleCalendarError {
    ForeignGrant,
    UnknownGrant,
    OutOfScope,
    NotInPolicy,
    UnknownAccount,
    AccessRevoked,
    AccessExpired,
    UnknownCalendar,
    OperationUnavailable,
    InvalidRange,
    RangeTooWide,
    InvalidIdempotencyKey,
    /// La referencia no es de un borrador local de ese calendario.
    DraftNotFound,
    /// El borrador se eliminó localmente; su referencia y su clave ya no sirven.
    DraftDeleted,
}

impl std::fmt::Display for GoogleCalendarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ForeignGrant => "concesión emitida por otra instancia",
            Self::UnknownGrant => "concesión desconocida",
            Self::OutOfScope => "la concesión no autoriza esta operación en este calendario",
            Self::NotInPolicy => "el autorizador no autoriza esta operación en este calendario",
            Self::UnknownAccount => "cuenta desconocida",
            Self::AccessRevoked => "acceso revocado",
            Self::AccessExpired => "acceso caducado",
            Self::UnknownCalendar => "calendario desconocido",
            Self::OperationUnavailable => "la operación no está permitida en este calendario",
            Self::InvalidRange => "rango de fechas no válido",
            Self::RangeTooWide => "rango de fechas demasiado amplio",
            Self::InvalidIdempotencyKey => "clave de idempotencia no válida",
            Self::DraftNotFound => "borrador local desconocido en este calendario",
            Self::DraftDeleted => "el borrador local ya se eliminó",
        })
    }
}

impl std::error::Error for GoogleCalendarError {}

/// Rango semiabierto `[start, end)` en segundos UTC desde el epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeRange {
    start: Instant,
    end: Instant,
}

impl TimeRange {
    /// Rango no vacío y no más amplio que [`MAX_CALENDAR_HORIZON_SECONDS`].
    pub fn new(start: Instant, end: Instant) -> Result<Self, GoogleCalendarError> {
        let duration = end
            .checked_sub(start)
            .ok_or(GoogleCalendarError::InvalidRange)?;
        if duration <= 0 {
            return Err(GoogleCalendarError::InvalidRange);
        }
        if duration > MAX_CALENDAR_HORIZON_SECONDS {
            return Err(GoogleCalendarError::RangeTooWide);
        }
        Ok(Self { start, end })
    }

    pub fn start(&self) -> Instant {
        self.start
    }

    pub fn end(&self) -> Instant {
        self.end
    }

    fn overlaps(&self, start: Instant, end: Instant) -> bool {
        self.start < end && start < self.end
    }
}

/// Operación de lectura que una concesión puede autorizar.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    /// Eventos con su contenido (título, ubicación, asistentes, descripción).
    ReadEvents,
    /// Solo franjas ocupadas, sin contenido.
    ReadFreeBusy,
    /// Crear un borrador local en memoria; nunca publica en Google.
    CreateDraft,
    /// Leer un borrador local en memoria.
    ReadDraft,
    /// Sustituir el contenido de un borrador local en memoria; nunca toca Google.
    UpdateDraft,
    /// Eliminar un borrador local en memoria. No cancela ningún evento publicado.
    DeleteDraft,
}

/// Resultado de [`GoogleCalendarCatalog::delete_draft`]. Solo describe el borrador local:
/// no hay evento publicado que cancelar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftDeletion {
    /// El borrador existía y se ha eliminado ahora.
    Deleted,
    /// Reintento: el borrador ya estaba eliminado y no cambia nada.
    AlreadyDeleted,
}

/// Contenido de un borrador local. El `Debug` redacta todos los datos personales.
#[derive(Clone, Eq, PartialEq)]
pub struct CalendarEventDraft {
    pub title: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub attendees: Vec<String>,
    pub range: TimeRange,
}

impl std::fmt::Debug for CalendarEventDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalendarEventDraft")
            .field("title", &HIDDEN)
            .field("location", &HIDDEN)
            .field("description", &HIDDEN)
            .field("attendees", &HIDDEN)
            .field("range", &HIDDEN)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessStatus {
    Active,
    Revoked,
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventStatus {
    Confirmed,
    Tentative,
    Cancelled,
}

/// Identidad de cuenta opaca; la emite el doble al sembrar la cuenta.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountRef(String);

impl std::fmt::Debug for AccountRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountRef([oculta])")
    }
}

/// Calendario de una cuenta, opaco. Lleva la cuenta: el mismo ID de calendario en otra
/// cuenta es otro calendario.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct CalendarRef {
    account_id: String,
    calendar_id: String,
}

impl std::fmt::Debug for CalendarRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CalendarRef([oculta])")
    }
}

impl CalendarRef {
    /// Cuenta a la que pertenece el calendario.
    pub fn account(&self) -> AccountRef {
        AccountRef(self.account_id.clone())
    }
}

/// Evento de un calendario, opaco.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct EventRef {
    calendar: CalendarRef,
    event_id: String,
}

impl std::fmt::Debug for EventRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventRef([oculta])")
    }
}

impl EventRef {
    pub fn calendar(&self) -> &CalendarRef {
        &self.calendar
    }
}

/// Cuenta sembrada en el doble (lado de confianza). Su ID es sensible (en Google suele
/// ser una dirección de correo).
#[derive(Clone)]
pub(crate) struct Account {
    pub(crate) id: String,
    pub(crate) status: AccessStatus,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("id", &HIDDEN)
            .field("status", &self.status)
            .finish()
    }
}

/// Calendario sembrado en el doble, con las operaciones que su propietario permite
/// (p. ej. un calendario compartido solo como ocupado/libre). Su ID es sensible.
#[derive(Clone)]
pub(crate) struct Calendar {
    pub(crate) id: String,
    /// Zona IANA del calendario; se entrega con cada evento.
    pub(crate) time_zone: String,
    pub(crate) operations: BTreeSet<Operation>,
}

impl std::fmt::Debug for Calendar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Calendar")
            .field("id", &HIDDEN)
            .field("time_zone", &HIDDEN)
            .field("operations", &self.operations)
            .finish()
    }
}

/// Evento sembrado en el doble. Los campos opcionales modelan datos ausentes.
#[derive(Clone)]
pub(crate) struct Event {
    pub(crate) id: String,
    pub(crate) title: Option<String>,
    pub(crate) location: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) attendees: Vec<String>,
    pub(crate) start: Instant,
    pub(crate) end: Instant,
    pub(crate) status: EventStatus,
    /// `true` si el evento no bloquea disponibilidad («disponible» en Google).
    pub(crate) transparent: bool,
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Event")
            .field("id", &HIDDEN)
            .field("title", &HIDDEN)
            .field("location", &HIDDEN)
            .field("description", &HIDDEN)
            .field("attendees", &HIDDEN)
            .field("start", &HIDDEN)
            .field("end", &HIDDEN)
            .field("status", &self.status)
            .field("transparent", &self.transparent)
            .finish()
    }
}

/// Prefijo del ID de un borrador local; detrás va su clave de creación.
const DRAFT_PREFIX: &str = "local-draft:";

/// Borrador local guardado en el doble. `event` pasa a `None` al eliminarlo: la marca
/// responde a los reintentos e impide reutilizar la clave, sin conservar el contenido.
#[derive(Clone)]
pub(crate) struct Draft {
    pub(crate) event: Option<Event>,
    /// Sube con cada cambio aplicado (creación, actualización o eliminación).
    pub(crate) revision: u64,
    /// Claves de actualización ya aplicadas a este borrador.
    pub(crate) applied_updates: BTreeSet<String>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("event", &self.event)
            .field("revision", &self.revision)
            .field("applied_updates", &self.applied_updates.len())
            .finish()
    }
}

/// Evento tal como lo recibe el consumidor.
#[derive(Clone, Eq, PartialEq)]
pub struct CalendarEvent {
    pub reference: EventRef,
    pub title: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub attendees: Vec<String>,
    pub start: Instant,
    pub end: Instant,
    /// Zona IANA del calendario, para que el consumidor presente las horas.
    pub time_zone: String,
    pub status: EventStatus,
}

impl std::fmt::Debug for CalendarEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalendarEvent")
            .field("reference", &self.reference)
            .field("title", &HIDDEN)
            .field("location", &HIDDEN)
            .field("description", &HIDDEN)
            .field("attendees", &HIDDEN)
            .field("start", &HIDDEN)
            .field("end", &HIDDEN)
            .field("time_zone", &HIDDEN)
            .field("status", &self.status)
            .finish()
    }
}

/// Franja ocupada `[start, end)`, recortada al rango consultado. No lleva contenido.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BusySlot {
    pub start: Instant,
    pub end: Instant,
}

/// Prueba opaca de autorización: solo la emite el autorizador del crate. No se puede
/// construir, clonar ni alterar fuera; lo que autoriza vive en el registro de su instancia.
pub struct GoogleCalendarGrant {
    instance: u64,
    nonce: u64,
}

impl std::fmt::Debug for GoogleCalendarGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GoogleCalendarGrant([oculta])")
    }
}

struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, (CalendarRef, Operation)>>,
}

impl Registry {
    /// Revalida la concesión y el estado actual del doble antes de leer sus datos.
    fn validate(
        &self,
        grant: &GoogleCalendarGrant,
        calendar: &CalendarRef,
        operation: Operation,
        memory: &MemoryGoogleCalendar,
    ) -> Result<(), GoogleCalendarError> {
        if grant.instance != self.instance {
            return Err(GoogleCalendarError::ForeignGrant);
        }
        {
            let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
            let (scope_calendar, scope_operation) = grants
                .get(&grant.nonce)
                .ok_or(GoogleCalendarError::UnknownGrant)?;
            if scope_calendar != calendar || *scope_operation != operation {
                return Err(GoogleCalendarError::OutOfScope);
            }
        }
        memory.check_access(calendar, operation)
    }
}

/// Emite las únicas concesiones válidas, según la política fijada al crearlo. Interno del
/// crate: el consumidor no lo puede crear ni pedirle concesiones.
pub(crate) struct GoogleCalendarAuthorizer {
    policy: BTreeSet<(CalendarRef, Operation)>,
    registry: Arc<Registry>,
}

impl std::fmt::Debug for GoogleCalendarAuthorizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GoogleCalendarAuthorizer([oculta])")
    }
}

impl GoogleCalendarAuthorizer {
    /// Cada entrada autoriza una operación en un calendario concreto. Lo que no aparece
    /// aquí no se autoriza, aunque el doble lo permita.
    pub(crate) fn new(policy: impl IntoIterator<Item = (CalendarRef, Operation)>) -> Self {
        Self {
            policy: policy.into_iter().collect(),
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite una concesión si la política la incluye, la cuenta está activa y el
    /// calendario existe y permite la operación.
    pub(crate) fn authorize(
        &self,
        memory: &MemoryGoogleCalendar,
        calendar: &CalendarRef,
        operation: Operation,
    ) -> Result<GoogleCalendarGrant, GoogleCalendarError> {
        if !self.policy.contains(&(calendar.clone(), operation)) {
            return Err(GoogleCalendarError::NotInPolicy);
        }
        memory.check_access(calendar, operation)?;
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        self.registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(nonce, (calendar.clone(), operation));
        Ok(GoogleCalendarGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Catálogo para el consumidor sobre el doble. No emite concesiones.
    pub(crate) fn catalog(&self, memory: MemoryGoogleCalendar) -> GoogleCalendarCatalog {
        GoogleCalendarCatalog {
            registry: Arc::clone(&self.registry),
            source: Mutex::new(memory),
        }
    }
}

/// Doble determinista en memoria. Solo se siembra dentro del crate (`add_*` son
/// `pub(crate)`) y no expone lecturas públicas.
#[derive(Default)]
pub struct MemoryGoogleCalendar {
    accounts: BTreeMap<String, Account>,
    calendars: BTreeMap<(String, String), Calendar>,
    events: BTreeMap<(String, String, String), Event>,
    drafts: BTreeMap<(String, String, String), Draft>,
    lookups: AtomicUsize,
}

impl std::fmt::Debug for MemoryGoogleCalendar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryGoogleCalendar")
            .field("accounts", &self.accounts.len())
            .field("calendars", &self.calendars.len())
            .field("events", &self.events.len())
            .field("drafts", &self.drafts.len())
            .finish()
    }
}

impl MemoryGoogleCalendar {
    /// Siembra (o sustituye) una cuenta y devuelve su referencia opaca.
    pub(crate) fn add_account(&mut self, account: Account) -> AccountRef {
        let reference = AccountRef(account.id.clone());
        self.accounts.insert(account.id.clone(), account);
        reference
    }

    /// Siembra (o sustituye) un calendario de una cuenta ya sembrada.
    pub(crate) fn add_calendar(
        &mut self,
        account: &AccountRef,
        calendar: Calendar,
    ) -> Result<CalendarRef, GoogleCalendarError> {
        if !self.accounts.contains_key(&account.0) {
            return Err(GoogleCalendarError::UnknownAccount);
        }
        let reference = CalendarRef {
            account_id: account.0.clone(),
            calendar_id: calendar.id.clone(),
        };
        self.calendars
            .insert((account.0.clone(), calendar.id.clone()), calendar);
        Ok(reference)
    }

    /// Siembra (o sustituye, por ID) un evento en un calendario ya sembrado.
    pub(crate) fn add_event(
        &mut self,
        calendar: &CalendarRef,
        event: Event,
    ) -> Result<EventRef, GoogleCalendarError> {
        if !self.calendars.contains_key(&calendar_key(calendar)) {
            return Err(GoogleCalendarError::UnknownCalendar);
        }
        let reference = EventRef {
            calendar: calendar.clone(),
            event_id: event.id.clone(),
        };
        self.events.insert(
            (
                calendar.account_id.clone(),
                calendar.calendar_id.clone(),
                event.id.clone(),
            ),
            event,
        );
        Ok(reference)
    }

    /// Lecturas que han llegado a los datos del doble; solo cuenta.
    pub fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }

    fn check_access(
        &self,
        calendar: &CalendarRef,
        operation: Operation,
    ) -> Result<(), GoogleCalendarError> {
        let account = self
            .accounts
            .get(&calendar.account_id)
            .ok_or(GoogleCalendarError::UnknownAccount)?;
        match account.status {
            AccessStatus::Active => {}
            AccessStatus::Revoked => return Err(GoogleCalendarError::AccessRevoked),
            AccessStatus::Expired => return Err(GoogleCalendarError::AccessExpired),
        }
        let entry = self
            .calendars
            .get(&calendar_key(calendar))
            .ok_or(GoogleCalendarError::UnknownCalendar)?;
        if !entry.operations.contains(&operation) {
            return Err(GoogleCalendarError::OperationUnavailable);
        }
        Ok(())
    }

    fn events_in<'a>(&'a self, calendar: &'a CalendarRef) -> impl Iterator<Item = &'a Event> {
        self.events
            .iter()
            .filter(move |((account, cal, _), _)| {
                *account == calendar.account_id && *cal == calendar.calendar_id
            })
            .map(|(_, event)| event)
    }

    /// Vista del consumidor de un evento sembrado, con la zona de su calendario.
    fn view(&self, calendar: &CalendarRef, event: &Event) -> CalendarEvent {
        let time_zone = self
            .calendars
            .get(&calendar_key(calendar))
            .map(|entry| entry.time_zone.clone())
            .unwrap_or_default();
        CalendarEvent {
            reference: EventRef {
                calendar: calendar.clone(),
                event_id: event.id.clone(),
            },
            title: event.title.clone(),
            location: event.location.clone(),
            description: event.description.clone(),
            attendees: event.attendees.clone(),
            start: event.start,
            end: event.end,
            time_zone,
            status: event.status,
        }
    }

    /// Crea el borrador si la clave es nueva; si ya existe, lo deja como está. Una clave
    /// cuyo borrador se eliminó no se reutiliza.
    fn create_draft(
        &mut self,
        calendar: &CalendarRef,
        key: &str,
        draft: CalendarEventDraft,
    ) -> Result<EventRef, GoogleCalendarError> {
        let id = format!("{DRAFT_PREFIX}{key}");
        let reference = EventRef {
            calendar: calendar.clone(),
            event_id: id.clone(),
        };
        let entry = self
            .drafts
            .entry((
                calendar.account_id.clone(),
                calendar.calendar_id.clone(),
                key.to_owned(),
            ))
            .or_insert_with(|| Draft {
                event: Some(Event {
                    id,
                    title: draft.title,
                    location: draft.location,
                    description: draft.description,
                    attendees: draft.attendees,
                    start: draft.range.start,
                    end: draft.range.end,
                    status: EventStatus::Tentative,
                    transparent: false,
                }),
                revision: 1,
                applied_updates: BTreeSet::new(),
            });
        if entry.event.is_none() {
            return Err(GoogleCalendarError::DraftDeleted);
        }
        Ok(reference)
    }

    /// Sustituye el contenido una sola vez por clave: repetir la clave no cambia nada,
    /// aunque traiga otro contenido.
    fn update_draft(
        &mut self,
        reference: &EventRef,
        key: (String, String, String),
        idempotency_key: &str,
        draft: CalendarEventDraft,
    ) -> Result<CalendarEvent, GoogleCalendarError> {
        let entry = self
            .drafts
            .get_mut(&key)
            .ok_or(GoogleCalendarError::DraftNotFound)?;
        let event = entry
            .event
            .as_mut()
            .ok_or(GoogleCalendarError::DraftDeleted)?;
        if !entry.applied_updates.contains(idempotency_key) {
            event.title = draft.title;
            event.location = draft.location;
            event.description = draft.description;
            event.attendees = draft.attendees;
            event.start = draft.range.start;
            event.end = draft.range.end;
            entry.revision += 1;
            entry.applied_updates.insert(idempotency_key.to_owned());
        }
        let current = event.clone();
        Ok(self.view(&reference.calendar, &current))
    }

    /// Borra el contenido y deja la marca; repetirlo no cambia nada.
    fn delete_draft(
        &mut self,
        key: (String, String, String),
    ) -> Result<DraftDeletion, GoogleCalendarError> {
        let entry = self
            .drafts
            .get_mut(&key)
            .ok_or(GoogleCalendarError::DraftNotFound)?;
        Ok(match entry.event.take() {
            Some(_) => {
                entry.revision += 1;
                entry.applied_updates.clear();
                DraftDeletion::Deleted
            }
            None => DraftDeletion::AlreadyDeleted,
        })
    }
}

fn calendar_key(calendar: &CalendarRef) -> (String, String) {
    (calendar.account_id.clone(), calendar.calendar_id.clone())
}

/// Clave del borrador en el doble a partir de su referencia, sin consultarlo. `None` si
/// la referencia no es de un borrador local.
fn draft_key(reference: &EventRef) -> Option<(String, String, String)> {
    let key = reference.event_id.strip_prefix(DRAFT_PREFIX)?;
    (!key.is_empty()).then(|| {
        (
            reference.calendar.account_id.clone(),
            reference.calendar.calendar_id.clone(),
            key.to_owned(),
        )
    })
}

fn check_idempotency_key(key: &str) -> Result<(), GoogleCalendarError> {
    if key.is_empty() || key.len() > 200 {
        return Err(GoogleCalendarError::InvalidIdempotencyKey);
    }
    Ok(())
}

/// Lo que recibe el consumidor: lecturas y borradores locales, con concesión revalidada.
pub struct GoogleCalendarCatalog {
    registry: Arc<Registry>,
    source: Mutex<MemoryGoogleCalendar>,
}

impl std::fmt::Debug for GoogleCalendarCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GoogleCalendarCatalog([oculto])")
    }
}

impl GoogleCalendarCatalog {
    fn source(&self) -> MutexGuard<'_, MemoryGoogleCalendar> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Crea un borrador local idempotente. La misma clave en cuenta/calendario devuelve la
    /// misma referencia y conserva el primer contenido. No hay publicación ni acceso a red.
    pub fn create_draft(
        &self,
        grant: &GoogleCalendarGrant,
        calendar: &CalendarRef,
        idempotency_key: &str,
        draft: CalendarEventDraft,
    ) -> Result<EventRef, GoogleCalendarError> {
        check_idempotency_key(idempotency_key)?;
        // La validación del grant ocurre antes de mutar/consultar los datos del doble.
        let mut memory = self.source();
        self.registry
            .validate(grant, calendar, Operation::CreateDraft, &memory)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        memory.create_draft(calendar, idempotency_key, draft)
    }

    /// Lee un borrador local por su referencia. Requiere una concesión `ReadDraft` para
    /// el mismo calendario; los borradores no aparecen en `list_events` ni en `get_event`.
    /// Un borrador eliminado es `Ok(None)`.
    pub fn get_draft(
        &self,
        grant: &GoogleCalendarGrant,
        reference: &EventRef,
    ) -> Result<Option<CalendarEvent>, GoogleCalendarError> {
        let memory = self.source();
        self.registry
            .validate(grant, &reference.calendar, Operation::ReadDraft, &memory)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(draft_key(reference)
            .and_then(|key| memory.drafts.get(&key))
            .and_then(|draft| draft.event.as_ref())
            .map(|event| memory.view(&reference.calendar, event)))
    }

    /// Sustituye el contenido de un borrador local. Requiere una concesión `UpdateDraft`
    /// para el calendario de la referencia. Cada clave de idempotencia se aplica una sola
    /// vez por borrador: un reintento devuelve el estado actual sin volver a cambiarlo.
    /// Solo toca la memoria local; no hay evento publicado que editar.
    pub fn update_draft(
        &self,
        grant: &GoogleCalendarGrant,
        reference: &EventRef,
        idempotency_key: &str,
        draft: CalendarEventDraft,
    ) -> Result<CalendarEvent, GoogleCalendarError> {
        check_idempotency_key(idempotency_key)?;
        let mut memory = self.source();
        self.registry
            .validate(grant, &reference.calendar, Operation::UpdateDraft, &memory)?;
        let key = draft_key(reference).ok_or(GoogleCalendarError::DraftNotFound)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        memory.update_draft(reference, key, idempotency_key, draft)
    }

    /// Elimina un borrador local. Requiere una concesión `DeleteDraft` para el calendario
    /// de la referencia. Repetirlo devuelve [`DraftDeletion::AlreadyDeleted`] sin cambios.
    /// No cancela ningún evento en Google: el borrador nunca se publicó.
    pub fn delete_draft(
        &self,
        grant: &GoogleCalendarGrant,
        reference: &EventRef,
    ) -> Result<DraftDeletion, GoogleCalendarError> {
        let mut memory = self.source();
        self.registry
            .validate(grant, &reference.calendar, Operation::DeleteDraft, &memory)?;
        let key = draft_key(reference).ok_or(GoogleCalendarError::DraftNotFound)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        memory.delete_draft(key)
    }

    /// Eventos no cancelados del calendario que se solapan con el rango, ordenados por
    /// inicio, fin e ID. Repetir la consulta devuelve lo mismo.
    pub fn list_events(
        &self,
        grant: &GoogleCalendarGrant,
        calendar: &CalendarRef,
        range: &TimeRange,
    ) -> Result<Vec<CalendarEvent>, GoogleCalendarError> {
        let memory = self.source();
        self.registry
            .validate(grant, calendar, Operation::ReadEvents, &memory)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        let mut events: Vec<CalendarEvent> = memory
            .events_in(calendar)
            .filter(|event| event.status != EventStatus::Cancelled)
            .filter(|event| range.overlaps(event.start, event.end))
            .map(|event| memory.view(calendar, event))
            .collect();
        events.sort_by(|a, b| {
            (a.start, a.end, &a.reference.event_id).cmp(&(b.start, b.end, &b.reference.event_id))
        });
        Ok(events)
    }

    /// Un evento por su referencia, o `None` si el doble no lo tiene.
    pub fn get_event(
        &self,
        grant: &GoogleCalendarGrant,
        event: &EventRef,
    ) -> Result<Option<CalendarEvent>, GoogleCalendarError> {
        let memory = self.source();
        self.registry
            .validate(grant, &event.calendar, Operation::ReadEvents, &memory)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(memory
            .events
            .get(&(
                event.calendar.account_id.clone(),
                event.calendar.calendar_id.clone(),
                event.event_id.clone(),
            ))
            .map(|found| memory.view(&event.calendar, found)))
    }

    /// Franjas ocupadas del calendario dentro del rango, recortadas y fusionadas. Cuentan
    /// los eventos confirmados o provisionales que no son transparentes.
    pub fn free_busy(
        &self,
        grant: &GoogleCalendarGrant,
        calendar: &CalendarRef,
        range: &TimeRange,
    ) -> Result<Vec<BusySlot>, GoogleCalendarError> {
        let memory = self.source();
        self.registry
            .validate(grant, calendar, Operation::ReadFreeBusy, &memory)?;
        memory.lookups.fetch_add(1, Ordering::SeqCst);
        let mut slots: Vec<BusySlot> = memory
            .events_in(calendar)
            .filter(|event| event.status != EventStatus::Cancelled && !event.transparent)
            .filter(|event| range.overlaps(event.start, event.end))
            .map(|event| BusySlot {
                start: event.start.max(range.start),
                end: event.end.min(range.end),
            })
            .collect();
        slots.sort_by_key(|slot| (slot.start, slot.end));
        let mut merged: Vec<BusySlot> = Vec::with_capacity(slots.len());
        for slot in slots {
            match merged.last_mut() {
                Some(last) if slot.start <= last.end => last.end = last.end.max(slot.end),
                _ => merged.push(slot),
            }
        }
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600;

    fn account(id: &str, status: AccessStatus) -> Account {
        Account {
            id: id.into(),
            status,
        }
    }

    fn calendar(id: &str, operations: &[Operation]) -> Calendar {
        Calendar {
            id: id.into(),
            time_zone: "Europe/Madrid".into(),
            operations: operations.iter().copied().collect(),
        }
    }

    fn event(id: &str, start: Instant, end: Instant) -> Event {
        Event {
            id: id.into(),
            title: Some(format!("Reunión {id}")),
            location: Some("Sala ficticia".into()),
            description: Some("Texto sintético".into()),
            attendees: vec!["persona@example.test".into()],
            start,
            end,
            status: EventStatus::Confirmed,
            transparent: false,
        }
    }

    const BOTH: &[Operation] = &[
        Operation::ReadEvents,
        Operation::ReadFreeBusy,
        Operation::CreateDraft,
        Operation::ReadDraft,
        Operation::UpdateDraft,
        Operation::DeleteDraft,
    ];

    /// Dos cuentas activas; cada una con un calendario `primary` (mismo ID) y la A además
    /// con `work`. Cada calendario tiene un evento propio.
    struct Fixture {
        memory: MemoryGoogleCalendar,
        a_primary: CalendarRef,
        a_work: CalendarRef,
        b_primary: CalendarRef,
    }

    fn fixture() -> Fixture {
        let mut memory = MemoryGoogleCalendar::default();
        let a = memory.add_account(account("acct-a", AccessStatus::Active));
        let b = memory.add_account(account("acct-b", AccessStatus::Active));
        let a_primary = memory.add_calendar(&a, calendar("primary", BOTH)).unwrap();
        let a_work = memory.add_calendar(&a, calendar("work", BOTH)).unwrap();
        let b_primary = memory.add_calendar(&b, calendar("primary", BOTH)).unwrap();
        memory
            .add_event(&a_primary, event("a-1", 10 * HOUR, 11 * HOUR))
            .unwrap();
        memory
            .add_event(&a_work, event("w-1", 10 * HOUR, 11 * HOUR))
            .unwrap();
        memory
            .add_event(&b_primary, event("b-1", 10 * HOUR, 11 * HOUR))
            .unwrap();
        Fixture {
            memory,
            a_primary,
            a_work,
            b_primary,
        }
    }

    fn day() -> TimeRange {
        TimeRange::new(0, 24 * HOUR).unwrap()
    }

    fn titles(events: &[CalendarEvent]) -> Vec<&str> {
        events.iter().filter_map(|e| e.title.as_deref()).collect()
    }

    #[test]
    fn grant_reads_only_its_own_account_and_calendar() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadEvents)]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(f.memory);

        let own = catalog.list_events(&grant, &f.a_primary, &day()).unwrap();
        assert_eq!(titles(&own), ["Reunión a-1"]);
        assert_eq!(own[0].reference.calendar(), &f.a_primary);
        assert_eq!(own[0].time_zone, "Europe/Madrid");

        // Mismo ID de calendario en otra cuenta, y otro calendario de la misma cuenta.
        let before = catalog.source().lookups();
        for other in [&f.b_primary, &f.a_work] {
            assert_eq!(
                catalog.list_events(&grant, other, &day()),
                Err(GoogleCalendarError::OutOfScope)
            );
        }
        assert_eq!(catalog.source().lookups(), before);
    }

    #[test]
    fn policy_is_explicit_per_calendar_and_operation() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadFreeBusy)]);
        assert!(
            auth.authorize(&f.memory, &f.a_primary, Operation::ReadFreeBusy)
                .is_ok()
        );
        for (calendar, operation) in [
            (&f.a_primary, Operation::ReadEvents),
            (&f.a_work, Operation::ReadFreeBusy),
            (&f.b_primary, Operation::ReadFreeBusy),
        ] {
            assert_eq!(
                auth.authorize(&f.memory, calendar, operation).unwrap_err(),
                GoogleCalendarError::NotInPolicy
            );
        }
    }

    #[test]
    fn free_busy_grant_does_not_read_event_contents() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadFreeBusy)]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadFreeBusy)
            .unwrap();
        let reference = EventRef {
            calendar: f.a_primary.clone(),
            event_id: "a-1".into(),
        };
        let catalog = auth.catalog(f.memory);
        assert_eq!(
            catalog.free_busy(&grant, &f.a_primary, &day()).unwrap(),
            [BusySlot {
                start: 10 * HOUR,
                end: 11 * HOUR
            }]
        );
        let before = catalog.source().lookups();
        assert_eq!(
            catalog.list_events(&grant, &f.a_primary, &day()),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(
            catalog.get_event(&grant, &reference),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(catalog.source().lookups(), before);
    }

    #[test]
    fn calendar_shared_as_free_busy_only_cannot_be_granted_event_reads() {
        let mut memory = MemoryGoogleCalendar::default();
        let a = memory.add_account(account("acct-a", AccessStatus::Active));
        let shared = memory
            .add_calendar(&a, calendar("shared", &[Operation::ReadFreeBusy]))
            .unwrap();
        // Aunque la política lo incluya, el calendario no permite leer contenido.
        let auth = GoogleCalendarAuthorizer::new([
            (shared.clone(), Operation::ReadEvents),
            (shared.clone(), Operation::ReadFreeBusy),
        ]);
        assert_eq!(
            auth.authorize(&memory, &shared, Operation::ReadEvents)
                .unwrap_err(),
            GoogleCalendarError::OperationUnavailable
        );
        assert!(
            auth.authorize(&memory, &shared, Operation::ReadFreeBusy)
                .is_ok()
        );
    }

    #[test]
    fn revoked_or_expired_after_grant_blocks_every_read_before_the_double() {
        for (status, expected) in [
            (AccessStatus::Revoked, GoogleCalendarError::AccessRevoked),
            (AccessStatus::Expired, GoogleCalendarError::AccessExpired),
        ] {
            let f = fixture();
            let auth = GoogleCalendarAuthorizer::new([
                (f.a_primary.clone(), Operation::ReadEvents),
                (f.a_primary.clone(), Operation::ReadFreeBusy),
            ]);
            let events = auth
                .authorize(&f.memory, &f.a_primary, Operation::ReadEvents)
                .unwrap();
            let busy = auth
                .authorize(&f.memory, &f.a_primary, Operation::ReadFreeBusy)
                .unwrap();
            let catalog = auth.catalog(f.memory);
            let listed = catalog.list_events(&events, &f.a_primary, &day()).unwrap();
            catalog
                .source()
                .accounts
                .insert("acct-a".into(), account("acct-a", status));
            let before = catalog.source().lookups();
            assert_eq!(
                catalog.list_events(&events, &f.a_primary, &day()),
                Err(expected)
            );
            assert_eq!(
                catalog.get_event(&events, &listed[0].reference),
                Err(expected)
            );
            assert_eq!(
                catalog.free_busy(&busy, &f.a_primary, &day()),
                Err(expected)
            );
            assert_eq!(catalog.source().lookups(), before);
            // Y no se emiten concesiones nuevas.
            assert_eq!(
                auth.authorize(&catalog.source(), &f.a_primary, Operation::ReadEvents)
                    .unwrap_err(),
                expected
            );
        }
    }

    #[test]
    fn grant_from_another_authorizer_is_rejected() {
        let f = fixture();
        let other = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadEvents)]);
        let other_auth =
            GoogleCalendarAuthorizer::new([(other.a_primary.clone(), Operation::ReadEvents)]);
        let foreign = other_auth
            .authorize(&other.memory, &other.a_primary, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        assert_eq!(
            catalog.list_events(&foreign, &f.a_primary, &day()),
            Err(GoogleCalendarError::ForeignGrant)
        );
        assert_eq!(catalog.source().lookups(), 0);
    }

    #[test]
    fn range_is_half_open_and_validated() {
        assert_eq!(TimeRange::new(5, 5), Err(GoogleCalendarError::InvalidRange));
        assert_eq!(TimeRange::new(6, 5), Err(GoogleCalendarError::InvalidRange));
        assert_eq!(
            TimeRange::new(i64::MIN, i64::MAX),
            Err(GoogleCalendarError::InvalidRange)
        );
        assert_eq!(
            TimeRange::new(0, MAX_CALENDAR_HORIZON_SECONDS + 1),
            Err(GoogleCalendarError::RangeTooWide)
        );
        assert!(TimeRange::new(0, MAX_CALENDAR_HORIZON_SECONDS).is_ok());

        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadEvents)]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        // El evento es [10h, 11h): un rango que acaba en 10h o empieza en 11h no lo toca.
        let read = |start, end| {
            catalog
                .list_events(&grant, &f.a_primary, &TimeRange::new(start, end).unwrap())
                .unwrap()
                .len()
        };
        assert_eq!(read(0, 10 * HOUR), 0);
        assert_eq!(read(11 * HOUR, 12 * HOUR), 0);
        assert_eq!(read(10 * HOUR, 10 * HOUR + 1), 1);
        assert_eq!(read(11 * HOUR - 1, 12 * HOUR), 1);
    }

    #[test]
    fn free_busy_clips_merges_and_skips_cancelled_and_transparent_events() {
        let mut memory = MemoryGoogleCalendar::default();
        let a = memory.add_account(account("acct-a", AccessStatus::Active));
        let cal = memory.add_calendar(&a, calendar("primary", BOTH)).unwrap();
        let mut seed = |e: Event| memory.add_event(&cal, e).unwrap();
        seed(event("early", 8 * HOUR, 10 * HOUR)); // se recorta por el inicio
        seed(event("overlap-1", 12 * HOUR, 13 * HOUR));
        seed(event("overlap-2", 12 * HOUR + 1800, 14 * HOUR));
        seed(event("adjacent", 14 * HOUR, 15 * HOUR)); // contigua: se fusiona
        let mut tentative = event("tentative", 16 * HOUR, 17 * HOUR);
        tentative.status = EventStatus::Tentative;
        seed(tentative);
        let mut cancelled = event("cancelled", 18 * HOUR, 19 * HOUR);
        cancelled.status = EventStatus::Cancelled;
        seed(cancelled);
        let mut free = event("free", 20 * HOUR, 21 * HOUR);
        free.transparent = true;
        seed(free);

        let auth = GoogleCalendarAuthorizer::new([(cal.clone(), Operation::ReadFreeBusy)]);
        let grant = auth
            .authorize(&memory, &cal, Operation::ReadFreeBusy)
            .unwrap();
        let catalog = auth.catalog(memory);
        let range = TimeRange::new(9 * HOUR, 22 * HOUR).unwrap();
        assert_eq!(
            catalog.free_busy(&grant, &cal, &range).unwrap(),
            [
                BusySlot {
                    start: 9 * HOUR,
                    end: 10 * HOUR
                },
                BusySlot {
                    start: 12 * HOUR,
                    end: 15 * HOUR
                },
                BusySlot {
                    start: 16 * HOUR,
                    end: 17 * HOUR
                },
            ]
        );
    }

    #[test]
    fn missing_data_is_reported_as_absent_not_invented() {
        let mut f = fixture();
        let mut bare = event("bare", 2 * HOUR, 3 * HOUR);
        bare.title = None;
        bare.location = None;
        bare.description = None;
        bare.attendees.clear();
        f.memory.add_event(&f.a_primary, bare).unwrap();
        let mut cancelled = event("gone", 4 * HOUR, 5 * HOUR);
        cancelled.status = EventStatus::Cancelled;
        let gone = f.memory.add_event(&f.a_primary, cancelled).unwrap();

        // Un calendario y una cuenta sin sembrar no se pueden autorizar.
        let ghost = CalendarRef {
            account_id: "acct-a".into(),
            calendar_id: "ghost".into(),
        };
        let ghost_account = CalendarRef {
            account_id: "acct-ghost".into(),
            calendar_id: "primary".into(),
        };
        let auth = GoogleCalendarAuthorizer::new([
            (f.a_primary.clone(), Operation::ReadEvents),
            (ghost.clone(), Operation::ReadEvents),
            (ghost_account.clone(), Operation::ReadEvents),
        ]);
        assert_eq!(
            auth.authorize(&f.memory, &ghost, Operation::ReadEvents)
                .unwrap_err(),
            GoogleCalendarError::UnknownCalendar
        );
        assert_eq!(
            auth.authorize(&f.memory, &ghost_account, Operation::ReadEvents)
                .unwrap_err(),
            GoogleCalendarError::UnknownAccount
        );
        assert_eq!(
            f.memory.add_event(&ghost, event("x", 0, 1)).unwrap_err(),
            GoogleCalendarError::UnknownCalendar
        );

        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        let listed = catalog.list_events(&grant, &f.a_primary, &day()).unwrap();
        // El evento sin datos sale sin inventarlos; el cancelado no aparece en la lista.
        assert_eq!(listed.len(), 2);
        let bare = &listed[0];
        assert_eq!(
            (&bare.title, &bare.location, &bare.description),
            (&None, &None, &None)
        );
        assert!(bare.attendees.is_empty());
        // Un rango sin eventos devuelve vacío, no error.
        let empty = TimeRange::new(20 * HOUR, 21 * HOUR).unwrap();
        assert!(
            catalog
                .list_events(&grant, &f.a_primary, &empty)
                .unwrap()
                .is_empty()
        );
        // Un evento que el doble no tiene es `None`; el cancelado se lee con su estado.
        let missing = EventRef {
            calendar: f.a_primary.clone(),
            event_id: "missing".into(),
        };
        assert_eq!(catalog.get_event(&grant, &missing), Ok(None));
        assert_eq!(
            catalog.get_event(&grant, &gone).unwrap().map(|e| e.status),
            Some(EventStatus::Cancelled)
        );
    }

    #[test]
    fn reads_and_reseeding_are_idempotent_and_deterministic() {
        let mut f = fixture();
        // Sembrar dos veces el mismo ID sustituye, no duplica.
        f.memory
            .add_event(&f.a_primary, event("z-late", 15 * HOUR, 16 * HOUR))
            .unwrap();
        f.memory
            .add_event(&f.a_primary, event("z-late", 15 * HOUR, 16 * HOUR))
            .unwrap();
        // Mismo inicio que a-1 pero fin anterior: va antes; mismo intervalo, orden por ID.
        f.memory
            .add_event(&f.a_primary, event("short", 10 * HOUR, 10 * HOUR + 60))
            .unwrap();
        f.memory
            .add_event(&f.a_primary, event("a-0", 10 * HOUR, 11 * HOUR))
            .unwrap();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::ReadEvents)]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        let first = catalog.list_events(&grant, &f.a_primary, &day()).unwrap();
        let second = catalog.list_events(&grant, &f.a_primary, &day()).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            titles(&first),
            [
                "Reunión short",
                "Reunión a-0",
                "Reunión a-1",
                "Reunión z-late"
            ]
        );
        assert_eq!(
            catalog.get_event(&grant, &first[2].reference),
            catalog.get_event(&grant, &first[2].reference)
        );
    }

    #[test]
    fn local_draft_is_idempotent_scoped_and_redacted() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([
            (f.a_primary.clone(), Operation::CreateDraft),
            (f.a_primary.clone(), Operation::ReadDraft),
            (f.b_primary.clone(), Operation::CreateDraft),
        ]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::CreateDraft)
            .unwrap();
        let other_grant = auth
            .authorize(&f.memory, &f.b_primary, Operation::CreateDraft)
            .unwrap();
        let read_grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadDraft)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        let payload = || CalendarEventDraft {
            title: Some("SENTINEL_TITULO_PRIVADO".into()),
            location: Some("SENTINEL_UBICACION_PRIVADA".into()),
            description: Some("SENTINEL_NOTAS_PRIVADAS".into()),
            attendees: vec!["SENTINEL_PERSONA_PRIVADA".into()],
            range: TimeRange::new(4 * HOUR, 5 * HOUR).unwrap(),
        };
        let first = catalog
            .create_draft(&grant, &f.a_primary, "request-1", payload())
            .unwrap();
        let before = catalog.source().drafts.len();
        let again = catalog
            .create_draft(&grant, &f.a_primary, "request-1", payload())
            .unwrap();
        assert_eq!(first, again);
        let recovered = catalog.get_draft(&read_grant, &first).unwrap().unwrap();
        assert_eq!(recovered.title.as_deref(), Some("SENTINEL_TITULO_PRIVADO"));
        assert_eq!(recovered.attendees, ["SENTINEL_PERSONA_PRIVADA"]);
        assert_eq!(catalog.source().drafts.len(), before);
        assert_eq!(catalog.source().events.len(), 3);
        let count = catalog.source().lookups();
        assert_eq!(
            catalog.create_draft(&grant, &f.b_primary, "request-2", payload()),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(
            catalog.get_draft(&grant, &first),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(
            catalog.create_draft(&grant, &f.a_primary, "", payload()),
            Err(GoogleCalendarError::InvalidIdempotencyKey)
        );
        assert_eq!(catalog.source().lookups(), count);
        let rendered = format!("{:?} {:#?}", payload(), catalog);
        for secret in [
            "SENTINEL_TITULO_PRIVADO",
            "SENTINEL_UBICACION_PRIVADA",
            "SENTINEL_NOTAS_PRIVADAS",
            "SENTINEL_PERSONA_PRIVADA",
        ] {
            assert!(!rendered.contains(secret));
        }
        assert!(
            catalog
                .create_draft(&other_grant, &f.b_primary, "request-1", payload())
                .is_ok()
        );
    }

    #[test]
    fn draft_denial_revocation_and_invalid_range_precede_double_access() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([(f.a_primary.clone(), Operation::CreateDraft)]);
        let grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::CreateDraft)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        let payload = CalendarEventDraft {
            title: None,
            location: None,
            description: None,
            attendees: vec![],
            range: TimeRange::new(0, HOUR).unwrap(),
        };
        assert_eq!(TimeRange::new(5, 5), Err(GoogleCalendarError::InvalidRange));
        assert_eq!(
            TimeRange::new(0, MAX_CALENDAR_HORIZON_SECONDS + 1),
            Err(GoogleCalendarError::RangeTooWide)
        );
        let count = catalog.source().lookups();
        assert_eq!(
            catalog.create_draft(&grant, &f.a_work, "key", payload.clone()),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(catalog.source().lookups(), count);
        catalog
            .source()
            .accounts
            .insert("acct-a".into(), account("acct-a", AccessStatus::Revoked));
        assert_eq!(
            catalog.create_draft(&grant, &f.a_primary, "key", payload),
            Err(GoogleCalendarError::AccessRevoked)
        );
        assert_eq!(catalog.source().lookups(), count);
    }

    #[test]
    fn draft_read_denial_and_revocation_precede_double_access() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new([
            (f.a_primary.clone(), Operation::CreateDraft),
            (f.a_primary.clone(), Operation::ReadDraft),
        ]);
        let create_grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::CreateDraft)
            .unwrap();
        let read_grant = auth
            .authorize(&f.memory, &f.a_primary, Operation::ReadDraft)
            .unwrap();
        let catalog = auth.catalog(f.memory);
        let draft = CalendarEventDraft {
            title: Some("Borrador sintético".into()),
            location: None,
            description: None,
            attendees: vec![],
            range: TimeRange::new(HOUR, 2 * HOUR).unwrap(),
        };
        let reference = catalog
            .create_draft(&create_grant, &f.a_primary, "read-check", draft)
            .unwrap();

        let count = catalog.source().lookups();
        assert_eq!(
            catalog.get_draft(&create_grant, &reference),
            Err(GoogleCalendarError::OutOfScope)
        );
        assert_eq!(catalog.source().lookups(), count);

        catalog
            .source()
            .accounts
            .insert("acct-a".into(), account("acct-a", AccessStatus::Revoked));
        assert_eq!(
            catalog.get_draft(&read_grant, &reference),
            Err(GoogleCalendarError::AccessRevoked)
        );
        assert_eq!(catalog.source().lookups(), count);
    }

    fn draft_payload(title: &str, start: Instant) -> CalendarEventDraft {
        CalendarEventDraft {
            title: Some(title.into()),
            location: None,
            description: None,
            attendees: vec![],
            range: TimeRange::new(start, start + HOUR).unwrap(),
        }
    }

    type DraftSnapshot = Vec<(
        (String, String, String),
        u64,
        usize,
        Option<(Option<String>, Instant)>,
    )>;

    /// Estado completo de los borradores, para comprobar que un rechazo no cambia nada.
    fn drafts_snapshot(catalog: &GoogleCalendarCatalog) -> DraftSnapshot {
        catalog
            .source()
            .drafts
            .iter()
            .map(|(key, draft)| {
                (
                    key.clone(),
                    draft.revision,
                    draft.applied_updates.len(),
                    draft.event.as_ref().map(|e| (e.title.clone(), e.start)),
                )
            })
            .collect()
    }

    /// Concesiones de las cuatro operaciones de borrador sobre un calendario.
    struct DraftGrants {
        create: GoogleCalendarGrant,
        read: GoogleCalendarGrant,
        update: GoogleCalendarGrant,
        delete: GoogleCalendarGrant,
    }

    fn draft_grants(
        auth: &GoogleCalendarAuthorizer,
        memory: &MemoryGoogleCalendar,
        calendar: &CalendarRef,
    ) -> DraftGrants {
        let grant = |operation| auth.authorize(memory, calendar, operation).unwrap();
        DraftGrants {
            create: grant(Operation::CreateDraft),
            read: grant(Operation::ReadDraft),
            update: grant(Operation::UpdateDraft),
            delete: grant(Operation::DeleteDraft),
        }
    }

    fn draft_policy(calendars: &[&CalendarRef]) -> Vec<(CalendarRef, Operation)> {
        calendars
            .iter()
            .flat_map(|calendar| {
                [
                    Operation::CreateDraft,
                    Operation::ReadDraft,
                    Operation::UpdateDraft,
                    Operation::DeleteDraft,
                ]
                .map(|operation| ((*calendar).clone(), operation))
            })
            .collect()
    }

    #[test]
    fn draft_update_and_delete_are_local_and_idempotent() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary]));
        let g = draft_grants(&auth, &f.memory, &f.a_primary);
        let catalog = auth.catalog(f.memory);
        let reference = catalog
            .create_draft(&g.create, &f.a_primary, "new", draft_payload("v1", HOUR))
            .unwrap();

        let updated = catalog
            .update_draft(
                &g.update,
                &reference,
                "edit-1",
                draft_payload("v2", 2 * HOUR),
            )
            .unwrap();
        assert_eq!(updated.reference, reference);
        assert_eq!(updated.title.as_deref(), Some("v2"));
        assert_eq!((updated.start, updated.end), (2 * HOUR, 3 * HOUR));
        assert_eq!(updated.status, EventStatus::Tentative);
        let after_first = drafts_snapshot(&catalog);
        assert_eq!(after_first[0].1, 2);

        // Reintento con la misma clave, aunque traiga otro contenido: no cambia nada.
        let retried = catalog
            .update_draft(&g.update, &reference, "edit-1", draft_payload("otro", 0))
            .unwrap();
        assert_eq!(retried, updated);
        assert_eq!(drafts_snapshot(&catalog), after_first);

        // Una clave nueva sí aplica; reintentar la antigua después no la reaplica.
        catalog
            .update_draft(&g.update, &reference, "edit-2", draft_payload("v3", HOUR))
            .unwrap();
        let after_second = drafts_snapshot(&catalog);
        catalog
            .update_draft(
                &g.update,
                &reference,
                "edit-1",
                draft_payload("v2", 2 * HOUR),
            )
            .unwrap();
        assert_eq!(drafts_snapshot(&catalog), after_second);
        assert_eq!(
            catalog
                .get_draft(&g.read, &reference)
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("v3")
        );

        // Eliminar es local e idempotente, y no toca los eventos publicados.
        assert_eq!(
            catalog.delete_draft(&g.delete, &reference),
            Ok(DraftDeletion::Deleted)
        );
        let after_delete = drafts_snapshot(&catalog);
        assert_eq!(
            catalog.delete_draft(&g.delete, &reference),
            Ok(DraftDeletion::AlreadyDeleted)
        );
        assert_eq!(drafts_snapshot(&catalog), after_delete);
        assert_eq!(after_delete.len(), 1);
        assert!(after_delete[0].3.is_none(), "el contenido no se conserva");
        assert_eq!(catalog.source().events.len(), 3);
        assert!(
            catalog
                .source()
                .events
                .values()
                .all(|e| e.status == EventStatus::Confirmed)
        );

        // Tras eliminar: no se lee, no se edita y la clave de creación no lo resucita.
        assert_eq!(catalog.get_draft(&g.read, &reference), Ok(None));
        assert_eq!(
            catalog.update_draft(&g.update, &reference, "edit-3", draft_payload("v4", 0)),
            Err(GoogleCalendarError::DraftDeleted)
        );
        assert_eq!(
            catalog.create_draft(&g.create, &f.a_primary, "new", draft_payload("v5", 0)),
            Err(GoogleCalendarError::DraftDeleted)
        );
        assert_eq!(drafts_snapshot(&catalog), after_delete);
    }

    #[test]
    fn draft_update_and_delete_are_isolated_per_account_and_calendar() {
        let f = fixture();
        let auth =
            GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary, &f.a_work, &f.b_primary]));
        let a = draft_grants(&auth, &f.memory, &f.a_primary);
        let work = draft_grants(&auth, &f.memory, &f.a_work);
        let b = draft_grants(&auth, &f.memory, &f.b_primary);
        let catalog = auth.catalog(f.memory);
        // Misma clave en los tres calendarios: son tres borradores distintos.
        let a_ref = catalog
            .create_draft(&a.create, &f.a_primary, "same", draft_payload("A", HOUR))
            .unwrap();
        let work_ref = catalog
            .create_draft(&work.create, &f.a_work, "same", draft_payload("W", HOUR))
            .unwrap();
        let b_ref = catalog
            .create_draft(&b.create, &f.b_primary, "same", draft_payload("B", HOUR))
            .unwrap();

        let before = drafts_snapshot(&catalog);
        let count = catalog.source().lookups();
        // Concesiones de otro calendario u otra cuenta sobre la referencia de A.
        for grant in [&work.update, &b.update] {
            assert_eq!(
                catalog.update_draft(grant, &a_ref, "x", draft_payload("Z", 0)),
                Err(GoogleCalendarError::OutOfScope)
            );
        }
        for grant in [&work.delete, &b.delete] {
            assert_eq!(
                catalog.delete_draft(grant, &a_ref),
                Err(GoogleCalendarError::OutOfScope)
            );
        }
        assert_eq!(catalog.source().lookups(), count);
        assert_eq!(drafts_snapshot(&catalog), before);

        // Editar y eliminar A deja intactos W y B.
        catalog
            .update_draft(&a.update, &a_ref, "x", draft_payload("A2", HOUR))
            .unwrap();
        catalog.delete_draft(&a.delete, &a_ref).unwrap();
        for (grant, reference, title) in [(&work.read, &work_ref, "W"), (&b.read, &b_ref, "B")] {
            assert_eq!(
                catalog
                    .get_draft(grant, reference)
                    .unwrap()
                    .unwrap()
                    .title
                    .as_deref(),
                Some(title)
            );
        }

        // Un evento publicado dentro del ámbito no es un borrador: no se edita ni borra.
        let published = EventRef {
            calendar: f.a_primary.clone(),
            event_id: "a-1".into(),
        };
        let unknown = EventRef {
            calendar: f.a_primary.clone(),
            event_id: format!("{DRAFT_PREFIX}nunca-creado"),
        };
        let count = catalog.source().lookups();
        assert_eq!(
            catalog.update_draft(&a.update, &published, "y", draft_payload("Z", 0)),
            Err(GoogleCalendarError::DraftNotFound)
        );
        assert_eq!(
            catalog.delete_draft(&a.delete, &published),
            Err(GoogleCalendarError::DraftNotFound)
        );
        assert_eq!(catalog.source().lookups(), count);
        assert_eq!(
            catalog.delete_draft(&a.delete, &unknown),
            Err(GoogleCalendarError::DraftNotFound)
        );
        assert_eq!(catalog.source().events.len(), 3);
    }

    #[test]
    fn draft_update_and_delete_require_the_exact_operation() {
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary]));
        let g = draft_grants(&auth, &f.memory, &f.a_primary);
        let catalog = auth.catalog(f.memory);
        let reference = catalog
            .create_draft(&g.create, &f.a_primary, "k", draft_payload("v1", HOUR))
            .unwrap();
        let before = drafts_snapshot(&catalog);
        let count = catalog.source().lookups();
        for grant in [&g.create, &g.read, &g.delete] {
            assert_eq!(
                catalog.update_draft(grant, &reference, "u", draft_payload("Z", 0)),
                Err(GoogleCalendarError::OutOfScope)
            );
        }
        for grant in [&g.create, &g.read, &g.update] {
            assert_eq!(
                catalog.delete_draft(grant, &reference),
                Err(GoogleCalendarError::OutOfScope)
            );
        }
        // Una clave no válida se rechaza antes incluso de mirar la concesión.
        for key in [String::new(), "k".repeat(201)] {
            assert_eq!(
                catalog.update_draft(&g.update, &reference, &key, draft_payload("Z", 0)),
                Err(GoogleCalendarError::InvalidIdempotencyKey)
            );
        }
        assert_eq!(catalog.source().lookups(), count);
        assert_eq!(drafts_snapshot(&catalog), before);
    }

    #[test]
    fn draft_update_and_delete_permissions_are_explicit() {
        let mut memory = MemoryGoogleCalendar::default();
        let a = memory.add_account(account("acct-a", AccessStatus::Active));
        // El calendario permite crear y leer borradores, pero no editarlos ni borrarlos.
        let limited = memory
            .add_calendar(
                &a,
                calendar("limited", &[Operation::CreateDraft, Operation::ReadDraft]),
            )
            .unwrap();
        let full = memory.add_calendar(&a, calendar("full", BOTH)).unwrap();
        let auth = GoogleCalendarAuthorizer::new([
            (limited.clone(), Operation::UpdateDraft),
            (limited.clone(), Operation::DeleteDraft),
            (full.clone(), Operation::CreateDraft),
        ]);
        for operation in [Operation::UpdateDraft, Operation::DeleteDraft] {
            assert_eq!(
                auth.authorize(&memory, &limited, operation).unwrap_err(),
                GoogleCalendarError::OperationUnavailable
            );
            // Que el calendario lo permita no basta: la política no lo nombra.
            assert_eq!(
                auth.authorize(&memory, &full, operation).unwrap_err(),
                GoogleCalendarError::NotInPolicy
            );
        }
    }

    #[test]
    fn draft_update_and_delete_revalidate_access_before_the_double() {
        for (status, expected) in [
            (AccessStatus::Revoked, GoogleCalendarError::AccessRevoked),
            (AccessStatus::Expired, GoogleCalendarError::AccessExpired),
        ] {
            let f = fixture();
            let auth = GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary]));
            let g = draft_grants(&auth, &f.memory, &f.a_primary);
            let catalog = auth.catalog(f.memory);
            let reference = catalog
                .create_draft(&g.create, &f.a_primary, "k", draft_payload("v1", HOUR))
                .unwrap();
            catalog
                .source()
                .accounts
                .insert("acct-a".into(), account("acct-a", status));
            let before = drafts_snapshot(&catalog);
            let count = catalog.source().lookups();
            assert_eq!(
                catalog.update_draft(&g.update, &reference, "u", draft_payload("Z", 0)),
                Err(expected)
            );
            assert_eq!(catalog.delete_draft(&g.delete, &reference), Err(expected));
            assert_eq!(catalog.source().lookups(), count);
            assert_eq!(drafts_snapshot(&catalog), before);
        }

        // Concesión de otra instancia del autorizador.
        let f = fixture();
        let other = fixture();
        let auth = GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary]));
        let other_auth = GoogleCalendarAuthorizer::new(draft_policy(&[&other.a_primary]));
        let g = draft_grants(&auth, &f.memory, &f.a_primary);
        let foreign = draft_grants(&other_auth, &other.memory, &other.a_primary);
        let catalog = auth.catalog(f.memory);
        let reference = catalog
            .create_draft(&g.create, &f.a_primary, "k", draft_payload("v1", HOUR))
            .unwrap();
        let before = drafts_snapshot(&catalog);
        let count = catalog.source().lookups();
        assert_eq!(
            catalog.update_draft(&foreign.update, &reference, "u", draft_payload("Z", 0)),
            Err(GoogleCalendarError::ForeignGrant)
        );
        assert_eq!(
            catalog.delete_draft(&foreign.delete, &reference),
            Err(GoogleCalendarError::ForeignGrant)
        );
        assert_eq!(catalog.source().lookups(), count);
        assert_eq!(drafts_snapshot(&catalog), before);
    }

    #[test]
    fn draft_debug_redacts_sentinels_after_update_and_delete() {
        let secrets = [
            "SENTINEL_EDIT_TITULO",
            "SENTINEL_EDIT_UBICACION",
            "SENTINEL_EDIT_NOTAS",
            "SENTINEL_EDIT_PERSONA",
            "SENTINEL_EDIT_CLAVE",
        ];
        let f = fixture();
        let auth = GoogleCalendarAuthorizer::new(draft_policy(&[&f.a_primary]));
        let g = draft_grants(&auth, &f.memory, &f.a_primary);
        let catalog = auth.catalog(f.memory);
        let reference = catalog
            .create_draft(&g.create, &f.a_primary, "k", draft_payload("v1", HOUR))
            .unwrap();
        let payload = CalendarEventDraft {
            title: Some(secrets[0].into()),
            location: Some(secrets[1].into()),
            description: Some(secrets[2].into()),
            attendees: vec![secrets[3].into()],
            range: TimeRange::new(HOUR, 2 * HOUR).unwrap(),
        };
        let updated = catalog
            .update_draft(&g.update, &reference, secrets[4], payload.clone())
            .unwrap();
        // El centinela se guarda de verdad: la redacción es solo del `Debug`.
        assert_eq!(updated.description.as_deref(), Some(secrets[2]));
        let draft = catalog.source().drafts.values().next().unwrap().clone();
        let mut rendered = format!(
            "{payload:?} {payload:#?} {updated:?} {updated:#?} {draft:?} {draft:#?} {:?} {:#?}",
            catalog.source(),
            catalog
        );
        let deletion = catalog.delete_draft(&g.delete, &reference).unwrap();
        rendered.push_str(&format!("{deletion:?} {:?}", catalog.source()));
        for secret in secrets {
            assert!(
                !rendered.contains(secret),
                "Debug filtró {secret}: {rendered}"
            );
        }
        assert!(!rendered.contains(&reference.event_id));
    }

    #[test]
    fn debug_redacts_sentinel_values_from_sensitive_types() {
        let sentinel = "SENTINEL_GCAL_PRIVATE_5813";
        let start: Instant = 1_234_567_890;
        let end: Instant = 1_234_571_490;

        let mut memory = MemoryGoogleCalendar::default();
        let acct = memory.add_account(Account {
            id: sentinel.into(),
            status: AccessStatus::Active,
        });
        let cal = memory
            .add_calendar(
                &acct,
                Calendar {
                    id: sentinel.into(),
                    time_zone: sentinel.into(),
                    operations: BOTH.iter().copied().collect(),
                },
            )
            .unwrap();
        let event_ref = memory
            .add_event(
                &cal,
                Event {
                    id: sentinel.into(),
                    title: Some(sentinel.into()),
                    location: Some(sentinel.into()),
                    description: Some(sentinel.into()),
                    attendees: vec![sentinel.into()],
                    start,
                    end,
                    status: EventStatus::Confirmed,
                    transparent: false,
                },
            )
            .unwrap();
        let auth = GoogleCalendarAuthorizer::new([(cal.clone(), Operation::ReadEvents)]);
        let grant = auth
            .authorize(&memory, &cal, Operation::ReadEvents)
            .unwrap();
        let catalog = auth.catalog(memory);
        let range = TimeRange::new(start, end).unwrap();
        let listed = catalog.list_events(&grant, &cal, &range).unwrap();
        // El centinela se lee de verdad: la redacción es solo del `Debug`.
        assert_eq!(listed[0].title.as_deref(), Some(sentinel));
        let source = catalog.source();
        let account = source.accounts.values().next().unwrap();
        let calendar = source.calendars.values().next().unwrap();
        let event = source.events.values().next().unwrap();

        let rendered = [
            ("AccountRef", format!("{acct:?} {acct:#?}")),
            ("CalendarRef", format!("{cal:?} {cal:#?}")),
            ("EventRef", format!("{event_ref:?} {event_ref:#?}")),
            ("Account", format!("{account:?} {account:#?}")),
            ("Calendar", format!("{calendar:?} {calendar:#?}")),
            ("Event", format!("{event:?} {event:#?}")),
            ("CalendarEvent", format!("{:?} {:#?}", listed[0], listed[0])),
            ("MemoryGoogleCalendar", format!("{source:?} {source:#?}")),
            ("GoogleCalendarGrant", format!("{grant:?} {grant:#?}")),
            ("GoogleCalendarAuthorizer", format!("{auth:?} {auth:#?}")),
            ("GoogleCalendarCatalog", format!("{catalog:?} {catalog:#?}")),
        ];
        for (label, text) in &rendered {
            assert!(!text.contains(sentinel), "Debug filtró en {label}: {text}");
            assert!(
                !text.contains(&start.to_string()) && !text.contains(&end.to_string()),
                "Debug filtró horas en {label}: {text}"
            );
        }
    }
}
