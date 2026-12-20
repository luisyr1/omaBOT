//! Regresiones del contrato local de Zoho CRM (#954). Viven dentro del crate porque
//! hacen de lado de confianza: crean el autorizador, fijan sus permisos y entregan al
//! «consumidor» solo el lector y las concesiones. Que desde fuera del crate no se pueda
//! crear ni configurar el autorizador, pedir concesiones, fabricar concesiones, lectores
//! o referencias, ni leer el doble directamente lo comprueban los doctests
//! `compile_fail` del módulo.

use super::{
    ContactRef, ContactSeed, DealRef, DealSeed, MemoryZohoCrm, Permission, Selection,
    ZohoAccountId, ZohoCrmAuthorizer, ZohoCrmError,
};

fn account(name: &str) -> ZohoAccountId {
    ZohoAccountId::new(name).unwrap()
}

fn contact_seed(provider_id: &str, full_name: &str) -> ContactSeed {
    ContactSeed {
        provider_id: provider_id.into(),
        full_name: full_name.into(),
        email: Some("persona-ejemplo@ficticio.test".into()),
    }
}

fn deal_seed(provider_id: &str, amount: u64) -> DealSeed {
    DealSeed {
        provider_id: provider_id.into(),
        title: "Oportunidad sintética".into(),
        amount,
        stage: "cumplimiento de expectativas".into(),
    }
}

/// Referencias que devuelve el doble al sembrar. Cada cuenta tiene datos
/// distintos, para que una fuga entre cuentas se note en el contenido.
struct Seeded {
    memory: MemoryZohoCrm,
    contact_a: ContactRef,
    contact_b: ContactRef,
    deal_a: DealRef,
    deal_b: DealRef,
}

fn seeded(account_a: &ZohoAccountId, account_b: &ZohoAccountId) -> Seeded {
    let mut memory = MemoryZohoCrm::default();
    let contact_a = memory
        .insert_contact(account_a.clone(), contact_seed("contacto-a", "Contacto A"))
        .unwrap();
    memory
        .insert_contact(
            account_a.clone(),
            contact_seed("id-proveedor-sintetico", "Otro A"),
        )
        .unwrap();
    let contact_b = memory
        .insert_contact(account_b.clone(), contact_seed("contacto-b", "Contacto B"))
        .unwrap();
    let deal_a = memory
        .insert_deal(account_a.clone(), deal_seed("oportunidad-a", 100))
        .unwrap();
    let deal_b = memory
        .insert_deal(account_b.clone(), deal_seed("oportunidad-b", 200))
        .unwrap();
    Seeded {
        memory,
        contact_a,
        contact_b,
        deal_a,
        deal_b,
    }
}

#[test]
fn consumer_reads_only_with_registered_scoped_grant() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let Seeded {
        memory,
        contact_a: selected,
        contact_b: other,
        ..
    } = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ZohoCrmAuthorizer::new([(account_a.clone(), vec![Permission::ReadContacts])]);
    let reader = auth.reader(memory);
    let grant = auth
        .authorize(
            &account_a,
            Selection::new([selected.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();

    assert_eq!(
        reader
            .contact(&grant, &account_a, &selected)
            .unwrap()
            .unwrap()
            .full_name,
        "Contacto A"
    );
    assert_eq!(lookups.get(), 1);
    // El contacto existe en el doble, pero no está en la selección.
    assert_eq!(
        reader.contact(&grant, &account_a, &other),
        Err(ZohoCrmError::NotSelected)
    );
    // La misma selección en otra cuenta no la autoriza.
    assert_eq!(
        reader.contact(&grant, &account_b, &selected),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 1);
}

#[test]
fn authorizer_does_not_grant_accounts_or_permissions_outside_its_policy() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let Seeded {
        memory,
        contact_a,
        contact_b,
        deal_a,
        ..
    } = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    // Los permisos los fija el lado de confianza al crear el autorizador.
    let auth = ZohoCrmAuthorizer::new([(account_a.clone(), vec![Permission::ReadContacts])]);
    let reader = auth.reader(memory);

    // Una cuenta que no está en la política no obtiene concesión, aunque tenga datos.
    assert_eq!(
        auth.authorize(
            &account_b,
            Selection::new([contact_b.clone()], []),
            Permission::ReadContacts,
        )
        .err(),
        Some(ZohoCrmError::PermissionDenied)
    );
    // Ni un permiso que la cuenta no tiene.
    assert_eq!(
        auth.authorize(
            &account_a,
            Selection::new([contact_a], [deal_a]),
            Permission::ReadDeals,
        )
        .err(),
        Some(ZohoCrmError::PermissionDenied)
    );
    // Los rechazos no registran concesiones ni consultan el doble.
    assert!(
        auth.registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
    );
    assert_eq!(lookups.get(), 0);
    drop(reader);
}

#[test]
fn every_operation_revalidates_the_grant() {
    let account_id = account("cuenta-a");
    let account_b = account("cuenta-b");
    let Seeded {
        memory,
        contact_a: selected,
        ..
    } = seeded(&account_id, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ZohoCrmAuthorizer::new([(account_id.clone(), vec![Permission::ReadContacts])]);
    let reader = auth.reader(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    let foreign = ZohoCrmAuthorizer::new([(account_id.clone(), vec![Permission::ReadContacts])])
        .authorize(
            &account_id,
            Selection::new([selected.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();

    // Alternar concesiones válidas y ajenas: ninguna lectura previa deja paso a la siguiente.
    assert!(
        reader
            .contact(&grant, &account_id, &selected)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader.contact(&foreign, &account_id, &selected),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert!(
        reader
            .contact(&grant, &account_id, &selected)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader.contact(&foreign, &account_id, &selected),
        Err(ZohoCrmError::InvalidGrant)
    );
    // Solo las dos lecturas con la concesión propia llegan al doble.
    assert_eq!(lookups.get(), 2);
}

#[test]
fn grants_are_instance_scoped_and_cross_account_has_no_effect() {
    let account_id = account("cuenta-a");
    let Seeded {
        memory,
        contact_a: selected,
        ..
    } = seeded(&account_id, &account("cuenta-b"));
    let first = ZohoCrmAuthorizer::new([(account_id.clone(), vec![Permission::ReadContacts])]);
    let grant = first
        .authorize(
            &account_id,
            Selection::new([selected.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    // Otra instancia del autorizador no conoce la concesión de la primera.
    let second = ZohoCrmAuthorizer::new([(account_id.clone(), vec![Permission::ReadContacts])]);
    let lookups = memory.lookup_counter();
    let reader = second.reader(memory);

    assert_eq!(
        reader.contact(&grant, &account_id, &selected),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);
}

#[test]
fn insufficient_permissions_and_unauthorized_requests_have_no_effect() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let Seeded {
        memory,
        contact_a: contact,
        contact_b,
        deal_a: deal,
        deal_b,
    } = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();

    // Sin el permiso ReadDeals no se emite concesión alguna.
    let partial = ZohoCrmAuthorizer::new([(account_a.clone(), vec![Permission::ReadContacts])]);
    let contact_grant = partial
        .authorize(
            &account_a,
            Selection::new([contact.clone()], [deal.clone()]),
            Permission::ReadContacts,
        )
        .unwrap();
    assert_eq!(
        partial
            .authorize(
                &account_a,
                Selection::new([contact.clone()], [deal.clone()]),
                Permission::ReadDeals,
            )
            .err(),
        Some(ZohoCrmError::PermissionDenied)
    );
    // Una concesión de contactos no autoriza leer oportunidades.
    let reader = partial.reader(memory);
    assert_eq!(
        reader.deal(&contact_grant, &account_a, &deal),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);

    // Con ambos permisos ya se puede leer la oportunidad seleccionada.
    let full = ZohoCrmAuthorizer::new([
        (
            account_a.clone(),
            vec![Permission::ReadContacts, Permission::ReadDeals],
        ),
        (account_b.clone(), vec![Permission::ReadDeals]),
    ]);
    let deal_grant = full
        .authorize(
            &account_a,
            Selection::new([contact.clone()], [deal.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    // El doble se mueve al lector: se vuelve a sembrar y las referencias son nuevas.
    let second = seeded(&account_a, &account_b);
    assert_ne!(second.deal_a, deal);
    let lookups2 = second.memory.lookup_counter();
    let reader = full.reader(second.memory);
    // Una referencia de otro doble no resuelve aunque la concesión sea válida.
    assert_eq!(reader.deal(&deal_grant, &account_a, &deal), Ok(None));
    assert_eq!(lookups2.get(), 1);
    let deal_grant = full
        .authorize(
            &account_a,
            Selection::new([second.contact_a.clone()], [second.deal_a.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    assert_eq!(
        reader
            .deal(&deal_grant, &account_a, &second.deal_a)
            .unwrap()
            .unwrap()
            .amount,
        100
    );
    assert_eq!(lookups2.get(), 2);

    // Una concesión de una cuenta no lee los registros de otra.
    let grant_b = full
        .authorize(
            &account_b,
            Selection::new([contact_b.clone()], [deal_b.clone(), second.deal_b.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    assert_eq!(
        reader.deal(&grant_b, &account_a, &second.deal_a),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert_eq!(lookups2.get(), 2);
}

#[test]
fn same_provider_id_is_isolated_between_accounts_and_debug_hides_ids() {
    let account_a = account("cuenta-interna-a");
    let account_b = account("cuenta-interna-b");
    let mut memory = MemoryZohoCrm::default();
    // El mismo ID del proveedor en las dos cuentas, con datos distintos.
    let reference_a = memory
        .insert_contact(
            account_a.clone(),
            contact_seed("id-proveedor-sintetico", "Titular A"),
        )
        .unwrap();
    let reference_b = memory
        .insert_contact(
            account_b.clone(),
            contact_seed("id-proveedor-sintetico", "Titular B"),
        )
        .unwrap();
    let deal_a = memory
        .insert_deal(account_a.clone(), deal_seed("id-proveedor-sintetico", 100))
        .unwrap();
    let deal_b = memory
        .insert_deal(account_b.clone(), deal_seed("id-proveedor-sintetico", 200))
        .unwrap();
    // La referencia no sale del ID del proveedor: difiere entre cuentas.
    assert_ne!(reference_a, reference_b);
    assert_ne!(deal_a, deal_b);
    // Resembrar el mismo ID en la misma cuenta conserva la referencia.
    assert_eq!(
        memory
            .insert_contact(
                account_a.clone(),
                contact_seed("id-proveedor-sintetico", "Titular A"),
            )
            .unwrap(),
        reference_a
    );
    let memory_debug = format!("{memory:?}");
    let lookups = memory.lookup_counter();
    let auth = ZohoCrmAuthorizer::new([
        (
            account_a.clone(),
            vec![Permission::ReadContacts, Permission::ReadDeals],
        ),
        (
            account_b.clone(),
            vec![Permission::ReadContacts, Permission::ReadDeals],
        ),
    ]);
    let reader = auth.reader(memory);
    let grant_a = auth
        .authorize(
            &account_a,
            Selection::new([reference_a.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    let grant_b = auth
        .authorize(
            &account_b,
            Selection::new([reference_b.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();

    // Cada cuenta lee solo su propio registro.
    assert_eq!(
        reader
            .contact(&grant_a, &account_a, &reference_a)
            .unwrap()
            .unwrap()
            .full_name,
        "Titular A"
    );
    assert_eq!(
        reader
            .contact(&grant_b, &account_b, &reference_b)
            .unwrap()
            .unwrap()
            .full_name,
        "Titular B"
    );
    assert_eq!(lookups.get(), 2);
    // La referencia de una cuenta no está en la selección de la otra.
    assert_eq!(
        reader.contact(&grant_b, &account_b, &reference_a),
        Err(ZohoCrmError::NotSelected)
    );
    // Sustituir la cuenta con una concesión ajena tampoco lo permite.
    assert_eq!(
        reader.contact(&grant_b, &account_a, &reference_a),
        Err(ZohoCrmError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 2);

    // Aunque la cuenta b meta en su selección la referencia de a, no ve sus datos.
    let crossed = auth
        .authorize(
            &account_b,
            Selection::new([reference_a.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    assert_eq!(reader.contact(&crossed, &account_b, &reference_a), Ok(None));
    let crossed_deal = auth
        .authorize(
            &account_b,
            Selection::new([], [deal_a.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    assert_eq!(reader.deal(&crossed_deal, &account_b, &deal_a), Ok(None));
    let own_deal = auth
        .authorize(
            &account_b,
            Selection::new([], [deal_b.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    assert_eq!(
        reader
            .deal(&own_deal, &account_b, &deal_b)
            .unwrap()
            .unwrap()
            .amount,
        200
    );

    let seed_debug = format!("{:?}", contact_seed("id-proveedor-sintetico", "x"));
    let debug = format!(
        "{account_a:?}{reference_a:?}{deal_a:?}{grant_a:?}{auth:?}{reader:?}{memory_debug}{seed_debug}"
    );
    assert!(!debug.contains("id-proveedor-sintetico"));
    assert!(!debug.contains("cuenta-interna-a"));
    assert!(format!("{grant_a:?}").contains("oculto"));
}

#[test]
fn debug_of_read_records_hides_personal_and_business_fields() {
    let account_a = account("cuenta-a");
    let mut memory = MemoryZohoCrm::default();
    let contact_ref = memory
        .insert_contact(
            account_a.clone(),
            ContactSeed {
                provider_id: "centinela-id-contacto".into(),
                full_name: "CENTINELA-NOMBRE".into(),
                email: Some("centinela-correo@ficticio.test".into()),
            },
        )
        .unwrap();
    let deal_ref = memory
        .insert_deal(
            account_a.clone(),
            DealSeed {
                provider_id: "centinela-id-oportunidad".into(),
                title: "CENTINELA-TITULO".into(),
                amount: 987_654_321,
                stage: "CENTINELA-ETAPA".into(),
            },
        )
        .unwrap();
    let auth = ZohoCrmAuthorizer::new([(
        account_a.clone(),
        vec![Permission::ReadContacts, Permission::ReadDeals],
    )]);
    let reader = auth.reader(memory);
    let contact_grant = auth
        .authorize(
            &account_a,
            Selection::new([contact_ref.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    let deal_grant = auth
        .authorize(
            &account_a,
            Selection::new([], [deal_ref.clone()]),
            Permission::ReadDeals,
        )
        .unwrap();
    let contact = reader
        .contact(&contact_grant, &account_a, &contact_ref)
        .unwrap()
        .unwrap();
    let deal = reader
        .deal(&deal_grant, &account_a, &deal_ref)
        .unwrap()
        .unwrap();
    // Los datos siguen disponibles para quien los lee de forma explícita.
    assert_eq!(contact.full_name, "CENTINELA-NOMBRE");
    assert_eq!(deal.stage, "CENTINELA-ETAPA");

    let debug = format!("{contact:?} {contact:#?} {deal:?} {deal:#?}");
    for sentinel in [
        "CENTINELA-NOMBRE",
        "centinela-correo",
        "CENTINELA-TITULO",
        "CENTINELA-ETAPA",
        "987654321",
        "centinela-id",
    ] {
        assert!(!debug.contains(sentinel), "fuga de {sentinel} en {debug}");
    }
    assert!(debug.contains("Contact"));
    assert!(debug.contains("Deal"));
}
