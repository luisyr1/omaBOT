//! Contrato local de Shopify, solo lectura: tiendas, pedidos y productos seleccionados.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria. **No** hay
//! integración real con Shopify: ni API, ni transporte de red, ni claves, ni gestión de
//! credenciales. Los datos de las pruebas son sintéticos. El contrato **solo lee**: no
//! hay ninguna operación que modifique pedidos, stock, precios ni cobros.
//!
//! # Fronteras
//!
//! - `ShopifyAuthorizer` es lo único que emite concesiones ([`ShopifyGrant`]). Cada
//!   concesión es opaca, queda registrada en su instancia y va ligada a una tienda, una
//!   selección de pedidos y productos y un permiso de lectura.
//! - [`ShopifyClient`] es lo que recibe el consumidor. Solo se obtiene del autorizador
//!   (creado internamente), no puede emitir concesiones y exige y revalida una
//!   concesión registrada en **cada** operación, antes de tocar el origen de datos.
//! - [`MemoryShopify`] es el doble. Solo se puede sembrar; no expone ninguna lectura
//!   pública: se usa únicamente a través de un [`ShopifyClient`].
//! - Las referencias ([`ShopId`], [`OrderRef`], [`ProductRef`]) son opacas y su `Debug`
//!   está redactado. Los datos del comprador ([`Buyer`]) también.
//! - Los importes son [`Money`]: unidades menores enteras (céntimos) con una moneda
//!   explícita ([`Currency`]), nunca coma flotante. Al sembrar, la moneda de pedidos y
//!   productos debe coincidir con la de la tienda.
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::shopify::{MemoryShopify, ShopId};
//! let memory = MemoryShopify::default();
//! let _ = memory.orders(&ShopId::new("t").unwrap());
//! ```
//!
//! El consumidor no puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::shopify::ShopifyGrant;
//! let _ = ShopifyGrant { instance: 1, nonce: 1 };
//! ```
//!
//! El autorizador no se puede construir desde otro crate:
//!
//! ```compile_fail
//! use omabotd::shopify::{Permission, ShopId, ShopifyAuthorizer};
//! let _ = ShopifyAuthorizer::new([(ShopId::new("t").unwrap(), vec![Permission::ReadShop])]);
//! ```
//!
//! Tampoco se pueden solicitar ni autoemitir concesiones:
//!
//! ```compile_fail
//! use omabotd::shopify::{Permission, Selection, ShopId, ShopifyAuthorizer};
//! let auth = ShopifyAuthorizer::new([]);
//! let _ = auth.authorize(&ShopId::new("t").unwrap(), Selection::shop_only(), Permission::ReadShop);
//! ```
//!
//! Una lectura exige una concesión:
//!
//! ```compile_fail
//! use omabotd::shopify::{ShopId, ShopifyClient};
//! let client = ShopifyClient { registry: todo!(), source: todo!() };
//! let _ = client.shop(&todo!(), &ShopId::new("t").unwrap());
//! ```
//!
//! Ni montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::shopify::{MemoryShopify, ShopifyClient};
//! let _ = ShopifyClient { source: std::sync::Mutex::new(MemoryShopify::default()) };
//! ```
//!
//! Ni emitir concesiones desde el cliente:
//!
//! ```compile_fail
//! use omabotd::shopify::{
//!     MemoryShopify, OrderRef, Permission, Selection, ShopId, ShopifyAuthorizer,
//! };
//! let shop = ShopId::new("t").unwrap();
//! let auth = ShopifyAuthorizer::new([(shop.clone(), vec![Permission::ReadOrders])]);
//! let client = auth.client(MemoryShopify::default());
//! let selection = Selection::orders([OrderRef::new("p").unwrap()]);
//! let _ = client.authorize(&shop, selection, Permission::ReadOrders);
//! ```
//!
//! No existe ningún permiso de escritura:
//!
//! ```compile_fail
//! use omabotd::shopify::Permission;
//! let _ = Permission::WriteOrders;
//! ```
//!
//! Ni operación para modificar o cancelar pedidos:
//!
//! ```compile_fail
//! use omabotd::shopify::{MemoryShopify, OrderRef, ShopId, ShopifyAuthorizer};
//! let auth = ShopifyAuthorizer::new([]);
//! let client = auth.client(MemoryShopify::default());
//! let _ = client.cancel_order(&ShopId::new("t").unwrap(), &OrderRef::new("p").unwrap());
//! ```
//!
//! Ni para ajustar el stock:
//!
//! ```compile_fail
//! use omabotd::shopify::{MemoryShopify, ProductRef, ShopId, ShopifyAuthorizer};
//! let auth = ShopifyAuthorizer::new([]);
//! let client = auth.client(MemoryShopify::default());
//! let _ = client.adjust_inventory(&ShopId::new("t").unwrap(), &ProductRef::new("x").unwrap(), -1);
//! ```
//!
//! Ni para cambiar precios:
//!
//! ```compile_fail
//! use omabotd::shopify::{Currency, MemoryShopify, Money, ProductRef, ShopId, ShopifyAuthorizer};
//! let auth = ShopifyAuthorizer::new([]);
//! let client = auth.client(MemoryShopify::default());
//! let price = Money::new(1, Currency::new("EUR").unwrap());
//! let _ = client.update_price(&ShopId::new("t").unwrap(), &ProductRef::new("x").unwrap(), price);
//! ```
//!
//! Ni para cobrar o reembolsar:
//!
//! ```compile_fail
//! use omabotd::shopify::{MemoryShopify, OrderRef, ShopId, ShopifyAuthorizer};
//! let auth = ShopifyAuthorizer::new([]);
//! let client = auth.client(MemoryShopify::default());
//! let _ = client.refund(&ShopId::new("t").unwrap(), &OrderRef::new("p").unwrap());
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[allow(dead_code)]
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn checked_id(value: String, max: usize) -> Result<String, ShopifyError> {
    if value.trim().is_empty() || value.len() > max {
        return Err(ShopifyError::InvalidId);
    }
    Ok(value)
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ShopId(String);

impl fmt::Debug for ShopId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShopId([oculto])")
    }
}

impl ShopId {
    pub fn new(value: impl Into<String>) -> Result<Self, ShopifyError> {
        checked_id(value.into(), 128).map(Self)
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct OrderRef(String);

impl fmt::Debug for OrderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OrderRef([oculta])")
    }
}

impl OrderRef {
    pub fn new(value: impl Into<String>) -> Result<Self, ShopifyError> {
        checked_id(value.into(), 256).map(Self)
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ProductRef(String);

impl fmt::Debug for ProductRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProductRef([oculta])")
    }
}

impl ProductRef {
    pub fn new(value: impl Into<String>) -> Result<Self, ShopifyError> {
        checked_id(value.into(), 256).map(Self)
    }
}

/// Código de moneda ISO 4217: tres letras mayúsculas ASCII.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Currency(String);

impl Currency {
    pub fn new(code: impl Into<String>) -> Result<Self, ShopifyError> {
        let code = code.into();
        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(ShopifyError::InvalidCurrency);
        }
        Ok(Self(code))
    }

    pub fn code(&self) -> &str {
        &self.0
    }
}

/// Importe en unidades menores (p. ej. céntimos) con moneda explícita. Sin coma flotante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Money {
    minor_units: i64,
    currency: Currency,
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
    pub fn shop_only() -> Self {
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
    ReadShop,
    ReadOrders,
    ReadProducts,
}

/// Prueba opaca de autorización. Solo la emite [`ShopifyAuthorizer::authorize`]; el
/// consumidor no puede construirla, clonarla ni alterarla. Lo que autoriza (tienda,
/// selección y permiso) vive en el registro de la instancia que la emitió.
pub struct ShopifyGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for ShopifyGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShopifyGrant([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Shop {
    pub name: String,
    pub currency: Currency,
}

impl fmt::Debug for Shop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shop")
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
}

impl fmt::Debug for Buyer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Buyer([oculto])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FinancialStatus {
    Pending,
    Authorized,
    Paid,
    PartiallyRefunded,
    Refunded,
    Voided,
}

#[derive(Clone, Eq, PartialEq)]
pub struct LineItem {
    pub product: ProductRef,
    pub quantity: u32,
    pub unit_price: Money,
}

impl fmt::Debug for LineItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LineItem([oculto])")
    }
}

/// Pedido. Su `Debug` redacta el contenido comercial y los datos del comprador.
#[derive(Clone, Eq, PartialEq)]
pub struct Order {
    pub reference: OrderRef,
    pub name: String,
    pub financial_status: FinancialStatus,
    pub line_items: Vec<LineItem>,
    pub total: Money,
    pub buyer: Buyer,
}

impl fmt::Debug for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Order([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Product {
    pub reference: ProductRef,
    pub title: String,
    pub price: Money,
    pub inventory_quantity: i64,
}

impl fmt::Debug for Product {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Product([oculto])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShopifyError {
    InvalidId,
    InvalidCurrency,
    /// Al sembrar: el importe no está en la moneda de la tienda.
    CurrencyMismatch,
    /// La tienda no está sembrada en el doble.
    UnknownShop,
    PermissionDenied,
    /// Se pidió leer pedidos o productos con una selección vacía.
    EmptySelection,
    NotSelected,
    NotFound,
    InvalidGrant,
}

/// Lo que autoriza una concesión emitida.
struct GrantScope {
    shop: ShopId,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe)
/// y sus clientes (que solo validan).
struct Registry {
    instance: u64,
    #[allow(dead_code)]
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
        grant: &ShopifyGrant,
        shop: &ShopId,
        permission: Permission,
    ) -> Result<Selection, ShopifyError> {
        if grant.instance != self.instance {
            return Err(ShopifyError::InvalidGrant);
        }
        let grants = self.grants();
        let scope = grants.get(&grant.nonce).ok_or(ShopifyError::InvalidGrant)?;
        if scope.shop != *shop || scope.permission != permission {
            return Err(ShopifyError::InvalidGrant);
        }
        Ok(scope.selection.clone())
    }
}

/// Autoriza lecturas con selección explícita y emite concesiones registradas.
#[allow(dead_code)]
pub(crate) struct ShopifyAuthorizer {
    permissions: BTreeMap<ShopId, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for ShopifyAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShopifyAuthorizer([oculto])")
    }
}

#[allow(dead_code)]
impl ShopifyAuthorizer {
    pub(crate) fn new(shops: impl IntoIterator<Item = (ShopId, Vec<Permission>)>) -> Self {
        Self {
            permissions: shops
                .into_iter()
                .map(|(shop, permissions)| (shop, permissions.into_iter().collect()))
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
        shop: &ShopId,
        selection: Selection,
        permission: Permission,
    ) -> Result<ShopifyGrant, ShopifyError> {
        if !self
            .permissions
            .get(shop)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(ShopifyError::PermissionDenied);
        }
        let empty = match permission {
            Permission::ReadShop => false,
            Permission::ReadOrders => selection.orders.is_empty(),
            Permission::ReadProducts => selection.products.is_empty(),
        };
        if empty {
            return Err(ShopifyError::EmptySelection);
        }
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        self.registry.grants().insert(
            nonce,
            GrantScope {
                shop: shop.clone(),
                selection,
                permission,
            },
        );
        Ok(ShopifyGrant {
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
    pub(crate) fn client(&self, memory: MemoryShopify) -> ShopifyClient {
        ShopifyClient {
            registry: Arc::clone(&self.registry),
            source: Mutex::new(memory),
        }
    }
}

/// Cliente que recibe el consumidor: solo lectura. Exige y valida la concesión en cada
/// operación antes de tocar el origen de datos.
pub struct ShopifyClient {
    registry: Arc<Registry>,
    source: Mutex<MemoryShopify>,
}

impl fmt::Debug for ShopifyClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ShopifyClient([oculto])")
    }
}

impl ShopifyClient {
    fn source(&self) -> MutexGuard<'_, MemoryShopify> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Datos generales de la tienda.
    pub fn shop(&self, grant: &ShopifyGrant, shop: &ShopId) -> Result<Shop, ShopifyError> {
        self.registry.validate(grant, shop, Permission::ReadShop)?;
        self.source().fetch_shop(shop)
    }

    /// Pedidos de la selección que existen en la tienda.
    pub fn orders(&self, grant: &ShopifyGrant, shop: &ShopId) -> Result<Vec<Order>, ShopifyError> {
        let selection = self
            .registry
            .validate(grant, shop, Permission::ReadOrders)?;
        self.source().fetch_orders(shop, selection.orders.iter())
    }

    /// Un pedido seleccionado.
    pub fn order(
        &self,
        grant: &ShopifyGrant,
        shop: &ShopId,
        order: &OrderRef,
    ) -> Result<Order, ShopifyError> {
        let selection = self
            .registry
            .validate(grant, shop, Permission::ReadOrders)?;
        if !selection.orders.contains(order) {
            return Err(ShopifyError::NotSelected);
        }
        self.source()
            .fetch_orders(shop, std::iter::once(order))?
            .pop()
            .ok_or(ShopifyError::NotFound)
    }

    /// Productos de la selección que existen en la tienda.
    pub fn products(
        &self,
        grant: &ShopifyGrant,
        shop: &ShopId,
    ) -> Result<Vec<Product>, ShopifyError> {
        let selection = self
            .registry
            .validate(grant, shop, Permission::ReadProducts)?;
        self.source()
            .fetch_products(shop, selection.products.iter())
    }

    /// Un producto seleccionado.
    pub fn product(
        &self,
        grant: &ShopifyGrant,
        shop: &ShopId,
        product: &ProductRef,
    ) -> Result<Product, ShopifyError> {
        let selection = self
            .registry
            .validate(grant, shop, Permission::ReadProducts)?;
        if !selection.products.contains(product) {
            return Err(ShopifyError::NotSelected);
        }
        self.source()
            .fetch_products(shop, std::iter::once(product))?
            .pop()
            .ok_or(ShopifyError::NotFound)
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
/// siembra; se lee únicamente a través de [`ShopifyClient`].
#[derive(Default)]
pub struct MemoryShopify {
    shops: BTreeMap<ShopId, Shop>,
    orders: BTreeMap<(ShopId, OrderRef), Order>,
    products: BTreeMap<(ShopId, ProductRef), Product>,
    effects: EffectCounter,
}

impl fmt::Debug for MemoryShopify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryShopify([oculto])")
    }
}

impl MemoryShopify {
    pub fn insert_shop(&mut self, shop: ShopId, data: Shop) {
        self.shops.insert(shop, data);
    }

    /// Siembra un pedido. Total y líneas deben ir en la moneda de la tienda.
    pub fn insert_order(&mut self, shop: ShopId, order: Order) -> Result<(), ShopifyError> {
        let currency = self.shop_currency(&shop)?;
        if order.total.currency != *currency
            || order
                .line_items
                .iter()
                .any(|item| item.unit_price.currency != *currency)
        {
            return Err(ShopifyError::CurrencyMismatch);
        }
        self.orders.insert((shop, order.reference.clone()), order);
        Ok(())
    }

    /// Siembra un producto. El precio debe ir en la moneda de la tienda.
    pub fn insert_product(&mut self, shop: ShopId, product: Product) -> Result<(), ShopifyError> {
        if product.price.currency != *self.shop_currency(&shop)? {
            return Err(ShopifyError::CurrencyMismatch);
        }
        self.products
            .insert((shop, product.reference.clone()), product);
        Ok(())
    }

    pub fn effect_counter(&self) -> EffectCounter {
        self.effects.clone()
    }

    fn shop_currency(&self, shop: &ShopId) -> Result<&Currency, ShopifyError> {
        self.shops
            .get(shop)
            .map(|s| &s.currency)
            .ok_or(ShopifyError::UnknownShop)
    }

    fn lookup(&self, shop: &ShopId) -> Result<(), ShopifyError> {
        self.effects.0.fetch_add(1, Ordering::SeqCst);
        self.shop_currency(shop).map(|_| ())
    }

    fn fetch_shop(&self, shop: &ShopId) -> Result<Shop, ShopifyError> {
        self.lookup(shop)?;
        self.shops
            .get(shop)
            .cloned()
            .ok_or(ShopifyError::UnknownShop)
    }

    fn fetch_orders<'a>(
        &self,
        shop: &ShopId,
        selected: impl Iterator<Item = &'a OrderRef>,
    ) -> Result<Vec<Order>, ShopifyError> {
        self.lookup(shop)?;
        Ok(selected
            .filter_map(|order| self.orders.get(&(shop.clone(), order.clone())).cloned())
            .collect())
    }

    fn fetch_products<'a>(
        &self,
        shop: &ShopId,
        selected: impl Iterator<Item = &'a ProductRef>,
    ) -> Result<Vec<Product>, ShopifyError> {
        self.lookup(shop)?;
        Ok(selected
            .filter_map(|product| self.products.get(&(shop.clone(), product.clone())).cloned())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorizer_limits_reads_and_debug_redacts_buyer_and_campaign_data() {
        let shop = ShopId::new("tienda-secreta").unwrap();
        let order_ref = OrderRef::new("pedido-secreto").unwrap();
        let product_ref = ProductRef::new("producto-secreto").unwrap();
        let currency = Currency::new("EUR").unwrap();
        let mut memory = MemoryShopify::default();
        memory.insert_shop(
            shop.clone(),
            Shop {
                name: "Tienda ficticia".into(),
                currency: currency.clone(),
            },
        );
        memory
            .insert_order(
                shop.clone(),
                Order {
                    reference: order_ref.clone(),
                    name: "#1001".into(),
                    financial_status: FinancialStatus::Paid,
                    line_items: vec![LineItem {
                        product: product_ref.clone(),
                        quantity: 1,
                        unit_price: Money::new(2500, currency.clone()),
                    }],
                    total: Money::new(2500, currency),
                    buyer: Buyer {
                        name: "Comprador Secreto".into(),
                        email: "persona@example.invalid".into(),
                    },
                },
            )
            .unwrap();
        let auth = ShopifyAuthorizer::new([(shop.clone(), vec![Permission::ReadOrders])]);
        let client = auth.client(memory);
        let grant = auth
            .authorize(
                &shop,
                Selection::orders([order_ref]),
                Permission::ReadOrders,
            )
            .unwrap();
        let order = client.orders(&grant, &shop).unwrap().remove(0);
        let rendered = format!("{order:?} {shop:?} {grant:?} {auth:?} {client:?}");
        for secret in [
            "persona@example.invalid",
            "Comprador Secreto",
            "tienda-secreta",
            "pedido-secreto",
            "producto-secreto",
        ] {
            assert!(!rendered.contains(secret), "Debug filtró {secret}");
        }
        assert!(
            !rendered.contains("2500"),
            "Debug filtró el importe del pedido"
        );
        assert_eq!(auth.issued(), 1);
    }

    #[test]
    fn rejected_authorization_does_not_issue_a_grant_or_read() {
        let shop = ShopId::new("tienda").unwrap();
        let auth = ShopifyAuthorizer::new([(shop.clone(), vec![Permission::ReadOrders])]);
        let memory = MemoryShopify::default();
        let effects = memory.effect_counter();
        let client = auth.client(memory);
        assert_eq!(
            auth.authorize(&shop, Selection::shop_only(), Permission::ReadOrders)
                .unwrap_err(),
            ShopifyError::EmptySelection
        );
        assert_eq!(auth.issued(), 0);
        assert_eq!(effects.lookups(), 0);
        assert_eq!(
            client.orders(
                &ShopifyGrant {
                    instance: auth.registry.instance,
                    nonce: 42
                },
                &shop
            ),
            Err(ShopifyError::InvalidGrant)
        );
        assert_eq!(effects.lookups(), 0);
    }

    #[test]
    fn product_read_without_product_permission_does_not_reach_the_source() {
        let shop = ShopId::new("tienda-centinela").unwrap();
        let product = ProductRef::new("producto-centinela").unwrap();
        let mut memory = MemoryShopify::default();
        memory.insert_shop(
            shop.clone(),
            Shop {
                name: "Nombre privado de tienda centinela".into(),
                currency: Currency::new("EUR").unwrap(),
            },
        );
        memory
            .insert_product(
                shop.clone(),
                Product {
                    reference: product.clone(),
                    title: "Producto de prueba".into(),
                    price: Money::new(1200, Currency::new("EUR").unwrap()),
                    inventory_quantity: 3,
                },
            )
            .unwrap();
        let effects = memory.effect_counter();
        let auth = ShopifyAuthorizer::new([(shop.clone(), vec![Permission::ReadOrders])]);
        let client = auth.client(memory);
        let grant = auth
            .authorize(
                &shop,
                Selection::orders([OrderRef::new("pedido-centinela").unwrap()]),
                Permission::ReadOrders,
            )
            .unwrap();

        assert_eq!(
            client.product(&grant, &shop, &product),
            Err(ShopifyError::InvalidGrant)
        );
        assert_eq!(effects.lookups(), 0);
        assert_eq!(auth.issued(), 1);

        let rendered = format!(
            "{:?}",
            Shop {
                name: "Nombre privado de tienda centinela".into(),
                currency: Currency::new("EUR").unwrap(),
            }
        );
        assert!(!rendered.contains("Nombre privado de tienda centinela"));
    }
}
