//! Regresiones del contrato local de HubSpot desde fuera del crate: solo la API
//! pública, como la usaría un consumidor. Desde aquí no se puede emitir ninguna
//! concesión (lo comprueban los doctests `compile_fail` del módulo), así que solo se
//! prueba lo que un consumidor puede hacer sin ella.

use omabot_proto::hubspot::{Company, Deal, InMemoryHubspot};

const PROVIDER_IDS: [&str; 3] = ["portal-secreto-41", "empresa-priv-7", "deal-priv-9"];

fn fixture() -> InMemoryHubspot {
    InMemoryHubspot::new(
        [Company {
            account_id: "portal-secreto-41".into(),
            id: "empresa-priv-7".into(),
            name: "Empresa Uno".into(),
            domain: None,
        }],
        [Deal {
            account_id: "portal-secreto-41".into(),
            id: "deal-priv-9".into(),
            name: "Oportunidad".into(),
            stage: "qualified".into(),
            amount_cents: None,
            company_id: Some("empresa-priv-7".into()),
        }],
    )
}

#[test]
fn seeded_double_starts_without_grants_or_references() {
    let hs = fixture();
    assert_eq!(hs.issued_references(), 0);
}

#[test]
fn double_diagnostics_do_not_expose_provider_identifiers() {
    let dump = format!("{:?}", fixture());
    for id in PROVIDER_IDS {
        assert!(!dump.contains(id), "{id} aparece en {dump}");
    }
}
