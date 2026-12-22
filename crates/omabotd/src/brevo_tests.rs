//! Regresiones del contrato local de Brevo. Viven dentro del crate porque hacen de lado de
//! confianza: crean el autorizador, fijan su política y entregan al «consumidor» solo el
//! cliente y las concesiones. Que desde fuera del crate no se pueda crear ni configurar el
//! autorizador, fabricar concesiones o clientes, leer el doble ni enviar lo comprueban los
//! doctests `compile_fail` del módulo.

use super::{
    AccountId, BrevoAuthorizer, BrevoError, CampaignDraft, CampaignStatus, Contact, ContactList,
    ContactRef, DraftRef, DraftRequest, ListRef, MemoryBrevo, Permission, Selection,
};

#[test]
fn debug_redacts_list_and_campaign_content() {
    let dump = format!(
        "{:?} {:?}",
        ContactList {
            reference: list("list-sentinel"),
            name: "name-sentinel".into()
        },
        CampaignDraft {
            reference: DraftRef("draft-sentinel".into()),
            list: list("list-sentinel"),
            subject: "subject-sentinel".into(),
            status: CampaignStatus::Draft
        }
    );
    for sentinel in [
        "list-sentinel",
        "name-sentinel",
        "draft-sentinel",
        "subject-sentinel",
    ] {
        assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
    }
}

fn account(name: &str) -> AccountId {
    AccountId::new(name).unwrap()
}

fn list(name: &str) -> ListRef {
    ListRef::new(name).unwrap()
}

fn seeded(account_id: &AccountId, lists: &[&str]) -> MemoryBrevo {
    let mut memory = MemoryBrevo::default();
    for id in lists {
        memory.insert_list(
            account_id.clone(),
            ContactList {
                reference: list(id),
                name: format!("Lista {id}"),
            },
        );
        memory.insert_contact(
            account_id.clone(),
            list(id),
            Contact {
                reference: ContactRef::new(format!("contacto-{id}")).unwrap(),
                email: "persona@example.invalid".into(),
                first_name: "Persona ficticia".into(),
            },
        );
    }
    memory
}

fn request(key: &str, list_ref: &ListRef, subject: &str) -> DraftRequest {
    DraftRequest {
        idempotency_key: key.into(),
        list: list_ref.clone(),
        subject: subject.into(),
        sender_name: "Remitente ficticio".into(),
        html_content: "<p>Contenido sintético</p>".into(),
    }
}

#[test]
fn lists_and_contacts_are_limited_to_the_selection() {
    let account_id = account("cuenta-a");
    let selected = list("lista-a");
    let other = list("lista-b");
    let memory = seeded(&account_id, &["lista-a", "lista-b"]);
    let effects = memory.effect_counter();
    let auth = BrevoAuthorizer::new([(
        account_id.clone(),
        selected.clone(),
        vec![Permission::ReadLists, Permission::ReadContacts],
    )]);
    let client = auth.client(memory);
    let lists_grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::ReadLists,
        )
        .unwrap();
    let contacts_grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::ReadContacts,
        )
        .unwrap();

    let lists = client.lists(&lists_grant, &account_id).unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].reference, selected);
    let contacts = client
        .contacts(&contacts_grant, &account_id, &selected)
        .unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!(effects.lookups(), 2);

    // La lista existe en el doble, pero no está en la selección.
    assert_eq!(
        client.contacts(&contacts_grant, &account_id, &other),
        Err(BrevoError::ListNotSelected)
    );
    // Una concesión no sirve para otro permiso ni para otra cuenta.
    assert_eq!(
        client.contacts(&lists_grant, &account_id, &selected),
        Err(BrevoError::InvalidGrant)
    );
    assert_eq!(
        client.lists(&lists_grant, &account("cuenta-b")),
        Err(BrevoError::InvalidGrant)
    );
    assert_eq!(effects.lookups(), 2);
}

#[test]
fn drafts_are_idempotent_and_bound_to_the_payload() {
    let account_id = account("cuenta-a");
    let selected = list("lista-a");
    let memory = seeded(&account_id, &["lista-a"]);
    let effects = memory.effect_counter();
    let auth = BrevoAuthorizer::new([(
        account_id.clone(),
        selected.clone(),
        vec![Permission::WriteDrafts],
    )]);
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::WriteDrafts,
        )
        .unwrap();

    let first = client
        .create_campaign_draft(&grant, &account_id, request("clave-1", &selected, "Asunto"))
        .unwrap();
    assert_eq!(first.status, CampaignStatus::Draft);
    let again = client
        .create_campaign_draft(&grant, &account_id, request("clave-1", &selected, "Asunto"))
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(effects.drafts_written(), 1);

    // Misma clave, otra carga: conflicto y nada escrito.
    assert_eq!(
        client.create_campaign_draft(&grant, &account_id, request("clave-1", &selected, "Otro")),
        Err(BrevoError::IdempotencyConflict)
    );
    assert_eq!(effects.drafts_written(), 1);

    // Otra clave crea otro borrador distinto.
    let second = client
        .create_campaign_draft(&grant, &account_id, request("clave-2", &selected, "Asunto"))
        .unwrap();
    assert_ne!(first.reference, second.reference);
    assert_eq!(effects.drafts_written(), 2);
}

#[test]
fn rejected_drafts_have_no_effects() {
    let account_id = account("cuenta-a");
    let selected = list("lista-a");
    let outside = list("lista-fuera");
    let missing = list("lista-inexistente");
    let memory = seeded(&account_id, &["lista-a", "lista-fuera"]);
    let effects = memory.effect_counter();
    // La política concede la lista inexistente para probar el rechazo del doble.
    let auth = BrevoAuthorizer::new([
        (
            account_id.clone(),
            selected.clone(),
            vec![Permission::WriteDrafts, Permission::ReadLists],
        ),
        (
            account_id.clone(),
            missing.clone(),
            vec![Permission::WriteDrafts],
        ),
    ]);
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone(), missing.clone()]),
            Permission::WriteDrafts,
        )
        .unwrap();
    let read_grant = auth
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::ReadLists,
        )
        .unwrap();

    assert_eq!(
        client.create_campaign_draft(&grant, &account_id, request("k", &outside, "Asunto")),
        Err(BrevoError::ListNotSelected)
    );
    assert_eq!(
        client.create_campaign_draft(&read_grant, &account_id, request("k", &selected, "Asunto")),
        Err(BrevoError::InvalidGrant)
    );
    assert_eq!(
        client.create_campaign_draft(&grant, &account_id, request(" ", &selected, "Asunto")),
        Err(BrevoError::InvalidDraft)
    );
    assert_eq!(
        client.create_campaign_draft(&grant, &account_id, request("k", &selected, "")),
        Err(BrevoError::InvalidDraft)
    );
    assert_eq!(effects.lookups(), 0);

    // Seleccionada pero inexistente en la cuenta: llega al doble, pero no escribe nada.
    assert_eq!(
        client.create_campaign_draft(&grant, &account_id, request("k", &missing, "Asunto")),
        Err(BrevoError::UnknownList)
    );
    assert_eq!(effects.drafts_written(), 0);

    // Tras los rechazos, la clave sigue libre.
    assert!(
        client
            .create_campaign_draft(&grant, &account_id, request("k", &selected, "Asunto"))
            .is_ok()
    );
    assert_eq!(effects.drafts_written(), 1);
}

#[test]
fn grants_are_instance_bound_and_authorizer_checks_permissions() {
    let account_id = account("cuenta-a");
    let selected = list("lista-a");
    let first = BrevoAuthorizer::new([(
        account_id.clone(),
        selected.clone(),
        vec![Permission::ReadLists],
    )]);
    let grant = first
        .authorize(
            &account_id,
            Selection::new([selected.clone()]),
            Permission::ReadLists,
        )
        .unwrap();
    let second = BrevoAuthorizer::new([(
        account_id.clone(),
        selected.clone(),
        vec![Permission::ReadLists],
    )]);
    let memory = seeded(&account_id, &["lista-a"]);
    let effects = memory.effect_counter();
    let client = second.client(memory);

    assert_eq!(
        client.lists(&grant, &account_id),
        Err(BrevoError::InvalidGrant)
    );
    assert_eq!(effects.lookups(), 0);

    assert_eq!(
        first
            .authorize(
                &account_id,
                Selection::new([selected.clone()]),
                Permission::WriteDrafts
            )
            .err(),
        Some(BrevoError::PermissionDenied)
    );
    assert_eq!(
        BrevoAuthorizer::new([])
            .authorize(
                &account_id,
                Selection::new([selected]),
                Permission::ReadLists
            )
            .err(),
        Some(BrevoError::PermissionDenied)
    );
}

#[test]
fn fabricated_lists_outside_the_policy_get_no_grant_nor_reads() {
    let account_id = account("cuenta-a");
    let granted = list("lista-concedida");
    // Existe en el doble, pero la política no la concede.
    let known = list("lista-conocida");
    let memory = seeded(&account_id, &["lista-concedida", "lista-conocida"]);
    let effects = memory.effect_counter();
    let auth = BrevoAuthorizer::new([(
        account_id.clone(),
        granted.clone(),
        vec![
            Permission::ReadLists,
            Permission::ReadContacts,
            Permission::WriteDrafts,
        ],
    )]);
    let client = auth.client(memory);

    for permission in [
        Permission::ReadLists,
        Permission::ReadContacts,
        Permission::WriteDrafts,
    ] {
        // Lista fabricada sola, mezclada con una concedida, inexistente o selección vacía:
        // mismo rechazo, sin oráculo sobre si la lista existe.
        for selection in [
            Selection::new([list("lista-conocida")]),
            Selection::new([granted.clone(), list("lista-conocida")]),
            Selection::new([list("lista-que-no-existe")]),
            Selection::new([]),
        ] {
            assert_eq!(
                auth.authorize(&account_id, selection, permission).err(),
                Some(BrevoError::PermissionDenied)
            );
        }
    }

    // Con una concesión legítima tampoco se llega a la lista no concedida.
    let contacts = auth
        .authorize(
            &account_id,
            Selection::new([granted.clone()]),
            Permission::ReadContacts,
        )
        .unwrap();
    let drafts = auth
        .authorize(
            &account_id,
            Selection::new([granted.clone()]),
            Permission::WriteDrafts,
        )
        .unwrap();
    assert_eq!(
        client.contacts(&contacts, &account_id, &known),
        Err(BrevoError::ListNotSelected)
    );
    assert_eq!(
        client.create_campaign_draft(&drafts, &account_id, request("k", &known, "Asunto")),
        Err(BrevoError::ListNotSelected)
    );
    // La política es por cuenta: otra cuenta no hereda la lista concedida.
    assert_eq!(
        auth.authorize(
            &account("cuenta-b"),
            Selection::new([granted]),
            Permission::ReadLists
        )
        .err(),
        Some(BrevoError::PermissionDenied)
    );
    assert_eq!(effects.lookups(), 0);
    assert_eq!(effects.drafts_written(), 0);
}

#[test]
fn idempotency_and_data_are_isolated_between_accounts_and_debug_hides_ids() {
    let account_a = account("cuenta-interna-a");
    let account_b = account("cuenta-interna-b");
    let shared = list("id-proveedor-sintetico");
    let mut memory = seeded(&account_a, &["id-proveedor-sintetico"]);
    memory.insert_list(
        account_b.clone(),
        ContactList {
            reference: shared.clone(),
            name: "Lista B".into(),
        },
    );
    let memory_debug = format!("{memory:?}");
    let effects = memory.effect_counter();
    let auth = BrevoAuthorizer::new([
        (
            account_a.clone(),
            shared.clone(),
            vec![Permission::WriteDrafts, Permission::ReadContacts],
        ),
        (
            account_b.clone(),
            shared.clone(),
            vec![Permission::WriteDrafts, Permission::ReadContacts],
        ),
    ]);
    let client = auth.client(memory);
    let grant_a = auth
        .authorize(
            &account_a,
            Selection::new([shared.clone()]),
            Permission::WriteDrafts,
        )
        .unwrap();
    let grant_b = auth
        .authorize(
            &account_b,
            Selection::new([shared.clone()]),
            Permission::WriteDrafts,
        )
        .unwrap();
    let contacts_b = auth
        .authorize(
            &account_b,
            Selection::new([shared.clone()]),
            Permission::ReadContacts,
        )
        .unwrap();

    // La misma clave en otra cuenta no choca: cada cuenta tiene su espacio.
    let draft_a = client
        .create_campaign_draft(&grant_a, &account_a, request("clave", &shared, "A"))
        .unwrap();
    let draft_b = client
        .create_campaign_draft(&grant_b, &account_b, request("clave", &shared, "B"))
        .unwrap();
    assert_ne!(draft_a.reference, draft_b.reference);
    assert_eq!(effects.drafts_written(), 2);
    // Los contactos de A no aparecen en B.
    assert!(
        client
            .contacts(&contacts_b, &account_b, &shared)
            .unwrap()
            .is_empty()
    );
    // Sustituir la cuenta con una concesión ajena no cruza el aislamiento.
    assert_eq!(
        client.create_campaign_draft(&grant_b, &account_a, request("otra", &shared, "B")),
        Err(BrevoError::InvalidGrant)
    );

    let contact = Contact {
        reference: ContactRef::new("contacto-secreto").unwrap(),
        email: "persona@example.invalid".into(),
        first_name: "Nombre ficticio".into(),
    };
    let debug = format!(
        "{account_a:?}{shared:?}{grant_a:?}{auth:?}{client:?}{memory_debug}{draft_a:?}{contact:?}{:?}",
        request("clave-secreta", &shared, "A")
    );
    for hidden in [
        "id-proveedor-sintetico",
        "cuenta-interna-a",
        "borrador-",
        "contacto-secreto",
        "example.invalid",
        "Nombre ficticio",
        "clave-secreta",
    ] {
        assert!(!debug.contains(hidden), "Debug filtra «{hidden}»");
    }
}
