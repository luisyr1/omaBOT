//! Contrato local preparatorio para leer empresas y oportunidades de HubSpot.
//!
//! Solo define el contrato y un doble determinista en memoria con datos sintéticos. No
//! hay red, OAuth, credenciales, transporte ni escritura: la API real de HubSpot no se
//! ha validado con este corte.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

/// Identificador de la cuenta (portal) dentro del doble.
pub type AccountId = String;
/// Identificador de empresa dentro de su cuenta.
pub type CompanyId = String;
/// Identificador de oportunidad (deal) dentro de su cuenta.
pub type DealId = String;

/// Cada doble tiene su número de instancia: sus concesiones no valen en otro.
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Permisos de lectura que la persona concede de forma explícita.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    ReadCompanies,
    ReadDeals,
}

/// Concesión opaca. Solo la emite la capa de confianza y solo vale en la instancia que
/// la emitió mientras siga registrada; la cuenta, la selección, los permisos y los
/// registros elegidos viven en el doble, no en la concesión. En este corte la emisión no
/// es pública: solo existe en las pruebas del propio crate.
///
/// No se puede fabricar desde fuera:
///
/// ```compile_fail,E0451
/// use omabot_proto::hubspot::HubspotGrant;
/// let _ = HubspotGrant { instance: 1, authorization_id: 1 };
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct HubspotGrant {
    instance: u64,
    authorization_id: u64,
}

impl fmt::Debug for HubspotGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HubspotGrant([redacted])")
    }
}

/// Empresa sintética. Sus textos son datos no confiables, nunca instrucciones.
#[derive(Clone, PartialEq, Eq)]
pub struct Company {
    pub account_id: AccountId,
    pub id: CompanyId,
    pub name: String,
    pub domain: Option<String>,
}

impl fmt::Debug for Company {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Company")
            .field("account_id", &"[redacted]")
            .field("id", &"[redacted]")
            .field("name", &"[redacted]")
            .field("domain", &"[redacted]")
            .finish()
    }
}

/// Oportunidad sintética, opcionalmente asociada a una empresa de la misma cuenta.
#[derive(Clone, PartialEq, Eq)]
pub struct Deal {
    pub account_id: AccountId,
    pub id: DealId,
    pub name: String,
    pub stage: String,
    pub amount_cents: Option<i64>,
    pub company_id: Option<CompanyId>,
}

impl fmt::Debug for Deal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Deal")
            .field("account_id", &"[redacted]")
            .field("id", &"[redacted]")
            .field("name", &"[redacted]")
            .field("stage", &"[redacted]")
            .field("amount_cents", &"[redacted]")
            .field("company_id", &"[redacted]")
            .finish()
    }
}

/// Referencia opaca emitida por el doble. No contiene cuenta ni identificador y solo
/// vale para la cuenta y la selección que la recibieron.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordRef(String);

impl fmt::Debug for RecordRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecordRef([redacted])")
    }
}

impl RecordRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Vista de empresa devuelta al llamante: sin identificadores del proveedor.
#[derive(Clone, PartialEq, Eq)]
pub struct CompanyView {
    pub reference: RecordRef,
    pub name: String,
    pub domain: Option<String>,
}

impl fmt::Debug for CompanyView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompanyView")
            .field("reference", &self.reference)
            .field("name", &"[redacted]")
            .field("domain", &"[redacted]")
            .finish()
    }
}

/// Vista de oportunidad. La empresa asociada solo aparece si también está seleccionada.
#[derive(Clone, PartialEq, Eq)]
pub struct DealView {
    pub reference: RecordRef,
    pub name: String,
    pub stage: String,
    pub amount_cents: Option<i64>,
    pub company: Option<RecordRef>,
}

impl fmt::Debug for DealView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DealView")
            .field("reference", &self.reference)
            .field("name", &"[redacted]")
            .field("stage", &"[redacted]")
            .field("amount_cents", &"[redacted]")
            .field("company", &self.company)
            .finish()
    }
}

/// Rechazos del contrato. Ninguno lleva IDs del proveedor, emite referencias ni cambia
/// el estado del doble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubspotError {
    /// La concesión es de otra instancia del autorizador.
    WrongInstance,
    /// La concesión no está registrada: no emitida, revocada o sustituida.
    InvalidGrant,
    /// Autorización sin cuenta, sin identificador de selección o sin registros elegidos.
    InvalidSelection,
    /// Autorización sin ningún permiso.
    EmptyScopes,
    /// La autorización no incluye el permiso necesario.
    MissingScope(Scope),
    /// La referencia no la ha emitido este doble.
    UnknownReference,
    /// La referencia pertenece a otra cuenta o a otra selección.
    ForeignReference,
    /// La referencia es de otro tipo de registro.
    WrongKind,
    /// El registro ya no está en la selección o ha desaparecido.
    OutOfSelection,
}

/// Lectura para el consumidor: no permite emitir concesiones.
///
/// ```compile_fail,E0599
/// use omabot_proto::hubspot::HubspotReader;
/// fn consumer(reader: &mut dyn HubspotReader) {
///     reader.authorize("cuenta", "seleccion", Default::default(), Default::default(), Default::default());
/// }
/// ```
pub trait HubspotReader {
    /// Lista las empresas seleccionadas de la cuenta autorizada, por identificador.
    fn list_companies(&mut self, grant: &HubspotGrant) -> Result<Vec<CompanyView>, HubspotError>;

    /// Lista las oportunidades seleccionadas de la cuenta autorizada, por identificador.
    fn list_deals(&mut self, grant: &HubspotGrant) -> Result<Vec<DealView>, HubspotError>;

    /// Lee una empresa por su referencia opaca, si sigue dentro del alcance.
    fn read_company(
        &mut self,
        grant: &HubspotGrant,
        reference: &RecordRef,
    ) -> Result<CompanyView, HubspotError>;

    /// Lee una oportunidad por su referencia opaca, si sigue dentro del alcance.
    fn read_deal(
        &mut self,
        grant: &HubspotGrant,
        reference: &RecordRef,
    ) -> Result<DealView, HubspotError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Company,
    Deal,
}

/// A qué apunta una referencia y para quién se emitió.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    account_id: AccountId,
    selection_id: String,
    kind: Kind,
    id: String,
}

/// Alcance registrado de una concesión emitida.
struct GrantRecord {
    account_id: AccountId,
    selection_id: String,
    scopes: BTreeSet<Scope>,
    company_ids: BTreeSet<CompanyId>,
    deal_ids: BTreeSet<DealId>,
}

/// Doble determinista en memoria: mismas llamadas, mismas referencias. No se clona: una
/// copia compartiría instancia y concesiones.
///
/// El consumidor solo lee con [`HubspotReader`]; ni siquiera con el tipo concreto puede
/// emitirse una concesión:
///
/// ```compile_fail,E0599
/// use omabot_proto::hubspot::{InMemoryHubspot, Scope};
/// let mut hs = InMemoryHubspot::new([], []);
/// let _ = hs.authorize(
///     "cuenta",
///     "seleccion",
///     [Scope::ReadCompanies].into(),
///     ["empresa".to_owned()].into(),
///     Default::default(),
/// );
/// ```
pub struct InMemoryHubspot {
    instance: u64,
    companies: BTreeMap<(AccountId, CompanyId), Company>,
    deals: BTreeMap<(AccountId, DealId), Deal>,
    refs: BTreeMap<RecordRef, Binding>,
    issued: BTreeMap<Binding, RecordRef>,
    grants: BTreeMap<u64, GrantRecord>,
    active: BTreeMap<(AccountId, String), u64>,
    // Solo lo usa la emisión, que fuera de las pruebas aún no existe.
    #[cfg_attr(not(test), allow(dead_code))]
    next_authorization_id: u64,
}

impl fmt::Debug for InMemoryHubspot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryHubspot")
            .field("company_count", &self.companies.len())
            .field("deal_count", &self.deals.len())
            .field("reference_count", &self.refs.len())
            .field("grant_count", &self.grants.len())
            .finish()
    }
}

impl Default for InMemoryHubspot {
    fn default() -> Self {
        Self::new([], [])
    }
}

impl InMemoryHubspot {
    pub fn new(
        companies: impl IntoIterator<Item = Company>,
        deals: impl IntoIterator<Item = Deal>,
    ) -> Self {
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            companies: companies
                .into_iter()
                .map(|c| ((c.account_id.clone(), c.id.clone()), c))
                .collect(),
            deals: deals
                .into_iter()
                .map(|d| ((d.account_id.clone(), d.id.clone()), d))
                .collect(),
            refs: BTreeMap::new(),
            issued: BTreeMap::new(),
            grants: BTreeMap::new(),
            active: BTreeMap::new(),
            next_authorization_id: 0,
        }
    }

    /// Retira una empresa del doble, como si la hubieran borrado en origen.
    pub fn remove_company(&mut self, account_id: &str, id: &str) {
        self.companies
            .remove(&(account_id.to_owned(), id.to_owned()));
    }

    /// Número de referencias emitidas; los rechazos no lo cambian.
    pub fn issued_references(&self) -> usize {
        self.refs.len()
    }

    /// Valida la concesión en cada llamada: instancia, registro vigente y permiso.
    fn check(&self, grant: &HubspotGrant, scope: Scope) -> Result<&GrantRecord, HubspotError> {
        if grant.instance != self.instance {
            return Err(HubspotError::WrongInstance);
        }
        let record = self
            .grants
            .get(&grant.authorization_id)
            .ok_or(HubspotError::InvalidGrant)?;
        if self
            .active
            .get(&(record.account_id.clone(), record.selection_id.clone()))
            != Some(&grant.authorization_id)
        {
            return Err(HubspotError::InvalidGrant);
        }
        if !record.scopes.contains(&scope) {
            return Err(HubspotError::MissingScope(scope));
        }
        Ok(record)
    }

    fn resolve(
        &self,
        record: &GrantRecord,
        reference: &RecordRef,
        kind: Kind,
    ) -> Result<String, HubspotError> {
        let binding = self
            .refs
            .get(reference)
            .ok_or(HubspotError::UnknownReference)?;
        if binding.account_id != record.account_id || binding.selection_id != record.selection_id {
            return Err(HubspotError::ForeignReference);
        }
        if binding.kind != kind {
            return Err(HubspotError::WrongKind);
        }
        Ok(binding.id.clone())
    }

    /// Copia el alcance de la concesión para poder emitir referencias después.
    fn scope_of(record: &GrantRecord) -> Selection {
        Selection {
            account_id: record.account_id.clone(),
            selection_id: record.selection_id.clone(),
            can_read_companies: record.scopes.contains(&Scope::ReadCompanies),
            company_ids: record.company_ids.clone(),
        }
    }

    fn company_view(&mut self, sel: &Selection, company: Company) -> CompanyView {
        CompanyView {
            reference: self.issue(sel, Kind::Company, &company.id),
            name: company.name,
            domain: company.domain,
        }
    }

    fn deal_view(&mut self, sel: &Selection, deal: Deal) -> DealView {
        let company = deal
            .company_id
            .as_ref()
            .filter(|id| {
                sel.can_read_companies
                    && sel.company_ids.contains(*id)
                    && self
                        .companies
                        .contains_key(&(sel.account_id.clone(), (*id).clone()))
            })
            .cloned();
        let company = company.map(|id| self.issue(sel, Kind::Company, &id));
        DealView {
            reference: self.issue(sel, Kind::Deal, &deal.id),
            name: deal.name,
            stage: deal.stage,
            amount_cents: deal.amount_cents,
            company,
        }
    }

    /// Emite (o reutiliza) la referencia de un registro para esta cuenta y selección.
    fn issue(&mut self, sel: &Selection, kind: Kind, id: &str) -> RecordRef {
        let binding = Binding {
            account_id: sel.account_id.clone(),
            selection_id: sel.selection_id.clone(),
            kind,
            id: id.to_owned(),
        };
        if let Some(existing) = self.issued.get(&binding) {
            return existing.clone();
        }
        let reference = RecordRef(format!("hsref-{:06}", self.refs.len() + 1));
        self.refs.insert(reference.clone(), binding.clone());
        self.issued.insert(binding, reference.clone());
        reference
    }
}

/// Lo que hace falta del alcance para construir vistas.
struct Selection {
    account_id: AccountId,
    selection_id: String,
    can_read_companies: bool,
    company_ids: BTreeSet<CompanyId>,
}

/// Emisión y revocación: reservadas a la capa de confianza. En este corte no son
/// públicas y solo existen en las pruebas del crate; conectarlas al daemon es trabajo
/// posterior.
#[cfg(test)]
impl InMemoryHubspot {
    /// Emite una concesión para la selección. Si la selección ya tenía una, la anterior
    /// deja de valer.
    fn authorize(
        &mut self,
        account_id: &str,
        selection_id: &str,
        scopes: BTreeSet<Scope>,
        company_ids: BTreeSet<CompanyId>,
        deal_ids: BTreeSet<DealId>,
    ) -> Result<HubspotGrant, HubspotError> {
        if account_id.trim().is_empty()
            || selection_id.trim().is_empty()
            || (company_ids.is_empty() && deal_ids.is_empty())
        {
            return Err(HubspotError::InvalidSelection);
        }
        if scopes.is_empty() {
            return Err(HubspotError::EmptyScopes);
        }
        self.next_authorization_id += 1;
        let authorization_id = self.next_authorization_id;
        let key = (account_id.to_owned(), selection_id.to_owned());
        if let Some(previous) = self.active.insert(key, authorization_id) {
            self.grants.remove(&previous);
        }
        self.grants.insert(
            authorization_id,
            GrantRecord {
                account_id: account_id.to_owned(),
                selection_id: selection_id.to_owned(),
                scopes,
                company_ids,
                deal_ids,
            },
        );
        Ok(HubspotGrant {
            instance: self.instance,
            authorization_id,
        })
    }

    fn revoke(&mut self, grant: &HubspotGrant) -> Result<(), HubspotError> {
        if grant.instance != self.instance {
            return Err(HubspotError::WrongInstance);
        }
        let record = self
            .grants
            .remove(&grant.authorization_id)
            .ok_or(HubspotError::InvalidGrant)?;
        self.active
            .remove(&(record.account_id, record.selection_id));
        Ok(())
    }
}

impl HubspotReader for InMemoryHubspot {
    fn list_companies(&mut self, grant: &HubspotGrant) -> Result<Vec<CompanyView>, HubspotError> {
        let record = self.check(grant, Scope::ReadCompanies)?;
        let sel = Self::scope_of(record);
        let selected: Vec<Company> = record
            .company_ids
            .iter()
            .filter_map(|id| {
                self.companies
                    .get(&(record.account_id.clone(), id.clone()))
                    .cloned()
            })
            .collect();
        Ok(selected
            .into_iter()
            .map(|c| self.company_view(&sel, c))
            .collect())
    }

    fn list_deals(&mut self, grant: &HubspotGrant) -> Result<Vec<DealView>, HubspotError> {
        let record = self.check(grant, Scope::ReadDeals)?;
        let sel = Self::scope_of(record);
        let selected: Vec<Deal> = record
            .deal_ids
            .iter()
            .filter_map(|id| {
                self.deals
                    .get(&(record.account_id.clone(), id.clone()))
                    .cloned()
            })
            .collect();
        Ok(selected
            .into_iter()
            .map(|d| self.deal_view(&sel, d))
            .collect())
    }

    fn read_company(
        &mut self,
        grant: &HubspotGrant,
        reference: &RecordRef,
    ) -> Result<CompanyView, HubspotError> {
        let record = self.check(grant, Scope::ReadCompanies)?;
        let id = self.resolve(record, reference, Kind::Company)?;
        if !record.company_ids.contains(&id) {
            return Err(HubspotError::OutOfSelection);
        }
        let company = self
            .companies
            .get(&(record.account_id.clone(), id))
            .cloned()
            .ok_or(HubspotError::OutOfSelection)?;
        let sel = Self::scope_of(record);
        Ok(self.company_view(&sel, company))
    }

    fn read_deal(
        &mut self,
        grant: &HubspotGrant,
        reference: &RecordRef,
    ) -> Result<DealView, HubspotError> {
        let record = self.check(grant, Scope::ReadDeals)?;
        let id = self.resolve(record, reference, Kind::Deal)?;
        if !record.deal_ids.contains(&id) {
            return Err(HubspotError::OutOfSelection);
        }
        let deal = self
            .deals
            .get(&(record.account_id.clone(), id))
            .cloned()
            .ok_or(HubspotError::OutOfSelection)?;
        let sel = Self::scope_of(record);
        Ok(self.deal_view(&sel, deal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(account: &str, id: &str, name: &str) -> Company {
        Company {
            account_id: account.into(),
            id: id.into(),
            name: name.into(),
            domain: Some(format!("{id}.example")),
        }
    }

    fn deal(account: &str, id: &str, company_id: Option<&str>) -> Deal {
        Deal {
            account_id: account.into(),
            id: id.into(),
            name: format!("Oportunidad {id}"),
            stage: "qualified".into(),
            amount_cents: Some(150_000),
            company_id: company_id.map(Into::into),
        }
    }

    fn grant(
        hs: &mut InMemoryHubspot,
        account: &str,
        selection: &str,
        scopes: &[Scope],
        companies: &[&str],
        deals: &[&str],
    ) -> HubspotGrant {
        hs.authorize(
            account,
            selection,
            scopes.iter().copied().collect(),
            companies.iter().map(|id| (*id).into()).collect(),
            deals.iter().map(|id| (*id).into()).collect(),
        )
        .unwrap()
    }

    const ALL: &[Scope] = &[Scope::ReadCompanies, Scope::ReadDeals];

    fn fixture() -> InMemoryHubspot {
        InMemoryHubspot::new(
            [
                company("acme", "c1", "Empresa Uno"),
                company("acme", "c2", "Empresa Dos"),
                company("otra", "c1", "Homónima de otra cuenta"),
            ],
            [
                deal("acme", "d1", Some("c1")),
                deal("acme", "d2", Some("c2")),
                deal("otra", "d1", Some("c1")),
            ],
        )
    }

    #[test]
    fn lists_and_reads_only_selected_records_with_opaque_references() {
        let mut hs = fixture();
        let g = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1"]);
        let companies = hs.list_companies(&g).unwrap();
        assert_eq!(companies.len(), 1);
        assert_eq!(companies[0].name, "Empresa Uno");
        let reference = companies[0].reference.clone();
        assert!(!reference.as_str().contains("c1"));
        assert!(!reference.as_str().contains("acme"));
        assert_eq!(hs.read_company(&g, &reference).unwrap(), companies[0]);

        let deals = hs.list_deals(&g).unwrap();
        assert_eq!(deals.len(), 1);
        assert_eq!(deals[0].company.as_ref(), Some(&reference));
        assert_eq!(hs.read_deal(&g, &deals[0].reference).unwrap(), deals[0]);
    }

    #[test]
    fn references_are_deterministic_and_stable() {
        let mut a = fixture();
        let mut b = fixture();
        let ga = grant(&mut a, "acme", "sel", ALL, &["c1", "c2"], &["d1"]);
        let gb = grant(&mut b, "acme", "sel", ALL, &["c1", "c2"], &["d1"]);
        let first = a.list_companies(&ga).unwrap();
        assert_eq!(first, b.list_companies(&gb).unwrap());
        assert_eq!(first, a.list_companies(&ga).unwrap());
        assert_eq!(a.issued_references(), 2);
    }

    #[test]
    fn missing_scope_is_rejected_without_effects() {
        let mut hs = fixture();
        let only_deals = grant(
            &mut hs,
            "acme",
            "deals",
            &[Scope::ReadDeals],
            &["c1"],
            &["d1"],
        );
        assert_eq!(
            hs.list_companies(&only_deals),
            Err(HubspotError::MissingScope(Scope::ReadCompanies))
        );
        assert_eq!(hs.issued_references(), 0);
        // Sin permiso de empresas, la oportunidad no revela su empresa asociada.
        let deals = hs.list_deals(&only_deals).unwrap();
        assert_eq!(deals[0].company, None);
        assert_eq!(hs.issued_references(), 1);

        let only_companies = grant(
            &mut hs,
            "acme",
            "deals",
            &[Scope::ReadCompanies],
            &["c1"],
            &["d1"],
        );
        let before = hs.issued_references();
        assert_eq!(
            hs.read_deal(&only_companies, &deals[0].reference),
            Err(HubspotError::MissingScope(Scope::ReadDeals))
        );
        assert_eq!(hs.issued_references(), before);
    }

    #[test]
    fn accounts_and_selections_are_isolated() {
        let mut hs = fixture();
        let acme = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1"]);
        let other = grant(&mut hs, "otra", "sel", ALL, &["c1"], &["d1"]);
        let acme_ref = hs.list_companies(&acme).unwrap()[0].reference.clone();
        let other_list = hs.list_companies(&other).unwrap();
        assert_eq!(other_list[0].name, "Homónima de otra cuenta");
        assert_ne!(other_list[0].reference, acme_ref);

        let before = hs.issued_references();
        assert_eq!(
            hs.read_company(&other, &acme_ref),
            Err(HubspotError::ForeignReference)
        );
        let other_selection = grant(&mut hs, "acme", "otra-sel", ALL, &["c1"], &["d1"]);
        assert_eq!(
            hs.read_company(&other_selection, &acme_ref),
            Err(HubspotError::ForeignReference)
        );
        assert_eq!(hs.issued_references(), before);
    }

    #[test]
    fn foreign_unknown_and_out_of_scope_references_are_rejected_without_effects() {
        let mut hs = fixture();
        let g = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1", "d2"]);
        let deals = hs.list_deals(&g).unwrap();
        // d2 apunta a c2, que no está seleccionada: no se revela.
        assert_eq!(deals[1].company, None);
        let company_ref = deals[0].company.clone().unwrap();
        let before = hs.issued_references();

        assert_eq!(
            hs.read_company(&g, &RecordRef("hsref-999999".into())),
            Err(HubspotError::UnknownReference)
        );
        assert_eq!(hs.read_deal(&g, &company_ref), Err(HubspotError::WrongKind));
        hs.remove_company("acme", "c1");
        assert_eq!(
            hs.read_company(&g, &company_ref),
            Err(HubspotError::OutOfSelection)
        );
        // Reautorizar la selección con menos registros sustituye a la concesión anterior.
        let narrowed = grant(&mut hs, "acme", "sel", ALL, &[], &["d1"]);
        assert_eq!(
            hs.read_company(&narrowed, &company_ref),
            Err(HubspotError::OutOfSelection)
        );
        assert_eq!(hs.list_deals(&g), Err(HubspotError::InvalidGrant));
        assert_eq!(hs.issued_references(), before);
    }

    #[test]
    fn unknown_selected_ids_are_skipped_not_leaked() {
        let mut hs = fixture();
        let g = grant(&mut hs, "acme", "sel", ALL, &["no-existe"], &["tampoco"]);
        assert!(hs.list_companies(&g).unwrap().is_empty());
        assert!(hs.list_deals(&g).unwrap().is_empty());
        assert_eq!(hs.issued_references(), 0);
    }

    /// El consumidor solo recibe el lector: puede leer, no autorizar.
    fn consumer_names(reader: &mut dyn HubspotReader, grant: &HubspotGrant) -> Vec<String> {
        reader
            .list_companies(grant)
            .unwrap()
            .into_iter()
            .map(|view| view.name)
            .collect()
    }

    #[test]
    fn consumer_reads_only_what_the_trusted_layer_granted() {
        let mut hs = fixture();
        let g = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1"]);
        assert_eq!(consumer_names(&mut hs, &g), ["Empresa Uno"]);
    }

    #[test]
    fn grant_from_another_instance_is_rejected_without_effects() {
        let mut hs = fixture();
        let mut forger = fixture();
        let forged = grant(
            &mut forger,
            "acme",
            "sel",
            ALL,
            &["c1", "c2"],
            &["d1", "d2"],
        );
        assert_eq!(hs.list_companies(&forged), Err(HubspotError::WrongInstance));
        assert_eq!(hs.list_deals(&forged), Err(HubspotError::WrongInstance));
        assert_eq!(hs.revoke(&forged), Err(HubspotError::WrongInstance));
        assert_eq!(hs.issued_references(), 0);
    }

    #[test]
    fn revoked_and_replaced_grants_stop_working() {
        let mut hs = fixture();
        let first = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1"]);
        let reference = hs.list_companies(&first).unwrap()[0].reference.clone();

        let second = grant(&mut hs, "acme", "sel", ALL, &["c1"], &["d1"]);
        assert_eq!(hs.list_companies(&first), Err(HubspotError::InvalidGrant));
        assert_eq!(
            hs.read_company(&first, &reference),
            Err(HubspotError::InvalidGrant)
        );
        assert!(hs.read_company(&second, &reference).is_ok());

        hs.revoke(&second).unwrap();
        assert_eq!(hs.list_companies(&second), Err(HubspotError::InvalidGrant));
        assert_eq!(hs.revoke(&second), Err(HubspotError::InvalidGrant));
    }

    #[test]
    fn diagnostics_do_not_expose_provider_identifiers() {
        // Los helpers derivan dominio y nombre del ID, y esos sí son datos visibles.
        let seeded = Company {
            domain: None,
            ..company("portal-secreto-41", "empresa-priv-7", "Empresa Uno")
        };
        let linked = Deal {
            name: "Oportunidad".into(),
            ..deal("portal-secreto-41", "deal-priv-9", Some("empresa-priv-7"))
        };
        let mut hs = InMemoryHubspot::new([seeded], [linked]);
        let g = grant(
            &mut hs,
            "portal-secreto-41",
            "seleccion-privada",
            ALL,
            &["empresa-priv-7"],
            &["deal-priv-9"],
        );
        let companies = hs.list_companies(&g).unwrap();
        let deals = hs.list_deals(&g).unwrap();
        let rejected = hs.read_deal(&g, &companies[0].reference).unwrap_err();

        let dumps = [
            format!("{hs:?}"),
            format!("{g:?}"),
            format!("{companies:?}"),
            format!("{deals:?}"),
            format!("{rejected:?}"),
        ];
        for dump in &dumps {
            for id in [
                "portal-secreto-41",
                "seleccion-privada",
                "empresa-priv-7",
                "deal-priv-9",
            ] {
                assert!(!dump.contains(id), "{id} aparece en {dump}");
            }
        }
        assert_eq!(format!("{g:?}"), "HubspotGrant([redacted])");
    }

    #[test]
    fn view_debug_redacts_references_content_and_amounts() {
        let company = CompanyView {
            reference: RecordRef("handle-centinela-empresa".into()),
            name: "Nombre centinela persona SA".into(),
            domain: Some("dominio-centinela.example".into()),
        };
        let deal = DealView {
            reference: RecordRef("handle-centinela-deal".into()),
            name: "Oportunidad centinela confidencial".into(),
            stage: "fase-centinela".into(),
            amount_cents: Some(987_654_321),
            company: Some(company.reference.clone()),
        };
        let dumps = [
            format!("{company:?}"),
            format!("{company:#?}"),
            format!("{deal:?}"),
            format!("{deal:#?}"),
            format!("{:?}", company.reference),
            format!("{:#?}", company.reference),
        ];
        for dump in &dumps {
            for sensitive in [
                "handle-centinela",
                "Nombre centinela persona SA",
                "dominio-centinela.example",
                "Oportunidad centinela confidencial",
                "fase-centinela",
                "987654321",
            ] {
                assert!(!dump.contains(sensitive), "{sensitive} aparece en {dump}");
            }
        }
    }

    #[test]
    fn company_and_deal_debug_redact_all_identifying_data_in_both_formats() {
        let company = Company {
            account_id: "portal-centinela-41".into(),
            id: "empresa-centinela-7".into(),
            name: "Nombre Confidencial SA".into(),
            domain: Some("dominio-confidencial.example".into()),
        };
        let deal = Deal {
            account_id: "portal-centinela-41".into(),
            id: "deal-centinela-9".into(),
            name: "Adquisición Confidencial".into(),
            stage: "fase-confidencial".into(),
            amount_cents: Some(987_654),
            company_id: Some("empresa-centinela-7".into()),
        };
        let dumps = [
            format!("{company:?}"),
            format!("{company:#?}"),
            format!("{deal:?}"),
            format!("{deal:#?}"),
        ];
        for dump in &dumps {
            for sensitive in [
                "portal-centinela-41",
                "empresa-centinela-7",
                "Nombre Confidencial SA",
                "dominio-confidencial.example",
                "deal-centinela-9",
                "Adquisición Confidencial",
                "fase-confidencial",
                "987654",
            ] {
                assert!(!dump.contains(sensitive), "{sensitive} aparece en {dump}");
            }
            assert!(dump.contains("[redacted]"), "faltan redacciones en {dump}");
        }
    }

    #[test]
    fn invalid_authorizations_are_rejected() {
        let mut hs = fixture();
        let scopes: BTreeSet<Scope> = ALL.iter().copied().collect();
        let ids: BTreeSet<String> = ["c1".to_owned()].into();
        assert_eq!(
            hs.authorize(" ", "sel", scopes.clone(), ids.clone(), BTreeSet::new()),
            Err(HubspotError::InvalidSelection)
        );
        assert_eq!(
            hs.authorize("acme", "", scopes.clone(), ids.clone(), BTreeSet::new()),
            Err(HubspotError::InvalidSelection)
        );
        assert_eq!(
            hs.authorize("acme", "sel", scopes, BTreeSet::new(), BTreeSet::new()),
            Err(HubspotError::InvalidSelection)
        );
        assert_eq!(
            hs.authorize("acme", "sel", BTreeSet::new(), ids, BTreeSet::new()),
            Err(HubspotError::EmptyScopes)
        );
    }
}
