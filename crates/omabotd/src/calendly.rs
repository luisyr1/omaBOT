//! Corte local del contrato de Calendly (#964), endurecido con la regla común de Brevo
//! (#1412): identidad y referencias opacas, concesión no construible fuera del crate,
//! emisión solo desde el autorizador interno y revalidación de la concesión en cada
//! lectura o escritura.
//!
//! `MemoryCalendly` usa datos sintéticos deterministas: no conecta con Calendly ni valida
//! operaciones, planes, permisos o semántica del servicio real. La consulta nunca reserva,
//! cancela ni envía mensajes.
//!
//! # Fronteras
//!
//! - [`CalendlyAuthorizer`] es lo único que emite concesiones ([`CalendlyGrant`]). Es
//!   interno del crate (`pub(crate)`): fuera no se puede nombrar, crear ni pedirle
//!   concesiones, así que ningún consumidor externo autoemite. Cada concesión es opaca,
//!   queda registrada en la instancia que la emitió y va ligada a una cuenta y una
//!   [`Operation`].
//! - [`CalendlyCatalog`] y las concesiones ya emitidas son lo único que recibe el
//!   consumidor. El catálogo solo se obtiene del autorizador (no tiene `Default`), no
//!   emite concesiones y **no expone ninguna mutación**: no se puede reactivar una cuenta
//!   revocada, inyectar un tipo de cita ni un evento tras entregarlo. La siembra vive en
//!   el doble (`MemoryCalendly::add_*`, `pub(crate)`), del lado de confianza, previa a
//!   entregar el catálogo. El catálogo exige y revalida la concesión registrada
//!   (instancia, cuenta, operación y estado de la cuenta en el doble) en **cada** lectura
//!   o escritura, antes de tocar el doble.
//! - [`MemoryCalendly`] es el doble: solo se siembra dentro del crate (sus `add_*` son
//!   `pub(crate)`), nunca a través del catálogo; no expone lecturas públicas ni se puede
//!   convertir en catálogo desde fuera del crate.
//! - La identidad ([`AccountRef`]) y las referencias ([`EventRef`], [`BookingRef`]) son
//!   opacas y su `Debug` está redactado, igual que el de los tipos con nombres, enlaces,
//!   marcas o reservas ([`Account`], [`EventType`], [`SuggestedEventType`],
//!   [`BookingEvent`], [`CurrentBooking`], [`Reconciliation`], [`MemoryCalendly`],
//!   [`CalendlyGrant`] y el propio [`CalendlyCatalog`]). Una prueba centinela verifica la
//!   redacción.
//! - La emisión queda cerrada a consumidores externos: ni [`SuggestedEventType`] ni
//!   [`CalendlyGrant`] se pueden construir fuera del crate; solo los entrega el lado de
//!   confianza.
//!
//! Uso desde el consumidor, que recibe del lado de confianza el catálogo y la concesión
//! ya emitida:
//!
//! ```
//! use omabotd::calendly::{AccountRef, CalendlyCatalog, CalendlyGrant};
//! fn current_bookings(
//!     catalog: &CalendlyCatalog,
//!     grant: &CalendlyGrant,
//!     account: &AccountRef,
//! ) -> Result<Vec<omabotd::calendly::CurrentBooking>, String> {
//!     catalog.reconcile(grant, account).map(|r| r.current)
//! }
//! ```
//!
//! El consumidor no puede construir el autorizador: es `pub(crate)` y su nombre no se
//! puede nombrar desde otro crate (`private_interfaces`).
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, CalendlyAuthorizer, Operation};
//! let _ = CalendlyAuthorizer::new([(AccountRef::new("a").unwrap(), Operation::ReadEventTypes)]);
//! ```
//!
//! Ni autoemitirse una concesión: el consumidor solo recibe el catálogo, y este no tiene
//! ningún método `authorize` (E0599). Tampoco recibe el autorizador.
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, CalendlyCatalog, CalendlyGrant, Operation};
//! fn escalate(catalog: &CalendlyCatalog, account: &AccountRef) -> Result<CalendlyGrant, String> {
//!     catalog.authorize(account, Operation::ReadEventTypes)
//! }
//! ```
//!
//! Ni fabricar una concesión: `CalendlyGrant` es público pero sus campos son privados y no
//! hay constructor ni `Default` (E0451/E0609 por campos no cubiertos).
//!
//! ```compile_fail
//! use omabotd::calendly::CalendlyGrant;
//! let _ = CalendlyGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni clonar una concesión recibida del lado de confianza (`CalendlyGrant` no implementa
//! `Clone`, E0599):
//!
//! ```compile_fail
//! use omabotd::calendly::CalendlyGrant;
//! fn keep(grant: &CalendlyGrant) -> CalendlyGrant { grant.clone() }
//! ```
//!
//! Ni fabricar una selección (solo la emite `suggest`; campos privados de
//! `SuggestedEventType`, E0451):
//!
//! ```compile_fail
//! use omabotd::calendly::SuggestedEventType;
//! let _ = SuggestedEventType { event_type: todo!(), account_id: "a".into(), brand: "b".into() };
//! ```
//!
//! Ni fabricar una referencia a tipo de cita o reserva (solo las emite el doble; campos
//! privados de `EventRef`/`BookingRef`, E0451):
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, EventRef};
//! let _ = EventRef { account_id: AccountRef::new("a").unwrap(), event_type_id: "x".into() };
//! ```
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, BookingRef};
//! let _ = BookingRef { account_id: AccountRef::new("a").unwrap(), booking_id: "b".into() };
//! ```
//!
//! El doble no tiene ruta de lectura directa (no expone `suggest`, E0599):
//!
//! ```compile_fail
//! use omabotd::calendly::MemoryCalendly;
//! fn escalate(memory: &MemoryCalendly) { let _ = memory.suggest("a", "read_event_types", "b"); }
//! ```
//!
//! Una lectura o escritura sin concesión no se puede ni escribir (el método exige una
//! concesión, E0061 por número de argumentos):
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, CalendlyCatalog};
//! fn read(catalog: &CalendlyCatalog, account: &AccountRef) {
//!     let _ = catalog.reconcile(account);
//! }
//! ```
//!
//! Ni montar un catálogo sin pasar por el autorizador: no tiene `Default` ni constructor
//! público y sus campos son privados (E0433/E0451).
//!
//! ```compile_fail
//! use omabotd::calendly::{CalendlyCatalog, MemoryCalendly};
//! use std::sync::{Arc, Mutex};
//! let _ = CalendlyCatalog {
//!     registry: Arc::new(todo!()),
//!     source: Arc::new(Mutex::new(MemoryCalendly::default())),
//! };
//! ```
//!
//! El catálogo público no expone mutación: tras entregarlo no se puede reactivar una
//! cuenta ni inyectar un tipo de cita o evento (no hay `add_*` en `CalendlyCatalog`, E0599).
//!
//! ```compile_fail
//! use omabotd::calendly::{Account, AccountRef, BookingEvent, BookingSource, CalendlyCatalog};
//! fn reactivate(catalog: &mut CalendlyCatalog, account: Account, event: BookingEvent) {
//!     let _: Result<AccountRef, String> = catalog.add_account(account);
//!     let _ = catalog.add_event_type(todo!());
//!     catalog.add_event(event);
//!     let _ = catalog.revoke("acct");
//! }
//! ```
//!
//! Ni operación de reserva o cancelación: el contrato no la tiene (E0599).
//!
//! ```compile_fail
//! use omabotd::calendly::{AccountRef, BookingRef, CalendlyCatalog};
//! fn reserve(catalog: &CalendlyCatalog, account: &AccountRef, booking: &BookingRef) {
//!     let _ = catalog.reserve(account, booking);
//! }
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, PartialEq)]
pub struct Account {
    pub id: String,
    pub status: AccessStatus,
    pub plan: String,
    /// Operaciones permitidas para esta cuenta y plan en el doble local.
    pub readable_operations: BTreeSet<String>,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("id", &"[oculto]")
            .field("status", &self.status)
            .field("plan", &"[oculto]")
            .field("readable_operations", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessStatus {
    Active,
    Revoked,
    Expired,
}

#[derive(Clone, Eq, PartialEq)]
pub struct EventType {
    pub id: String,
    pub account_id: String,
    pub organizer: String,
    pub team: Option<String>,
    pub brand: String,
    pub name: String,
    pub duration_minutes: u16,
    pub time_zone: String,
    pub active: bool,
    pub url: String,
}

impl std::fmt::Debug for EventType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventType")
            .field("id", &"[oculto]")
            .field("account_id", &"[oculto]")
            .field("organizer", &"[oculto]")
            .field("team", &"[oculto]")
            .field("brand", &"[oculto]")
            .field("name", &"[oculto]")
            .field("duration_minutes", &"[oculto]")
            .field("time_zone", &"[oculto]")
            .field("active", &self.active)
            .field("url", &"[oculto]")
            .finish()
    }
}

/// Selección emitida por `suggest`; no se puede construir fuera de este módulo.
#[derive(Clone, Eq, PartialEq)]
pub struct SuggestedEventType {
    event_type: EventType,
    account_id: String,
    brand: String,
}

impl std::fmt::Debug for SuggestedEventType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuggestedEventType")
            .field("event_type", &"[oculto]")
            .field("account_id", &"[oculto]")
            .field("brand", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct BookingEvent {
    pub account_id: String,
    pub source: BookingSource,
    pub provider_event_id: String,
    /// Identidad estable de la reserva cuando el origen puede garantizarla.
    pub booking_id: Option<String>,
    pub occurred_at: i64,
    pub kind: BookingChange,
    pub starts_at: Option<i64>,
}

impl std::fmt::Debug for BookingEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookingEvent")
            .field("account_id", &"[oculto]")
            .field("source", &self.source)
            .field("provider_event_id", &"[oculto]")
            .field("booking_id", &"[oculto]")
            .field("occurred_at", &"[oculto]")
            .field("kind", &self.kind)
            .field("starts_at", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum BookingSource {
    Calendly,
    Calendar928,
    Inbox913,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BookingChange {
    Reserved,
    Rescheduled,
    Cancelled,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CurrentBooking {
    pub booking_id: String,
    pub starts_at: Option<i64>,
    pub cancelled: bool,
}

impl std::fmt::Debug for CurrentBooking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurrentBooking")
            .field("booking_id", &"[oculto]")
            .field("starts_at", &"[oculto]")
            .field("cancelled", &self.cancelled)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Reconciliation {
    pub current: Vec<CurrentBooking>,
    pub review: Vec<BookingEvent>,
}

impl std::fmt::Debug for Reconciliation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reconciliation")
            .field("current", &"[oculto]")
            .field("review", &"[oculto]")
            .finish()
    }
}

/// Identidad de cuenta opaca: el ID real queda dentro del módulo y `Debug` lo oculta.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountRef(String);

impl std::fmt::Debug for AccountRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountRef([oculta])")
    }
}

impl AccountRef {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 128 {
            return Err("identificador de cuenta no válido".to_owned());
        }
        Ok(Self(value))
    }
}

/// Referencia opaca a un tipo de cita del catálogo. La emite `add_event_type`; no se
/// construye fuera de este módulo.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct EventRef {
    account_id: AccountRef,
    event_type_id: String,
}

impl std::fmt::Debug for EventRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventRef")
            .field("account_id", &"[oculta]")
            .field("event_type_id", &"[oculto]")
            .finish()
    }
}

/// Referencia opaca a una reserva. La emite `reconcile` dentro de su cuenta; no se
/// construye fuera de este módulo.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct BookingRef {
    account_id: AccountRef,
    booking_id: String,
}

impl std::fmt::Debug for BookingRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookingRef")
            .field("account_id", &"[oculta]")
            .field("booking_id", &"[oculta]")
            .finish()
    }
}

/// Operación que una concesión puede autorizar en el doble local.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    ReadEventTypes,
    ReadBookings,
}

impl Operation {
    fn name(&self) -> &'static str {
        match self {
            Self::ReadEventTypes => "read_event_types",
            Self::ReadBookings => "read_bookings",
        }
    }
}

/// Prueba opaca de autorización. Solo la emite el autorizador interno del crate; el
/// consumidor no puede construirla (los campos son privados y no hay constructor ni
/// `Default`), clonarla, alterarla ni serializarla. Lo que autoriza (cuenta y operación)
/// vive en el registro de la instancia que la emitió.
pub struct CalendlyGrant {
    instance: u64,
    nonce: u64,
}

impl std::fmt::Debug for CalendlyGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CalendlyGrant([oculta])")
    }
}

/// Lo que autoriza una concesión emitida (cuenta y operación).
struct GrantScope {
    account: AccountRef,
    operation: Operation,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe)
/// y los catálogos (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    /// Revalida la concesión contra esta instancia y su ámbito (cuenta y operación) y
    /// contra el estado de la cuenta en el doble, antes de cualquier lectura o escritura.
    fn validate(
        &self,
        grant: &CalendlyGrant,
        account: &AccountRef,
        operation: Operation,
        memory: &MemoryCalendly,
    ) -> Result<(), String> {
        if grant.instance != self.instance {
            return Err("concesión emitida por otra instancia".to_owned());
        }
        {
            let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
            let scope = grants.get(&grant.nonce).ok_or("concesión desconocida")?;
            if scope.account != *account || scope.operation != operation {
                return Err("la concesión no autoriza esta operación para esta cuenta".to_owned());
            }
        }
        let account = memory
            .accounts
            .get(&account.0)
            .ok_or_else(|| "cuenta desconocida".to_owned())?;
        match account.status {
            AccessStatus::Active => {}
            // El borrador local ya creado sigue siendo texto editable, pero una cuenta
            // revocada o caducada no autoriza nuevas lecturas ni escrituras. En la
            // consulta de reservas no hay borrador que quede editable: se indica que no se
            // consulta la reserva.
            AccessStatus::Revoked => {
                return Err(if operation == Operation::ReadBookings {
                    "acceso revocado: no se consulta la reserva".into()
                } else {
                    "acceso revocado: el borrador local sigue editable".into()
                });
            }
            AccessStatus::Expired => {
                return Err(if operation == Operation::ReadBookings {
                    "enlace de acceso caducado: no se consulta la reserva".into()
                } else {
                    "enlace de acceso caducado: el borrador local sigue editable".into()
                });
            }
        }
        if !account.readable_operations.contains(operation.name()) {
            return Err(format!(
                "la operación no está disponible para esta cuenta y plan ({})",
                account.plan
            ));
        }
        Ok(())
    }
}

/// Autoriza operaciones con la política fijada al crearlo y emite las únicas concesiones
/// registradas. Es interno del crate: el consumidor no lo puede crear ni pedirle
/// concesiones. La política (qué operación puede autorizar para cada cuenta) se fija al
/// crearlo con `new`; el doble (`Account::readable_operations`) sigue siendo el origen del
/// estado de acceso y de las operaciones disponibles del plan en el doble local.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct CalendlyAuthorizer {
    policy: BTreeMap<AccountRef, BTreeSet<Operation>>,
    registry: Arc<Registry>,
}

impl std::fmt::Debug for CalendlyAuthorizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CalendlyAuthorizer([oculta])")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl CalendlyAuthorizer {
    /// Fija la política: cada entrada autoriza una operación para una cuenta. Una cuenta
    /// u operación que no aparece aquí no se puede autorizar por este autorizador, aunque
    /// el doble la tenga activa y disponible.
    pub(crate) fn new(accounts: impl IntoIterator<Item = (AccountRef, Operation)>) -> Self {
        let mut policy: BTreeMap<AccountRef, BTreeSet<Operation>> = BTreeMap::new();
        for (account, operation) in accounts {
            policy.entry(account).or_default().insert(operation);
        }
        Self {
            policy,
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite una concesión si **este autorizador** la autoriza para la cuenta (política
    /// fijada en `new`), la cuenta existe en el doble, está activa y tiene la operación
    /// disponible en su plan. La registra en esta instancia ligada a cuenta y operación.
    pub(crate) fn authorize(
        &self,
        memory: &MemoryCalendly,
        account: &AccountRef,
        operation: Operation,
    ) -> Result<CalendlyGrant, String> {
        if !self
            .policy
            .get(account)
            .is_some_and(|ops| ops.contains(&operation))
        {
            return Err("el autorizador no autoriza esta operación para esta cuenta".to_owned());
        }
        let account_data = memory
            .accounts
            .get(&account.0)
            .ok_or_else(|| "cuenta desconocida".to_owned())?;
        if account_data.status != AccessStatus::Active {
            return Err("el acceso de la cuenta no está activo".to_owned());
        }
        if !account_data.readable_operations.contains(operation.name()) {
            return Err(format!(
                "la operación no está disponible para esta cuenta y plan ({})",
                account_data.plan
            ));
        }
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        self.registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                nonce,
                GrantScope {
                    account: account.clone(),
                    operation,
                },
            );
        Ok(CalendlyGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Catálogo para el consumidor sobre el doble en memoria. Valida contra el registro
    /// de esta instancia en cada operación; no puede emitir concesiones.
    pub(crate) fn catalog(&self, memory: MemoryCalendly) -> CalendlyCatalog {
        CalendlyCatalog {
            registry: Arc::clone(&self.registry),
            source: Arc::new(Mutex::new(memory)),
        }
    }
}

#[derive(Default)]
pub struct MemoryCalendly {
    accounts: BTreeMap<String, Account>,
    event_types: Vec<EventType>,
    events: Vec<BookingEvent>,
    /// Tipos sembrados en este doble, para revalidar que una selección le pertenece.
    emitted_types: BTreeSet<(String, String)>,
    /// Consultas que han llegado al doble; solo cuenta, no da acceso a los datos.
    lookups: AtomicUsize,
}

impl std::fmt::Debug for MemoryCalendly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryCalendly")
            .field("accounts", &"[oculto]")
            .field("event_types", &"[oculto]")
            .field("events", &"[oculto]")
            .finish()
    }
}

/// Siembra del doble: interna del crate (`pub(crate)`), del lado de confianza y previa a
/// entregar el catálogo. Ni el catálogo ni un consumidor externo pueden sembrar, así que
/// nadie reactiva una cuenta revocada ni inyecta datos.
#[cfg_attr(not(test), allow(dead_code))]
impl MemoryCalendly {
    /// Siembra una cuenta en el doble y devuelve su referencia opaca.
    pub(crate) fn add_account(&mut self, account: Account) -> Result<AccountRef, String> {
        let reference = AccountRef::new(account.id.clone())?;
        self.accounts.insert(account.id.clone(), account);
        Ok(reference)
    }

    /// Registra un tipo de cita en el doble y devuelve su referencia opaca.
    pub(crate) fn add_event_type(&mut self, event_type: EventType) -> EventRef {
        let reference = EventRef {
            account_id: AccountRef(event_type.account_id.clone()),
            event_type_id: event_type.id.clone(),
        };
        self.note_type(&event_type.account_id, &event_type.id);
        self.event_types.push(event_type);
        reference
    }

    /// Registra un evento de reserva sintético en el doble.
    pub(crate) fn add_event(&mut self, event: BookingEvent) {
        self.events.push(event);
    }

    fn note_type(&mut self, account_id: &str, event_type_id: &str) {
        self.emitted_types
            .insert((account_id.to_owned(), event_type_id.to_owned()));
    }

    fn knows_type(&self, account_id: &str, event_type_id: &str) -> bool {
        self.emitted_types
            .contains(&(account_id.to_owned(), event_type_id.to_owned()))
    }

    /// Consultas que han llegado al doble; solo cuenta, no da acceso a los datos.
    pub fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }
}

/// Catálogo que recibe el consumidor: exige y revalida la concesión (instancia, cuenta,
/// operación y estado de la cuenta) en cada operación antes de tocar el doble. Su `Debug`
/// no expone datos. Solo se obtiene de un [`CalendlyAuthorizer`], no tiene `Default`.
pub struct CalendlyCatalog {
    registry: Arc<Registry>,
    source: Arc<Mutex<MemoryCalendly>>,
}

impl std::fmt::Debug for CalendlyCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CalendlyCatalog([oculto])")
    }
}

impl CalendlyCatalog {
    fn source(&self) -> std::sync::MutexGuard<'_, MemoryCalendly> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Devuelve solo enlaces activos de la marca elegida y accesibles con esta operación,
    /// si la concesión registrada los autoriza. Revalida la concesión antes de leer.
    pub fn suggest(
        &self,
        grant: &CalendlyGrant,
        account: &AccountRef,
        brand: &str,
    ) -> Result<Vec<SuggestedEventType>, String> {
        self.registry
            .validate(grant, account, Operation::ReadEventTypes, &self.source())?;
        self.source().lookups.fetch_add(1, Ordering::SeqCst);
        let catalog = self.source();
        Ok(catalog
            .event_types
            .iter()
            .filter(|kind| kind.account_id == account.0 && kind.active && kind.brand == brand)
            .cloned()
            .map(|event_type| SuggestedEventType {
                event_type,
                account_id: account.0.clone(),
                brand: brand.to_owned(),
            })
            .collect())
    }

    /// Inserta el enlace elegido en texto local. El destinatario nunca se añade a la URL.
    /// Revalida la concesión y rechaza selecciones ajenas a esta cuenta o catálogo.
    pub fn create_draft(
        &self,
        grant: &CalendlyGrant,
        selection: &SuggestedEventType,
        message: &str,
    ) -> Result<String, String> {
        self.registry.validate(
            grant,
            &AccountRef(selection.account_id.clone()),
            Operation::ReadEventTypes,
            &self.source(),
        )?;
        let catalog = self.source();
        let event_type = &selection.event_type;
        if !event_type.active
            || event_type.url.trim().is_empty()
            || event_type.account_id != selection.account_id
            || event_type.brand != selection.brand
            || !catalog.knows_type(&event_type.account_id, &event_type.id)
            || !catalog.event_types.contains(event_type)
        {
            return Err("enlace no válido para el borrador".into());
        }
        Ok(format!("{}\n{}", message, event_type.url))
    }

    /// Reconcilia por ID estable dentro de la cuenta de la concesión; los eventos sin
    /// relación segura quedan para revisión. Revalida la concesión antes de leer.
    pub fn reconcile(
        &self,
        grant: &CalendlyGrant,
        account: &AccountRef,
    ) -> Result<Reconciliation, String> {
        self.registry
            .validate(grant, account, Operation::ReadBookings, &self.source())?;
        self.source().lookups.fetch_add(1, Ordering::SeqCst);
        let catalog = self.source();
        let mut grouped: BTreeMap<String, Vec<&BookingEvent>> = BTreeMap::new();
        let mut review = Vec::new();
        for event in &catalog.events {
            if event.account_id != account.0 {
                continue;
            }
            if let Some(id) = event.booking_id.as_ref().filter(|id| !id.is_empty()) {
                grouped.entry(id.clone()).or_default().push(event);
            } else {
                review.push(event.clone());
            }
        }
        let mut current = Vec::new();
        for (booking_id, mut events) in grouped {
            // Same provider event is a replay; prefer Calendly over derived calendar/inbox copies.
            events.sort_by_key(|event| {
                (
                    event.occurred_at,
                    event.source,
                    event.provider_event_id.clone(),
                )
            });
            events.dedup_by(|a, b| {
                a.source == b.source && a.provider_event_id == b.provider_event_id
            });
            let latest = events.into_iter().max_by_key(|event| {
                let source_priority = match event.source {
                    BookingSource::Calendly => 2,
                    BookingSource::Calendar928 => 1,
                    BookingSource::Inbox913 => 0,
                };
                (event.occurred_at, source_priority)
            });
            if let Some(event) = latest {
                current.push(CurrentBooking {
                    booking_id,
                    starts_at: event.starts_at,
                    cancelled: event.kind == BookingChange::Cancelled,
                });
            }
        }
        Ok(Reconciliation { current, review })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(status: AccessStatus) -> Account {
        Account {
            id: "acct-test".into(),
            status,
            plan: "plan-sintetico".into(),
            readable_operations: ["read_event_types".into(), "read_bookings".into()].into(),
        }
    }

    /// Siembra un doble con la cuenta `id` en el estado dado y los tipos indicados.
    fn seeded_double(
        id: &str,
        status: AccessStatus,
        types: impl IntoIterator<Item = EventType>,
    ) -> (MemoryCalendly, AccountRef) {
        let mut memory = MemoryCalendly::default();
        let mut acct = account(status);
        acct.id = id.to_owned();
        let reference = memory.add_account(acct).unwrap();
        for kind in types {
            memory.add_event_type(kind);
        }
        (memory, reference)
    }

    fn event_type(id: &str, account_id: &str, brand: &str, active: bool) -> EventType {
        EventType {
            id: id.into(),
            account_id: account_id.into(),
            organizer: "organizer".into(),
            team: Some("team".into()),
            brand: brand.into(),
            name: "Demo".into(),
            duration_minutes: 30,
            time_zone: "Europe/Madrid".into(),
            active,
            url: format!("https://calendly.example.test/{id}"),
        }
    }

    fn event(
        source: BookingSource,
        id: &str,
        booking_id: Option<&str>,
        when: i64,
        kind: BookingChange,
        starts_at: Option<i64>,
    ) -> BookingEvent {
        BookingEvent {
            account_id: "acct-test".into(),
            source,
            provider_event_id: id.into(),
            booking_id: booking_id.map(str::to_owned),
            occurred_at: when,
            kind,
            starts_at,
        }
    }

    /// Siembra un doble con la cuenta de prueba en el estado dado y los tipos indicados.
    fn double(
        status: AccessStatus,
        types: impl IntoIterator<Item = EventType>,
    ) -> (MemoryCalendly, AccountRef) {
        let mut memory = MemoryCalendly::default();
        memory
            .accounts
            .insert("acct-test".to_owned(), account(status));
        for kind in types {
            memory.add_event_type(kind);
        }
        (memory, AccountRef::new("acct-test").unwrap())
    }

    #[test]
    fn suggests_only_active_types_of_selected_brand_and_keeps_draft_local_on_revocation() {
        let (memory, acct) = double(
            AccessStatus::Active,
            [
                event_type("valid", "acct-test", "acme", true),
                event_type("other", "acct-test", "rival", true),
                event_type("disabled", "acct-test", "acme", false),
            ],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadEventTypes)
            .unwrap();
        let catalog = auth.catalog(memory);
        let selected = catalog.suggest(&grant, &acct, "acme").unwrap();
        assert_eq!(selected.len(), 1);
        let draft = catalog.create_draft(&grant, &selected[0], "Hola").unwrap();
        assert!(draft.ends_with("https://calendly.example.test/valid"));
        assert!(!draft.contains("contact"));
        assert!(draft.contains("Hola")); // ya creado: permanece texto local editable.
    }

    #[test]
    fn revoking_the_account_after_issuing_a_grant_blocks_new_reads_and_writes() {
        // Hallazgo 2: tras emitir la concesión y fabricar una selección válida, revocar la
        // cuenta bloquea nuevas lecturas (suggest) y escrituras (create_draft) aunque la
        // concesión siga registrada, revalidándose el estado en cada operación.
        let (memory, acct) = seeded_double(
            "acct-test",
            AccessStatus::Active,
            [event_type("t", "acct-test", "acme", true)],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadEventTypes)
            .unwrap();
        let catalog = auth.catalog(memory);
        let selected = catalog.suggest(&grant, &acct, "acme").unwrap();
        assert_eq!(selected.len(), 1);
        // Revocamos el acceso tras emitir la concesión y su selección.
        catalog
            .source()
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Revoked));
        assert!(catalog.suggest(&grant, &acct, "acme").is_err());
        assert!(
            catalog
                .create_draft(&grant, &selected[0], "Otro borrador")
                .is_err()
        );
    }

    #[test]
    fn expiring_the_account_after_issuing_a_grant_blocks_reconcile_with_booking_semantics() {
        // Hallazgo 2: caducar la cuenta tras emitir la concesión bloquea reconcile, y el
        // mensaje del estado caducado indica que no se consulta la reserva (semántica de
        // reservas), no el mensaje del borrador local.
        let (mut memory, acct) = seeded_double("acct-test", AccessStatus::Active, []);
        memory.add_event(event(
            BookingSource::Calendly,
            "x",
            Some("b"),
            5,
            BookingChange::Reserved,
            Some(10),
        ));
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadBookings)
            .unwrap();
        let catalog = auth.catalog(memory);
        // Caduca el acceso tras emitir la concesión: reconcile debe rechazarla leyendo
        // el estado actual del doble.
        catalog
            .source()
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Expired));
        let err = catalog.reconcile(&grant, &acct).unwrap_err();
        assert!(err.contains("no se consulta la reserva"), "{err}");
        assert!(!err.contains("borrador local"), "{err}");
    }

    #[test]
    fn revoking_the_account_after_issuing_a_grant_blocks_reconcile() {
        // Revocar la cuenta tras emitir la concesión de reservas bloquea reconcile, que
        // revalida el estado actual del doble sin consultar la reserva.
        let (mut memory, acct) = seeded_double("acct-test", AccessStatus::Active, []);
        memory.add_event(event(
            BookingSource::Calendly,
            "x",
            Some("b"),
            5,
            BookingChange::Reserved,
            Some(10),
        ));
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadBookings)
            .unwrap();
        let catalog = auth.catalog(memory);
        assert!(catalog.reconcile(&grant, &acct).is_ok()); // control positivo.
        catalog
            .source()
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Revoked));
        let before = catalog.source().lookups();
        let err = catalog.reconcile(&grant, &acct).unwrap_err();
        assert!(err.contains("acceso revocado"), "{err}");
        assert!(err.contains("no se consulta la reserva"), "{err}");
        assert_eq!(catalog.source().lookups(), before);
    }

    #[test]
    fn expiring_the_account_after_issuing_a_grant_blocks_create_draft() {
        // Caducar la cuenta tras emitir la concesión y obtener una selección válida
        // bloquea create_draft (y suggest); el borrador ya creado sigue siendo texto local.
        let (memory, acct) = seeded_double(
            "acct-test",
            AccessStatus::Active,
            [event_type("t", "acct-test", "acme", true)],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadEventTypes)
            .unwrap();
        let catalog = auth.catalog(memory);
        let selected = catalog.suggest(&grant, &acct, "acme").unwrap();
        let draft = catalog.create_draft(&grant, &selected[0], "Hola").unwrap();
        catalog
            .source()
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Expired));
        let err = catalog
            .create_draft(&grant, &selected[0], "Otro borrador")
            .unwrap_err();
        assert!(err.contains("enlace de acceso caducado"), "{err}");
        assert!(catalog.suggest(&grant, &acct, "acme").is_err());
        assert!(draft.contains("Hola"));
    }

    #[test]
    fn create_draft_rejects_a_type_that_is_not_in_the_local_selection_catalog() {
        let (memory, acct) = seeded_double(
            "acct-test",
            AccessStatus::Active,
            [event_type("selected", "acct-test", "acme", true)],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadEventTypes)
            .unwrap();
        let catalog = auth.catalog(memory);
        let selection = catalog.suggest(&grant, &acct, "acme").unwrap().remove(0);

        // Otro catálogo con la misma cuenta activa pero sin ese tipo sembrado lo rechaza.
        let (other_memory, other_account) = seeded_double("acct-test", AccessStatus::Active, []);
        let other_auth =
            CalendlyAuthorizer::new([(other_account.clone(), Operation::ReadEventTypes)]);
        let other_grant = other_auth
            .authorize(&other_memory, &other_account, Operation::ReadEventTypes)
            .unwrap();
        let other_catalog = other_auth.catalog(other_memory);
        assert!(
            other_catalog
                .create_draft(&other_grant, &selection, "Hola")
                .is_err()
        );
    }

    #[test]
    fn create_draft_rejects_a_grant_issued_for_another_account() {
        // Hallazgo 2: una concesión emitida para la cuenta A no autoriza un borrador de la
        // cuenta B, aunque la selección pertenezca a B y el catálogo las tenga a ambas.
        let mut memory = MemoryCalendly::default();
        memory
            .accounts
            .insert("acct-a".to_owned(), account(AccessStatus::Active));
        let mut acct_b = account(AccessStatus::Active);
        acct_b.id = "acct-b".to_owned();
        memory.accounts.insert("acct-b".to_owned(), acct_b);
        memory.add_event_type(event_type("t-b", "acct-b", "acme", true));

        let acct_a = AccountRef::new("acct-a").unwrap();
        let acct_b = AccountRef::new("acct-b").unwrap();
        let auth = CalendlyAuthorizer::new([
            (acct_a.clone(), Operation::ReadEventTypes),
            (acct_b.clone(), Operation::ReadEventTypes),
        ]);
        let catalog = auth.catalog(memory);
        // Concesión válida para A, y selección legítima de B.
        let grant_a = auth
            .authorize(&catalog.source(), &acct_a, Operation::ReadEventTypes)
            .unwrap();
        let grant_b = auth
            .authorize(&catalog.source(), &acct_b, Operation::ReadEventTypes)
            .unwrap();
        let selection_b = catalog
            .suggest(&grant_b, &acct_b, "acme")
            .unwrap()
            .remove(0);
        // La misma instancia y el tipo existe, pero la concesión es de otra cuenta: se
        // rechaza sin crear el borrador.
        assert!(
            catalog
                .create_draft(&grant_a, &selection_b, "Hola")
                .is_err()
        );
        // La concesión correcta de B sí prospera (control positivo).
        assert!(catalog.create_draft(&grant_b, &selection_b, "Hola").is_ok());
    }

    #[test]
    fn reconciliation_is_scoped_to_account_including_uncertain_events() {
        let mut memory = MemoryCalendly::default();
        memory
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Active));
        let mut other = account(AccessStatus::Active);
        other.id = "acct-other".into();
        memory.accounts.insert("acct-other".to_owned(), other);
        memory.events.push(event(
            BookingSource::Calendly,
            "same-booking-id",
            Some("shared-id"),
            20,
            BookingChange::Cancelled,
            None,
        ));
        let mut other_booking = event(
            BookingSource::Calendly,
            "other-booking-id",
            Some("shared-id"),
            30,
            BookingChange::Reserved,
            Some(300),
        );
        other_booking.account_id = "acct-other".into();
        memory.events.push(other_booking);
        let mut other_uncertain = event(
            BookingSource::Inbox913,
            "other-uncertain",
            None,
            40,
            BookingChange::Cancelled,
            None,
        );
        other_uncertain.account_id = "acct-other".into();
        memory.events.push(other_uncertain);

        let acct = AccountRef::new("acct-test").unwrap();
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let catalog = auth.catalog(memory);
        let grant = auth
            .authorize(&catalog.source(), &acct, Operation::ReadBookings)
            .unwrap();
        let result = catalog.reconcile(&grant, &acct).unwrap();
        assert_eq!(result.current.len(), 1);
        assert!(result.current[0].cancelled);
        assert!(result.review.is_empty());
    }

    #[test]
    fn reconciles_out_of_order_replays_and_cross_source_duplicates_but_flags_uncertain_links() {
        let mut memory = MemoryCalendly::default();
        memory
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Active));
        // Insert timestamp 20 first, then timestamp 10: insertion order is not event order.
        memory.events.push(event(
            BookingSource::Calendly,
            "moved",
            Some("b-1"),
            20,
            BookingChange::Rescheduled,
            Some(200),
        ));
        // La reserva antigua llega después del cambio, pero su fecha sigue siendo anterior.
        memory.events.push(event(
            BookingSource::Calendly,
            "booked",
            Some("b-1"),
            10,
            BookingChange::Reserved,
            Some(100),
        ));
        memory.events.push(event(
            BookingSource::Calendar928,
            "copy",
            Some("b-1"),
            11,
            BookingChange::Reserved,
            Some(100),
        ));
        memory.events.push(event(
            BookingSource::Calendly,
            "moved",
            Some("b-1"),
            20,
            BookingChange::Rescheduled,
            Some(200),
        ));
        memory.events.push(event(
            BookingSource::Inbox913,
            "cancel-signal",
            None,
            30,
            BookingChange::Cancelled,
            None,
        ));
        let acct = AccountRef::new("acct-test").unwrap();
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let catalog = auth.catalog(memory);
        let grant = auth
            .authorize(&catalog.source(), &acct, Operation::ReadBookings)
            .unwrap();
        let result = catalog.reconcile(&grant, &acct).unwrap();
        assert_eq!(result.current.len(), 1);
        assert_eq!(
            result.current[0],
            CurrentBooking {
                booking_id: "b-1".into(),
                starts_at: Some(200),
                cancelled: false
            }
        );
        assert_eq!(result.review.len(), 1);
    }

    #[test]
    fn cancellation_becomes_current_state_and_unavailable_operation_is_rejected() {
        let mut memory = MemoryCalendly::default();
        memory
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Expired));
        memory.events.push(event(
            BookingSource::Calendly,
            "c",
            Some("b"),
            5,
            BookingChange::Cancelled,
            None,
        ));
        let acct = AccountRef::new("acct-test").unwrap();
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let catalog = auth.catalog(memory);
        // Caducada: aunque el autorizador la autorice por política, el doble caducado
        // rechaza la emisión de la concesión.
        assert!(
            auth.authorize(&catalog.source(), &acct, Operation::ReadBookings)
                .is_err()
        );
    }

    #[test]
    fn authorizer_policy_limits_which_operation_it_can_issue() {
        // Hallazgo 1: un autorizador sembrado solo con ReadEventTypes no puede emitir
        // ReadBookings, aunque el doble tenga la cuenta activa con ambas operaciones.
        let (memory, acct) = double(AccessStatus::Active, []);
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        assert!(
            auth.authorize(&memory, &acct, Operation::ReadEventTypes)
                .is_ok()
        );
        assert!(
            auth.authorize(&memory, &acct, Operation::ReadBookings)
                .is_err()
        );
    }

    #[test]
    fn limited_plan_rejects_the_other_operation_and_cancellation_becomes_current_state() {
        // Cuenta activa con plan limitado a reservas: la concesión de reservas prospera en
        // reconcile pero la misma concesión no autoriza suggest (otro ámbito).
        let mut limited = account(AccessStatus::Active);
        limited.readable_operations = ["read_bookings".to_owned()].into();
        let mut limited_memory = MemoryCalendly::default();
        limited_memory
            .accounts
            .insert("acct-test".to_owned(), limited);
        limited_memory.events.push(event(
            BookingSource::Calendly,
            "c",
            Some("b"),
            5,
            BookingChange::Cancelled,
            None,
        ));
        let acct = AccountRef::new("acct-test").unwrap();
        let limited_auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let bookings_grant = limited_auth
            .authorize(&limited_memory, &acct, Operation::ReadBookings)
            .unwrap();
        let limited_catalog = limited_auth.catalog(limited_memory);
        let result = limited_catalog.reconcile(&bookings_grant, &acct).unwrap();
        assert_eq!(result.current.len(), 1);
        assert!(result.current[0].cancelled); // la cancelación es el estado actual.
        assert!(
            limited_catalog
                .suggest(&bookings_grant, &acct, "acme")
                .is_err()
        );
    }

    #[test]
    fn grant_from_another_authorizer_is_rejected_without_reaching_the_double() {
        let (memory_a, account_a) = double(
            AccessStatus::Active,
            [event_type("t", "acct-test", "acme", true)],
        );
        let auth_a = CalendlyAuthorizer::new([(account_a.clone(), Operation::ReadEventTypes)]);
        let grant_a = auth_a
            .authorize(&memory_a, &account_a, Operation::ReadEventTypes)
            .unwrap();
        let catalog_a = auth_a.catalog(memory_a);
        let (memory_b, account_b) = double(AccessStatus::Active, []);
        let auth_b = CalendlyAuthorizer::new([(account_b.clone(), Operation::ReadEventTypes)]);
        let grant_b = auth_b
            .authorize(&memory_b, &account_b, Operation::ReadEventTypes)
            .unwrap();
        // Cada catálogo acepta solo las concesiones de su autorizador.
        assert!(catalog_a.suggest(&grant_a, &account_a, "acme").is_ok());
        let before = catalog_a.source().lookups();
        assert!(catalog_a.suggest(&grant_b, &account_a, "acme").is_err());
        assert_eq!(catalog_a.source().lookups(), before);
    }

    #[test]
    fn grant_is_rejected_once_the_account_is_revoked() {
        let (mut memory, acct) = double(
            AccessStatus::Active,
            [event_type("t", "acct-test", "acme", true)],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadEventTypes)]);
        let grant = auth
            .authorize(&memory, &acct, Operation::ReadEventTypes)
            .unwrap();
        memory
            .accounts
            .insert("acct-test".to_owned(), account(AccessStatus::Revoked));
        let catalog = auth.catalog(memory);
        assert!(catalog.suggest(&grant, &acct, "acme").is_err());
    }

    #[test]
    fn suggest_requires_the_grant_for_that_operation() {
        // Hallazgo 1/2: una concesión válida de reservas (política y plan lo permiten) no
        // autoriza leer tipos de cita: el rechazo es por ámbito de la concesión, no por
        // política vacía.
        let (memory, acct) = double(
            AccessStatus::Active,
            [event_type("t", "acct-test", "acme", true)],
        );
        let auth = CalendlyAuthorizer::new([(acct.clone(), Operation::ReadBookings)]);
        let bookings_grant = auth
            .authorize(&memory, &acct, Operation::ReadBookings)
            .unwrap();
        let catalog = auth.catalog(memory);
        assert!(catalog.reconcile(&bookings_grant, &acct).is_ok());
        assert!(catalog.suggest(&bookings_grant, &acct, "acme").is_err());
    }

    #[test]
    fn debug_redacts_sentinel_values_from_sensitive_types() {
        let sentinel = "SENTINEL_CALENDLY_PRIVATE_8472";
        let numeric_occurred_at: i64 = 1234567890;
        let numeric_starts_at: i64 = 987654321;
        let numeric_duration: u16 = 4211;

        let (mut memory, _) = double(AccessStatus::Active, []);
        memory.accounts.insert(
            sentinel.to_owned(),
            Account {
                id: sentinel.into(),
                status: AccessStatus::Active,
                plan: sentinel.into(),
                readable_operations: [
                    "read_event_types".into(),
                    "read_bookings".into(),
                    sentinel.into(),
                ]
                .into(),
            },
        );
        memory.add_event_type(EventType {
            id: sentinel.into(),
            account_id: sentinel.into(),
            organizer: sentinel.into(),
            team: Some(sentinel.into()),
            brand: sentinel.into(),
            name: sentinel.into(),
            duration_minutes: numeric_duration,
            time_zone: sentinel.into(),
            active: true,
            url: sentinel.into(),
        });
        memory.add_event(BookingEvent {
            account_id: sentinel.into(),
            source: BookingSource::Calendly,
            provider_event_id: sentinel.into(),
            booking_id: Some(sentinel.into()),
            occurred_at: numeric_occurred_at,
            kind: BookingChange::Reserved,
            starts_at: Some(numeric_starts_at),
        });

        let secret_acct = AccountRef::new(sentinel).unwrap();
        let auth = CalendlyAuthorizer::new([
            (secret_acct.clone(), Operation::ReadEventTypes),
            (secret_acct.clone(), Operation::ReadBookings),
        ]);
        let grant = auth
            .authorize(&memory, &secret_acct, Operation::ReadEventTypes)
            .unwrap();
        let booking_grant = auth
            .authorize(&memory, &secret_acct, Operation::ReadBookings)
            .unwrap();
        let catalog = auth.catalog(memory);
        let selection = catalog.suggest(&grant, &secret_acct, sentinel).unwrap();
        // Reconcilia con la concesión de reservas de esta misma instancia para fabricar
        // CurrentBooking y Reconciliation con el ID de reserva.
        let recon = catalog.reconcile(&booking_grant, &secret_acct).unwrap();
        let event_ref = catalog
            .source()
            .event_types
            .first()
            .cloned()
            .map(|kind| EventRef {
                account_id: AccountRef(kind.account_id.clone()),
                event_type_id: kind.id.clone(),
            });
        let booking_ref = recon.current.first().map(|current| BookingRef {
            account_id: AccountRef(sentinel.into()),
            booking_id: current.booking_id.clone(),
        });
        let (event_ref, booking_ref) = (event_ref.unwrap(), booking_ref.unwrap());

        // Hallazgo 4: todos los tipos sensibles, en `{:?}` y `{:#?}`, sin filtrar el valor
        // sembrado ni los numéricos sensibles.
        let rendereds: Vec<(&str, String)> = vec![
            ("AccountRef", format!("{:?}", secret_acct)),
            ("AccountRef#", format!("{:#?}", secret_acct)),
            ("CalendlyCatalog", format!("{catalog:?}")),
            ("CalendlyCatalog#", format!("{catalog:#?}")),
            ("CalendlyAuthorizer", format!("{auth:?}")),
            ("CalendlyAuthorizer#", format!("{auth:#?}")),
            ("MemoryCalendly", format!("{:?}", catalog.source())),
            ("MemoryCalendly#", format!("{:#?}", catalog.source())),
            (
                "Account",
                format!("{:?}", catalog.source().accounts.values().next().unwrap()),
            ),
            (
                "Account#",
                format!("{:#?}", catalog.source().accounts.values().next().unwrap()),
            ),
            (
                "EventType",
                format!("{:?}", catalog.source().event_types[0]),
            ),
            (
                "EventType#",
                format!("{:#?}", catalog.source().event_types[0]),
            ),
            ("BookingEvent", format!("{:?}", catalog.source().events[0])),
            (
                "BookingEvent#",
                format!("{:#?}", catalog.source().events[0]),
            ),
            ("CalendlyGrant", format!("{grant:?}")),
            ("CalendlyGrant#", format!("{grant:#?}")),
            ("SuggestedEventType", format!("{:?}", selection[0])),
            ("SuggestedEventType#", format!("{:#?}", selection[0])),
            ("CurrentBooking", format!("{:?}", recon.current[0])),
            ("CurrentBooking#", format!("{:#?}", recon.current[0])),
            ("Reconciliation", format!("{recon:?}")),
            ("Reconciliation#", format!("{recon:#?}")),
            ("EventRef", format!("{event_ref:?}")),
            ("EventRef#", format!("{event_ref:#?}")),
            ("BookingRef", format!("{booking_ref:?}")),
            ("BookingRef#", format!("{booking_ref:#?}")),
        ];
        for (label, rendered) in &rendereds {
            // El centinela verifica el `Debug` redactado: ningún tipo sensible debe
            // reproducir en su volcado el nombre, contenido o importes sembrados, ni en
            // `{:?}` ni en `{:#?}`.
            assert!(
                !rendered.contains(sentinel),
                "Debug filtró la cadena en {label}: {rendered}"
            );
            assert!(
                !rendered.contains(&numeric_occurred_at.to_string()),
                "Debug filtró occurred_at en {label}: {rendered}"
            );
            assert!(
                !rendered.contains(&numeric_starts_at.to_string()),
                "Debug filtró starts_at en {label}: {rendered}"
            );
            assert!(
                !rendered.contains(&numeric_duration.to_string()),
                "Debug filtró duration_minutes en {label}: {rendered}"
            );
        }
    }
}
