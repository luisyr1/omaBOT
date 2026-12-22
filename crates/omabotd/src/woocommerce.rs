//! Contrato local de WooCommerce, solo lectura: tienda, pedidos y productos seleccionados.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria. **No** hay
//! integración real con WooCommerce: ni API REST, ni transporte de red, ni claves de
//! consumidor, ni gestión de credenciales. Los datos de las pruebas son sintéticos. El
//! contrato **solo lee**: no hay ninguna operación que modifique pedidos, stock, precios,
//! cobros ni reembolsos.
//!
//! # Fronteras
//!
//! - `WooCommerceAuthorizer` es lo único que emite concesiones (`WooCommerceGrant`). Es
//!   `pub(crate)`: un consumidor externo no puede construirlo ni emitir concesiones. Cada
//!   concesión es opaca, queda registrada en su instancia y va ligada a una tienda, una
//!   selección de pedidos y productos y un permiso de lectura.
//! - `WooCommerceClient` es lo que usa el consumidor dentro del crate. Solo se obtiene del
//!   autorizador, no puede emitir concesiones y exige y revalida una concesión registrada
//!   en **cada** operación, antes de tocar el origen de datos. También es `pub(crate)`.
//! - `MemoryWooCommerce` es el doble. Solo se puede sembrar desde fuera: no expone ninguna
//!   lectura pública; se lee únicamente a través de un cliente.
//! - Cada tienda es un espacio aparte: pedidos y productos se guardan por
//!   `(tienda, referencia)`, así que la misma referencia en dos tiendas son dos registros
//!   distintos, y una concesión de una tienda no sirve para otra.
//! - Las referencias (`StoreId`, `OrderRef`, `ProductRef`) son opacas y su `Debug` está
//!   redactado. También se redactan en `Debug` los datos del comprador (`Buyer`), el número
//!   visible del pedido, el nombre de la tienda y el nombre de los productos.
//! - Los importes son `Money`: unidades menores enteras (céntimos) con una moneda
//!   explícita (`Currency`), nunca coma flotante. Al sembrar, la moneda de pedidos y
//!   productos debe coincidir con la de la tienda.
//!
//! El flujo completo (autorizar, leer, rechazar) se prueba en los tests internos del
//! módulo (`src/woocommerce/tests.rs`), porque el autorizador no es público.
//!
//! Lo que un consumidor externo no puede hacer. Cada ejemplo falla con el código de error
//! esperado, para que no pase por otra causa.
//!
//! Construir el autorizador:
//!
//! ```compile_fail,E0603
//! use omabotd::woocommerce::WooCommerceAuthorizer;
//! let _ = WooCommerceAuthorizer::new([]);
//! ```
//!
//! Fabricar o autoemitir una concesión:
//!
//! ```compile_fail,E0603
//! use omabotd::woocommerce::WooCommerceGrant;
//! let _ = WooCommerceGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail,E0603
//! use omabotd::woocommerce::{MemoryWooCommerce, WooCommerceClient};
//! let _ = WooCommerceClient { source: std::sync::Mutex::new(MemoryWooCommerce::default()) };
//! ```
//!
//! Leer pedidos o productos sin concesión, por el cliente:
//!
//! ```compile_fail,E0603
//! use omabotd::woocommerce::WooCommerceClient;
//! let _ = WooCommerceClient::orders;
//! ```
//!
//! Leer del doble directamente:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let memory = MemoryWooCommerce::default();
//! let _ = memory.orders();
//! ```
//!
//! No existe ningún permiso de escritura:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::Permission;
//! let _ = Permission::WriteOrders;
//! ```
//!
//! Ni operación para modificar o cancelar pedidos:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let _ = MemoryWooCommerce::default().update_order_status();
//! ```
//!
//! Ni para ajustar el stock:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let _ = MemoryWooCommerce::default().set_stock_quantity();
//! ```
//!
//! Ni para cambiar precios:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let _ = MemoryWooCommerce::default().update_price();
//! ```
//!
//! Ni para cobrar:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let _ = MemoryWooCommerce::default().capture_payment();
//! ```
//!
//! Ni para reembolsar:
//!
//! ```compile_fail,E0599
//! use omabotd::woocommerce::MemoryWooCommerce;
//! let _ = MemoryWooCommerce::default().create_refund();
//! ```

// Autorizador y cliente son `pub(crate)` y, hasta que un consumidor del crate los use, solo
// los ejercitan las pruebas: por eso se permite el código sin uso en este módulo.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn checked_id(value: String, max: usize) -> Result<String, WooCommerceError> {
    if value.trim().is_empty() || value.len() > max {
        return Err(WooCommerceError::InvalidId);
    }
    Ok(value)
}

/// Tienda WooCommerce (un sitio). Opaca: su `Debug` no muestra el identificador.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct StoreId(String);

impl fmt::Debug for StoreId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoreId([oculto])")
    }
}

impl StoreId {
    pub fn new(value: impl Into<String>) -> Result<Self, WooCommerceError> {
        checked_id(value.into(), 128).map(Self)
    }
}

/// Referencia de pedido, válida solo dentro de su tienda.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct OrderRef(String);

impl fmt::Debug for OrderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OrderRef([oculta])")
    }
}

impl OrderRef {
    pub fn new(value: impl Into<String>) -> Result<Self, WooCommerceError> {
        checked_id(value.into(), 256).map(Self)
    }
}

/// Referencia de producto, válida solo dentro de su tienda.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ProductRef(String);

impl fmt::Debug for ProductRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProductRef([oculta])")
    }
}

impl ProductRef {
    pub fn new(value: impl Into<String>) -> Result<Self, WooCommerceError> {
        checked_id(value.into(), 256).map(Self)
    }
}

/// Código de moneda ISO 4217: tres letras mayúsculas ASCII.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Currency(String);

impl Currency {
    pub fn new(code: impl Into<String>) -> Result<Self, WooCommerceError> {
        let code = code.into();
        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(WooCommerceError::InvalidCurrency);
        }
        Ok(Self(code))
    }

    pub fn code(&self) -> &str {
        &self.0
    }
}

/// Importe en unidades menores (p. ej. céntimos) con moneda explícita. Sin coma flotante.
#[derive(Clone, Eq, PartialEq)]
pub struct Money {
    minor_units: i64,
    currency: Currency,
}

impl fmt::Debug for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Money")
            .field("minor_units", &"[oculto]")
            .field("currency", &self.currency)
            .finish()
    }
}

impl Money {
    pub fn new(minor_units: i64, currency: Currency) -> Self {
        Self {
            minor_units,
            currency,
        }
    }

    pub fn minor_units(&self) -> i64 {
        self.minor_units
    }

    pub fn currency(&self) -> &Currency {
        &self.currency
    }
}

/// Selección explícita de pedidos y productos permitidos para una lectura.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    orders: BTreeSet<OrderRef>,
    products: BTreeSet<ProductRef>,
}

impl Selection {
    /// Selección vacía: basta para leer los datos generales de la tienda.
    pub fn store_only() -> Self {
        Self::default()
    }

    pub fn orders(orders: impl IntoIterator<Item = OrderRef>) -> Self {
        Self {
            orders: orders.into_iter().collect(),
            products: BTreeSet::new(),
        }
    }

    pub fn products(products: impl IntoIterator<Item = ProductRef>) -> Self {
        Self {
            orders: BTreeSet::new(),
            products: products.into_iter().collect(),
        }
    }
}

/// Permisos del contrato. Todos son de lectura: no existe ninguno de escritura.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    ReadStore,
    ReadOrders,
    ReadProducts,
}

/// Prueba opaca de autorización. Solo la emite [`WooCommerceAuthorizer::authorize`]; el
/// consumidor no puede construirla, clonarla ni alterarla. Lo que autoriza (tienda,
/// selección y permiso) vive en el registro de la instancia que la emitió.
pub(crate) struct WooCommerceGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for WooCommerceGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WooCommerceGrant([oculto])")
    }
}

/// Datos generales de la tienda. Su `Debug` no muestra el nombre.
#[derive(Clone, Eq, PartialEq)]
pub struct Store {
    pub name: String,
    pub currency: Currency,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("name", &"[oculto]")
            .field("currency", &self.currency)
            .finish()
    }
}

/// Datos del comprador. Su `Debug` no muestra ningún dato personal.
#[derive(Clone, Eq, PartialEq)]
pub struct Buyer {
    pub name: String,
    pub email: String,
    pub phone: String,
}

impl fmt::Debug for Buyer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Buyer([oculto])")
    }
}

/// Estados de pedido de WooCommerce. Solo se leen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderStatus {
    Pending,
    Processing,
    OnHold,
    Completed,
    Cancelled,
    Refunded,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineItem {
    pub product: ProductRef,
    pub quantity: u32,
    pub unit_price: Money,
}

/// Pedido. Su `Debug` oculta el número visible y al comprador (ver [`Buyer`]).
#[derive(Clone, Eq, PartialEq)]
pub struct Order {
    pub reference: OrderRef,
    /// Número visible del pedido; no es la referencia opaca.
    pub number: String,
    pub status: OrderStatus,
    pub line_items: Vec<LineItem>,
    pub total: Money,
    pub buyer: Buyer,
}

impl fmt::Debug for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Order")
            .field("reference", &self.reference)
            .field("number", &"[oculto]")
            .field("status", &self.status)
            .field("line_items", &self.line_items)
            .field("total", &self.total)
            .field("buyer", &self.buyer)
            .finish()
    }
}

/// Producto. Su `Debug` no muestra el nombre.
#[derive(Clone, Eq, PartialEq)]
pub struct Product {
    pub reference: ProductRef,
    pub name: String,
    pub price: Money,
    /// `None` si la tienda no gestiona el stock de este producto.
    pub stock_quantity: Option<i64>,
}

impl fmt::Debug for Product {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Product")
            .field("reference", &self.reference)
            .field("name", &"[oculto]")
            .field("price", &self.price)
            .field("stock_quantity", &self.stock_quantity)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WooCommerceError {
    InvalidId,
    InvalidCurrency,
    /// Al sembrar: el importe no está en la moneda de la tienda.
    CurrencyMismatch,
    /// La tienda no está sembrada en el doble.
    UnknownStore,
    PermissionDenied,
    /// Se pidió leer pedidos o productos con una selección vacía.
    EmptySelection,
    NotSelected,
    NotFound,
    InvalidGrant,
}

/// Lo que autoriza una concesión emitida.
struct GrantScope {
    store: StoreId,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe)
/// y sus clientes (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    fn grants(&self) -> MutexGuard<'_, BTreeMap<u64, GrantScope>> {
        self.grants.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Valida la concesión para la tienda y el permiso. Devuelve la selección autorizada.
    fn validate(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
        permission: Permission,
    ) -> Result<Selection, WooCommerceError> {
        if grant.instance != self.instance {
            return Err(WooCommerceError::InvalidGrant);
        }
        let grants = self.grants();
        let scope = grants
            .get(&grant.nonce)
            .ok_or(WooCommerceError::InvalidGrant)?;
        if scope.store != *store || scope.permission != permission {
            return Err(WooCommerceError::InvalidGrant);
        }
        Ok(scope.selection.clone())
    }
}

/// Autoriza lecturas con selección explícita y emite concesiones registradas.
pub(crate) struct WooCommerceAuthorizer {
    permissions: BTreeMap<StoreId, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for WooCommerceAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WooCommerceAuthorizer([oculto])")
    }
}

impl WooCommerceAuthorizer {
    pub(crate) fn new(stores: impl IntoIterator<Item = (StoreId, Vec<Permission>)>) -> Self {
        Self {
            permissions: stores
                .into_iter()
                .map(|(store, permissions)| (store, permissions.into_iter().collect()))
                .collect(),
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite una concesión. Un rechazo no reserva nonce ni registra nada.
    pub(crate) fn authorize(
        &self,
        store: &StoreId,
        selection: Selection,
        permission: Permission,
    ) -> Result<WooCommerceGrant, WooCommerceError> {
        if !self
            .permissions
            .get(store)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(WooCommerceError::PermissionDenied);
        }
        let empty = match permission {
            Permission::ReadStore => false,
            Permission::ReadOrders => selection.orders.is_empty(),
            Permission::ReadProducts => selection.products.is_empty(),
        };
        if empty {
            return Err(WooCommerceError::EmptySelection);
        }
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        self.registry.grants().insert(
            nonce,
            GrantScope {
                store: store.clone(),
                selection,
                permission,
            },
        );
        Ok(WooCommerceGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Número de concesiones registradas, para comprobar que un rechazo no deja rastro.
    pub(crate) fn issued(&self) -> usize {
        self.registry.grants().len()
    }

    /// Cliente para el consumidor sobre el doble en memoria. Valida contra el registro de
    /// esta instancia; no puede emitir concesiones.
    pub(crate) fn client(&self, memory: MemoryWooCommerce) -> WooCommerceClient {
        WooCommerceClient {
            registry: Arc::clone(&self.registry),
            source: Mutex::new(memory),
        }
    }
}

/// Cliente que recibe el consumidor: solo lectura. Exige y valida la concesión en cada
/// operación antes de tocar el origen de datos.
pub(crate) struct WooCommerceClient {
    registry: Arc<Registry>,
    source: Mutex<MemoryWooCommerce>,
}

impl fmt::Debug for WooCommerceClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WooCommerceClient([oculto])")
    }
}

impl WooCommerceClient {
    fn source(&self) -> MutexGuard<'_, MemoryWooCommerce> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Datos generales de la tienda.
    pub(crate) fn store(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
    ) -> Result<Store, WooCommerceError> {
        self.registry
            .validate(grant, store, Permission::ReadStore)?;
        self.source().fetch_store(store)
    }

    /// Pedidos de la selección que existen en la tienda.
    pub(crate) fn orders(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
    ) -> Result<Vec<Order>, WooCommerceError> {
        let selection = self
            .registry
            .validate(grant, store, Permission::ReadOrders)?;
        self.source().fetch_orders(store, selection.orders.iter())
    }

    /// Un pedido seleccionado.
    pub(crate) fn order(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
        order: &OrderRef,
    ) -> Result<Order, WooCommerceError> {
        let selection = self
            .registry
            .validate(grant, store, Permission::ReadOrders)?;
        if !selection.orders.contains(order) {
            return Err(WooCommerceError::NotSelected);
        }
        self.source()
            .fetch_orders(store, std::iter::once(order))?
            .pop()
            .ok_or(WooCommerceError::NotFound)
    }

    /// Productos de la selección que existen en la tienda.
    pub(crate) fn products(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
    ) -> Result<Vec<Product>, WooCommerceError> {
        let selection = self
            .registry
            .validate(grant, store, Permission::ReadProducts)?;
        self.source()
            .fetch_products(store, selection.products.iter())
    }

    /// Un producto seleccionado.
    pub(crate) fn product(
        &self,
        grant: &WooCommerceGrant,
        store: &StoreId,
        product: &ProductRef,
    ) -> Result<Product, WooCommerceError> {
        let selection = self
            .registry
            .validate(grant, store, Permission::ReadProducts)?;
        if !selection.products.contains(product) {
            return Err(WooCommerceError::NotSelected);
        }
        self.source()
            .fetch_products(store, std::iter::once(product))?
            .pop()
            .ok_or(WooCommerceError::NotFound)
    }
}

/// Contador del doble, para comprobar en pruebas que un rechazo no llega a consultar los
/// datos. Solo cuenta; no da acceso a nada.
#[derive(Clone, Debug, Default)]
pub struct EffectCounter(Arc<AtomicUsize>);

impl EffectCounter {
    /// Consultas que han llegado al doble.
    pub fn lookups(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Doble determinista, completamente en memoria y sin efectos fuera del proceso. Solo se
/// siembra; se lee únicamente a través de `WooCommerceClient`. Pedidos y productos se
/// guardan por `(tienda, referencia)`: ninguna tienda ve los de otra.
#[derive(Default)]
pub struct MemoryWooCommerce {
    stores: BTreeMap<StoreId, Store>,
    orders: BTreeMap<(StoreId, OrderRef), Order>,
    products: BTreeMap<(StoreId, ProductRef), Product>,
    effects: EffectCounter,
}

impl fmt::Debug for MemoryWooCommerce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryWooCommerce([oculto])")
    }
}

impl MemoryWooCommerce {
    pub fn insert_store(&mut self, store: StoreId, data: Store) {
        self.stores.insert(store, data);
    }

    /// Siembra un pedido. Total y líneas deben ir en la moneda de la tienda.
    pub fn insert_order(&mut self, store: StoreId, order: Order) -> Result<(), WooCommerceError> {
        let currency = self.store_currency(&store)?;
        if order.total.currency != *currency
            || order
                .line_items
                .iter()
                .any(|item| item.unit_price.currency != *currency)
        {
            return Err(WooCommerceError::CurrencyMismatch);
        }
        self.orders.insert((store, order.reference.clone()), order);
        Ok(())
    }

    /// Siembra un producto. El precio debe ir en la moneda de la tienda.
    pub fn insert_product(
        &mut self,
        store: StoreId,
        product: Product,
    ) -> Result<(), WooCommerceError> {
        if product.price.currency != *self.store_currency(&store)? {
            return Err(WooCommerceError::CurrencyMismatch);
        }
        self.products
            .insert((store, product.reference.clone()), product);
        Ok(())
    }

    pub fn effect_counter(&self) -> EffectCounter {
        self.effects.clone()
    }

    fn store_currency(&self, store: &StoreId) -> Result<&Currency, WooCommerceError> {
        self.stores
            .get(store)
            .map(|s| &s.currency)
            .ok_or(WooCommerceError::UnknownStore)
    }

    fn lookup(&self, store: &StoreId) -> Result<(), WooCommerceError> {
        self.effects.0.fetch_add(1, Ordering::SeqCst);
        self.store_currency(store).map(|_| ())
    }

    fn fetch_store(&self, store: &StoreId) -> Result<Store, WooCommerceError> {
        self.lookup(store)?;
        self.stores
            .get(store)
            .cloned()
            .ok_or(WooCommerceError::UnknownStore)
    }

    fn fetch_orders<'a>(
        &self,
        store: &StoreId,
        selected: impl Iterator<Item = &'a OrderRef>,
    ) -> Result<Vec<Order>, WooCommerceError> {
        self.lookup(store)?;
        Ok(selected
            .filter_map(|order| self.orders.get(&(store.clone(), order.clone())).cloned())
            .collect())
    }

    fn fetch_products<'a>(
        &self,
        store: &StoreId,
        selected: impl Iterator<Item = &'a ProductRef>,
    ) -> Result<Vec<Product>, WooCommerceError> {
        self.lookup(store)?;
        Ok(selected
            .filter_map(|product| {
                self.products
                    .get(&(store.clone(), product.clone()))
                    .cloned()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests;
