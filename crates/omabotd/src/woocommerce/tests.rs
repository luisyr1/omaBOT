//! Pruebas internas del contrato de WooCommerce. Usan el autorizador y el cliente, que son
//! `pub(crate)`: un consumidor externo no puede llegar a ellos. Que el doble no tenga
//! lecturas directas, que no se puedan fabricar concesiones ni clientes y que no existan
//! operaciones de escritura lo comprueban los doctests `compile_fail` del módulo.

use super::*;

const BUYER_EMAIL: &str = "comprador@example.invalid";
const BUYER_NAME: &str = "Comprador Ficticio";
const BUYER_PHONE: &str = "600000000";

fn store(name: &str) -> StoreId {
    StoreId::new(name).unwrap()
}

fn order_ref(name: &str) -> OrderRef {
    OrderRef::new(name).unwrap()
}

fn product_ref(name: &str) -> ProductRef {
    ProductRef::new(name).unwrap()
}

fn currency(code: &str) -> Currency {
    Currency::new(code).unwrap()
}

fn eur() -> Currency {
    currency("EUR")
}

fn order_in(reference: &str, product: &str, quantity: u32, unit: i64, cur: &Currency) -> Order {
    Order {
        reference: order_ref(reference),
        number: "1001".into(),
        status: OrderStatus::Processing,
        line_items: vec![LineItem {
            product: product_ref(product),
            quantity,
            unit_price: Money::new(unit, cur.clone()),
        }],
        total: Money::new(unit * i64::from(quantity), cur.clone()),
        buyer: Buyer {
            name: BUYER_NAME.into(),
            email: BUYER_EMAIL.into(),
            phone: BUYER_PHONE.into(),
        },
    }
}

fn order(reference: &str, product: &str, quantity: u32, unit: i64) -> Order {
    order_in(reference, product, quantity, unit, &eur())
}

fn product_in(reference: &str, price: i64, stock: Option<i64>, cur: &Currency) -> Product {
    Product {
        reference: product_ref(reference),
        name: format!("Producto {reference}"),
        price: Money::new(price, cur.clone()),
        stock_quantity: stock,
    }
}

fn product(reference: &str, price: i64, stock: Option<i64>) -> Product {
    product_in(reference, price, stock, &eur())
}

fn seed_store(memory: &mut MemoryWooCommerce, store_id: &StoreId) {
    memory.insert_store(
        store_id.clone(),
        Store {
            name: "Tienda ficticia".into(),
            currency: eur(),
        },
    );
    memory
        .insert_order(store_id.clone(), order("pedido-a", "producto-a", 2, 1250))
        .unwrap();
    memory
        .insert_order(store_id.clone(), order("pedido-b", "producto-b", 1, 990))
        .unwrap();
    memory
        .insert_product(store_id.clone(), product("producto-a", 1250, Some(7)))
        .unwrap();
    memory
        .insert_product(store_id.clone(), product("producto-b", 990, None))
        .unwrap();
}

fn seeded(store_id: &StoreId) -> MemoryWooCommerce {
    let mut memory = MemoryWooCommerce::default();
    seed_store(&mut memory, store_id);
    memory
}

fn all_read() -> Vec<Permission> {
    vec![
        Permission::ReadStore,
        Permission::ReadOrders,
        Permission::ReadProducts,
    ]
}

#[test]
fn reads_are_limited_to_the_selection_with_explicit_currency() {
    let store_id = store("tienda-a");
    let auth = WooCommerceAuthorizer::new([(store_id.clone(), all_read())]);
    let client = auth.client(seeded(&store_id));

    let store_grant = auth
        .authorize(&store_id, Selection::store_only(), Permission::ReadStore)
        .unwrap();
    let data = client.store(&store_grant, &store_id).unwrap();
    assert_eq!(data.currency.code(), "EUR");

    let orders_grant = auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders,
        )
        .unwrap();
    let orders = client.orders(&orders_grant, &store_id).unwrap();
    assert_eq!(orders.len(), 1, "solo el pedido seleccionado");
    assert_eq!(orders[0].reference, order_ref("pedido-a"));
    assert_eq!(orders[0].status, OrderStatus::Processing);
    assert_eq!(orders[0].total.minor_units(), 2500);
    assert_eq!(orders[0].total.currency(), &eur());
    assert_eq!(orders[0].line_items[0].unit_price.minor_units(), 1250);
    assert_eq!(
        client.order(&orders_grant, &store_id, &order_ref("pedido-b")),
        Err(WooCommerceError::NotSelected)
    );

    let products_grant = auth
        .authorize(
            &store_id,
            Selection::products([product_ref("producto-b"), product_ref("inexistente")]),
            Permission::ReadProducts,
        )
        .unwrap();
    let products = client.products(&products_grant, &store_id).unwrap();
    assert_eq!(products.len(), 1, "lo seleccionado que existe");
    assert_eq!(products[0].price.minor_units(), 990);
    assert_eq!(products[0].stock_quantity, None, "stock sin gestionar");
    assert_eq!(
        client.product(&products_grant, &store_id, &product_ref("inexistente")),
        Err(WooCommerceError::NotFound)
    );
    assert_eq!(
        client.product(&products_grant, &store_id, &product_ref("producto-a")),
        Err(WooCommerceError::NotSelected)
    );
}

#[test]
fn grants_are_bound_to_instance_store_and_permission() {
    let store_id = store("tienda-a");
    let other_store = store("tienda-b");
    let auth = WooCommerceAuthorizer::new([
        (store_id.clone(), all_read()),
        (other_store.clone(), all_read()),
    ]);
    let memory = seeded(&store_id);
    let effects = memory.effect_counter();
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders,
        )
        .unwrap();

    // Otra tienda, otro permiso u otra instancia: rechazo antes de llegar al doble.
    assert_eq!(
        client.orders(&grant, &other_store),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(
        client.products(&grant, &store_id),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(
        client.store(&grant, &store_id),
        Err(WooCommerceError::InvalidGrant)
    );
    let other_auth = WooCommerceAuthorizer::new([(store_id.clone(), all_read())]);
    let other_client = other_auth.client(seeded(&store_id));
    assert_eq!(
        other_client.orders(&grant, &store_id),
        Err(WooCommerceError::InvalidGrant)
    );
    let foreign = other_auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders,
        )
        .unwrap();
    assert_eq!(
        client.orders(&foreign, &store_id),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(effects.lookups(), 0, "los rechazos no consultan el doble");

    assert_eq!(client.orders(&grant, &store_id).unwrap().len(), 1);
    assert_eq!(effects.lookups(), 1);
}

/// Dos tiendas con las mismas referencias no comparten nada: cada una ve sus propios
/// pedidos, productos, moneda y comprador, y la concesión de una no abre la otra.
#[test]
fn two_stores_with_the_same_references_share_nothing() {
    let store_a = store("tienda-a");
    let store_b = store("tienda-b");
    let usd = currency("USD");
    let mut memory = seeded(&store_a);
    memory.insert_store(
        store_b.clone(),
        Store {
            name: "Otra tienda ficticia".into(),
            currency: usd.clone(),
        },
    );
    let mut order_b = order_in("pedido-a", "producto-a", 3, 400, &usd);
    order_b.buyer = Buyer {
        name: "Otra Persona".into(),
        email: "otra@example.invalid".into(),
        phone: "611111111".into(),
    };
    memory.insert_order(store_b.clone(), order_b).unwrap();
    memory
        .insert_product(
            store_b.clone(),
            product_in("producto-a", 400, Some(1), &usd),
        )
        .unwrap();
    // La siembra de B no pisa los datos de A ni acepta su moneda.
    assert_eq!(
        memory.insert_order(store_b.clone(), order("pedido-c", "producto-a", 1, 1)),
        Err(WooCommerceError::CurrencyMismatch)
    );

    // Un solo autorizador con permiso de lectura de pedidos solo en A.
    let auth = WooCommerceAuthorizer::new([
        (store_a.clone(), all_read()),
        (store_b.clone(), vec![Permission::ReadProducts]),
    ]);
    let effects = memory.effect_counter();
    let client = auth.client(memory);

    let selection = || Selection::orders([order_ref("pedido-a")]);
    let grant_a = auth
        .authorize(&store_a, selection(), Permission::ReadOrders)
        .unwrap();
    assert_eq!(
        auth.authorize(&store_b, selection(), Permission::ReadOrders)
            .err(),
        Some(WooCommerceError::PermissionDenied),
        "los permisos de A no valen para B"
    );
    // La concesión de A, con la misma referencia, no abre B.
    assert_eq!(
        client.order(&grant_a, &store_b, &order_ref("pedido-a")),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(effects.lookups(), 0);

    let in_a = client
        .order(&grant_a, &store_a, &order_ref("pedido-a"))
        .unwrap();
    assert_eq!(in_a.total, Money::new(2500, eur()));
    assert_eq!(in_a.buyer.email, BUYER_EMAIL);

    // Mismas referencias de producto, datos distintos en cada tienda.
    let products = Selection::products([product_ref("producto-a")]);
    let products_a = auth
        .authorize(&store_a, products.clone(), Permission::ReadProducts)
        .unwrap();
    let products_b = auth
        .authorize(&store_b, products, Permission::ReadProducts)
        .unwrap();
    let pa = client
        .product(&products_a, &store_a, &product_ref("producto-a"))
        .unwrap();
    let pb = client
        .product(&products_b, &store_b, &product_ref("producto-a"))
        .unwrap();
    assert_eq!(pa.price, Money::new(1250, eur()));
    assert_eq!(pa.stock_quantity, Some(7));
    assert_eq!(pb.price, Money::new(400, usd.clone()));
    assert_eq!(pb.stock_quantity, Some(1));
    assert_eq!(
        client.products(&products_a, &store_b),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(
        client.products(&products_b, &store_a),
        Err(WooCommerceError::InvalidGrant)
    );

    // Con autorizadores separados por tienda, tampoco se cruzan las concesiones.
    let auth_b = WooCommerceAuthorizer::new([(store_b.clone(), all_read())]);
    let client_b = auth_b.client(seeded(&store_a));
    assert_eq!(
        client_b.order(&grant_a, &store_a, &order_ref("pedido-a")),
        Err(WooCommerceError::InvalidGrant)
    );
    assert_eq!(auth_b.issued(), 0);
    assert_eq!(auth.issued(), 3);
}

#[test]
fn rejected_authorizations_leave_no_trace() {
    let store_id = store("tienda-a");
    let auth = WooCommerceAuthorizer::new([(store_id.clone(), vec![Permission::ReadOrders])]);
    assert_eq!(
        auth.authorize(
            &store_id,
            Selection::products([product_ref("producto-a")]),
            Permission::ReadProducts
        )
        .err(),
        Some(WooCommerceError::PermissionDenied)
    );
    assert_eq!(
        auth.authorize(
            &store("tienda-ajena"),
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders
        )
        .err(),
        Some(WooCommerceError::PermissionDenied)
    );
    assert_eq!(
        auth.authorize(&store_id, Selection::store_only(), Permission::ReadOrders)
            .err(),
        Some(WooCommerceError::EmptySelection),
        "leer pedidos exige seleccionarlos"
    );
    assert_eq!(auth.issued(), 0);
    auth.authorize(
        &store_id,
        Selection::orders([order_ref("pedido-a")]),
        Permission::ReadOrders,
    )
    .unwrap();
    assert_eq!(auth.issued(), 1);
}

#[test]
fn missing_permission_is_rejected_before_lookup_and_debug_hides_amounts() {
    let store_id = store("tienda-secreta");
    let memory = seeded(&store_id);
    let effects = memory.effect_counter();
    let auth = WooCommerceAuthorizer::new([(store_id.clone(), vec![Permission::ReadStore])]);
    let client = auth.client(memory);
    let unauthorized = auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders,
        )
        .err()
        .unwrap();
    assert_eq!(unauthorized, WooCommerceError::PermissionDenied);
    // Sin concesión no hay consulta al doble ni falso éxito.
    assert_eq!(effects.lookups(), 0);
    assert_eq!(auth.issued(), 0);

    let grant = auth
        .authorize(&store_id, Selection::store_only(), Permission::ReadStore)
        .unwrap();
    let store_data = client.store(&grant, &store_id).unwrap();
    let debug = format!("{store_data:?} {store_id:?} {auth:?} {client:?}");
    assert!(debug.contains("EUR"));
    assert!(!debug.contains("Tienda ficticia"));
    assert!(!debug.contains("tienda-secreta"));
}

#[test]
fn seeding_rejects_amounts_in_another_currency() {
    let store_id = store("tienda-a");
    let mut memory = seeded(&store_id);
    let usd = currency("USD");
    let mut wrong_total = order("pedido-c", "producto-a", 1, 100);
    wrong_total.total = Money::new(100, usd.clone());
    assert_eq!(
        memory.insert_order(store_id.clone(), wrong_total),
        Err(WooCommerceError::CurrencyMismatch)
    );
    let mut wrong_line = order("pedido-d", "producto-a", 1, 100);
    wrong_line.line_items[0].unit_price = Money::new(100, usd.clone());
    assert_eq!(
        memory.insert_order(store_id.clone(), wrong_line),
        Err(WooCommerceError::CurrencyMismatch)
    );
    assert_eq!(
        memory.insert_product(store_id.clone(), product_in("producto-c", 100, None, &usd)),
        Err(WooCommerceError::CurrencyMismatch)
    );
    assert_eq!(
        memory.insert_product(store("sin-sembrar"), product("producto-c", 100, None)),
        Err(WooCommerceError::UnknownStore)
    );
    for bad in ["eur", "EURO", "", "E1R"] {
        assert_eq!(Currency::new(bad), Err(WooCommerceError::InvalidCurrency));
    }
    for bad in ["", "   "] {
        assert_eq!(StoreId::new(bad).err(), Some(WooCommerceError::InvalidId));
    }
    // Lo rechazado no quedó sembrado.
    let auth = WooCommerceAuthorizer::new([(store_id.clone(), all_read())]);
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-c"), order_ref("pedido-d")]),
            Permission::ReadOrders,
        )
        .unwrap();
    assert!(client.orders(&grant, &store_id).unwrap().is_empty());
}

/// Regresión de `Debug`: ni referencias, comprador, contenido del pedido, importes ni
/// nombres de tienda o producto aparecen al formatear los tipos del contrato.
#[test]
fn debug_hides_references_buyer_and_content() {
    let store_id = store("tienda-secreta");
    let auth = WooCommerceAuthorizer::new([(store_id.clone(), all_read())]);
    let client = auth.client(seeded(&store_id));
    let grant = auth
        .authorize(
            &store_id,
            Selection::orders([order_ref("pedido-a")]),
            Permission::ReadOrders,
        )
        .unwrap();
    let order = client
        .order(&grant, &store_id, &order_ref("pedido-a"))
        .unwrap();
    let product_grant = auth
        .authorize(
            &store_id,
            Selection::products([product_ref("producto-a")]),
            Permission::ReadProducts,
        )
        .unwrap();
    let item = client
        .product(&product_grant, &store_id, &product_ref("producto-a"))
        .unwrap();
    let store_grant = auth
        .authorize(&store_id, Selection::store_only(), Permission::ReadStore)
        .unwrap();
    let store_data = client.store(&store_grant, &store_id).unwrap();
    let selection = Selection::orders([order_ref("pedido-a")]);
    let rendered = format!(
        "{order:?} {item:?} {store_data:?} {grant:?} {store_id:?} {auth:?} {client:?} {selection:?}"
    );
    for secret in [
        BUYER_EMAIL,
        BUYER_NAME,
        BUYER_PHONE,
        "tienda-secreta",
        "pedido-a",
        "producto-a",
        "1001",
        "Tienda ficticia",
        "Producto producto-a",
    ] {
        assert!(!rendered.contains(secret), "Debug filtra {secret}");
    }
    assert!(
        !rendered.contains("2500"),
        "Debug filtró el total del pedido"
    );
    assert!(
        !rendered.contains("1250"),
        "Debug filtró el precio unitario"
    );
    assert!(
        !rendered.contains("990"),
        "Debug filtró el precio del producto"
    );
}
