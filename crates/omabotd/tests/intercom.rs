//! Regresiones del contrato local de Intercom desde un consumidor externo: solo usan la
//! API pública. Que el doble no tenga lectura directa y que no se puedan fabricar
//! concesiones ni lectores lo comprueban los doctests `compile_fail` del módulo.

use omabotd::intercom::{
    AccountId, Conversation, ConversationRef, IntercomAuthorizer, IntercomError, MemoryIntercom,
    Message, MessageKind, Permission, Selection,
};

fn account(name: &str) -> AccountId {
    AccountId::new(name).unwrap()
}

fn reference(name: &str) -> ConversationRef {
    ConversationRef::new(name).unwrap()
}

fn conversation(id: &str) -> Conversation {
    Conversation {
        reference: reference(id),
        subject: "Consulta ficticia".into(),
        messages: vec![Message {
            author: "Cliente ficticio".into(),
            kind: MessageKind::Customer,
            body: "Mensaje sintético".into(),
            ordinal: 1,
        }],
    }
}

fn seeded(account_id: &AccountId, ids: &[&str]) -> MemoryIntercom {
    let mut memory = MemoryIntercom::default();
    for id in ids {
        memory.insert(account_id.clone(), conversation(id));
    }
    memory
}

#[test]
fn external_consumer_reads_only_with_registered_scoped_grant() {
    let account_id = account("cuenta-a");
    let selected = reference("conversacion-a");
    let other = reference("conversacion-b");
    let memory = seeded(&account_id, &["conversacion-a", "conversacion-b"]);
    let lookups = memory.lookup_counter();
    let auth = IntercomAuthorizer::new([(account_id.clone(), vec![Permission::Read])]);
    let reader = auth.reader(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::Read,
        )
        .unwrap();

    assert_eq!(
        reader
            .read(&grant, &account_id, &selected)
            .unwrap()
            .unwrap()
            .subject,
        "Consulta ficticia"
    );
    assert_eq!(lookups.get(), 1);
    // La conversación existe en el doble, pero no está en la selección.
    assert_eq!(
        reader.read(&grant, &account_id, &other),
        Err(IntercomError::ConversationNotSelected)
    );
    assert_eq!(
        reader.read(&grant, &account("cuenta-b"), &selected),
        Err(IntercomError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 1);
}

#[test]
fn every_read_revalidates_the_grant() {
    let account_id = account("cuenta-a");
    let selected = reference("conversacion-a");
    let memory = seeded(&account_id, &["conversacion-a"]);
    let lookups = memory.lookup_counter();
    let auth = IntercomAuthorizer::new([(account_id.clone(), vec![Permission::Read])]);
    let reader = auth.reader(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::Read,
        )
        .unwrap();
    let foreign = IntercomAuthorizer::new([(account_id.clone(), vec![Permission::Read])])
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::Read,
        )
        .unwrap();

    // Alternar concesiones válidas e inválidas: ninguna lectura previa deja paso a la siguiente.
    assert!(
        reader
            .read(&grant, &account_id, &selected)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader.read(&foreign, &account_id, &selected),
        Err(IntercomError::InvalidGrant)
    );
    assert!(
        reader
            .read(&grant, &account_id, &selected)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader.read(&foreign, &account_id, &selected),
        Err(IntercomError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 2);
}

#[test]
fn same_reference_is_isolated_between_accounts_and_debug_hides_ids() {
    let account_a = account("cuenta-interna-a");
    let account_b = account("cuenta-interna-b");
    let reference = reference("id-proveedor-sintetico");
    let memory = seeded(&account_a, &["id-proveedor-sintetico"]);
    let memory_debug = format!("{memory:?}");
    let auth = IntercomAuthorizer::new([
        (account_a.clone(), vec![Permission::Read]),
        (account_b.clone(), vec![Permission::Read]),
    ]);
    let reader = auth.reader(memory);
    let grant_a = auth
        .authorize(
            &account_a,
            Selection::new([reference.clone()]),
            Permission::Read,
        )
        .unwrap();
    let grant_b = auth
        .authorize(
            &account_b,
            Selection::new([reference.clone()]),
            Permission::Read,
        )
        .unwrap();

    assert!(
        reader
            .read(&grant_a, &account_a, &reference)
            .unwrap()
            .is_some()
    );
    assert_eq!(reader.read(&grant_b, &account_b, &reference).unwrap(), None);
    // Sustituir la cuenta con una concesión ajena no cruza el aislamiento.
    assert_eq!(
        reader.read(&grant_b, &account_a, &reference),
        Err(IntercomError::InvalidGrant)
    );

    let debug = format!("{account_a:?}{reference:?}{grant_a:?}{auth:?}{reader:?}{memory_debug}");
    assert!(!debug.contains("id-proveedor-sintetico"));
    assert!(!debug.contains("cuenta-interna-a"));
}

#[test]
fn grants_are_instance_bound() {
    let account = account("cuenta-a");
    let selected = reference("conversacion-a");
    let first = IntercomAuthorizer::new([(account.clone(), vec![Permission::Read])]);
    let grant = first
        .authorize(
            &account,
            Selection::new([selected.clone()]),
            Permission::Read,
        )
        .unwrap();
    let second = IntercomAuthorizer::new([(account.clone(), vec![Permission::Read])]);
    let memory = seeded(&account, &["conversacion-a"]);
    let lookups = memory.lookup_counter();
    let reader = second.reader(memory);

    assert_eq!(
        reader.read(&grant, &account, &selected),
        Err(IntercomError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);
}

#[test]
fn missing_permission_and_out_of_scope_requests_have_no_reader_effect() {
    let account = account("cuenta-a");
    let selected = reference("conversacion-a");
    let memory = seeded(&account, &["conversacion-a", "fuera"]);
    let lookups = memory.lookup_counter();

    let denied = IntercomAuthorizer::new([(account.clone(), Vec::new())]);
    assert_eq!(
        denied
            .authorize(
                &account,
                Selection::new([selected.clone()]),
                Permission::Read
            )
            .err(),
        Some(IntercomError::PermissionDenied)
    );
    let unknown = IntercomAuthorizer::new([]);
    assert_eq!(
        unknown
            .authorize(
                &account,
                Selection::new([selected.clone()]),
                Permission::Read
            )
            .err(),
        Some(IntercomError::PermissionDenied)
    );

    let auth = IntercomAuthorizer::new([(account.clone(), vec![Permission::Read])]);
    let reader = auth.reader(memory);
    let grant = auth
        .authorize(
            &account,
            Selection::new([selected.clone()]),
            Permission::Read,
        )
        .unwrap();
    assert_eq!(
        reader.read(&grant, &account, &reference("fuera")),
        Err(IntercomError::ConversationNotSelected)
    );
    assert_eq!(lookups.get(), 0);
    assert!(format!("{grant:?}").contains("oculto"));
}
