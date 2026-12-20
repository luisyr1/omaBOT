//! Comprobaciones externas de los tipos públicos del contrato Shopify.

use omabotd::shopify::{
    Buyer, Currency, FinancialStatus, LineItem, Money, Order, OrderRef, Product, ProductRef, ShopId,
};

#[test]
fn references_and_buyer_debug_hide_sensitive_values() {
    let shop = ShopId::new("tienda-secreta").unwrap();
    let order = OrderRef::new("pedido-secreto").unwrap();
    let product = ProductRef::new("producto-secreto").unwrap();
    let buyer = Buyer {
        name: "Comprador Secreto".into(),
        email: "persona@example.invalid".into(),
    };
    let rendered = format!("{shop:?} {order:?} {product:?} {buyer:?}");
    for secret in [
        "tienda-secreta",
        "pedido-secreto",
        "producto-secreto",
        "Comprador Secreto",
        "persona@example.invalid",
    ] {
        assert!(!rendered.contains(secret), "Debug filtró {secret}");
    }
}

#[test]
fn order_line_and_product_debug_hide_commercial_values() {
    let currency = Currency::new("EUR").unwrap();
    let order_ref = OrderRef::new("pedido-centinela").unwrap();
    let product_ref = ProductRef::new("producto-centinela").unwrap();
    let line = LineItem {
        product: product_ref.clone(),
        quantity: 987,
        unit_price: Money::new(2317, currency.clone()),
    };
    let order = Order {
        reference: order_ref,
        name: "nombre-pedido-centinela".into(),
        financial_status: FinancialStatus::Paid,
        line_items: vec![line.clone()],
        total: Money::new(4634, currency.clone()),
        buyer: Buyer {
            name: "Nombre Oculto".into(),
            email: "oculto@example.invalid".into(),
        },
    };
    let product = Product {
        reference: product_ref,
        title: "titulo-producto-centinela".into(),
        price: Money::new(7913, currency),
        inventory_quantity: 654,
    };

    let rendered = format!("{order:?} {line:?} {product:?}");
    for secret in [
        "pedido-centinela",
        "producto-centinela",
        "nombre-pedido-centinela",
        "Paid",
        "987",
        "2317",
        "4634",
        "Nombre Oculto",
        "oculto@example.invalid",
        "titulo-producto-centinela",
        "7913",
        "654",
    ] {
        assert!(!rendered.contains(secret), "Debug filtró {secret}");
    }
}

#[test]
fn money_keeps_minor_units_and_explicit_currency() {
    let money = Money::new(1250, Currency::new("EUR").unwrap());
    assert_eq!(money.minor_units(), 1250);
    assert_eq!(money.currency().code(), "EUR");
}
