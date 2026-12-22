//! Regresiones internas del contrato local de ActiveCampaign (#947).

use crate::activecampaign::{
    AccountRef, ActiveCampaignAuthorizer, ActiveCampaignError, CampaignDraft, Contact, ContactRef,
    DraftPayload, DraftRef, List, ListRef, MemoryActiveCampaign, Permission, Selection, Tag,
    TagRef,
};

#[test]
fn debug_redacts_activecampaign_records_and_payloads() {
    let sentinel = "SENTINEL_CAMPAIGN_935";
    let values = [
        format!(
            "{:?}",
            List {
                reference: list_ref(sentinel),
                title: sentinel.into()
            }
        ),
        format!(
            "{:?}",
            Tag {
                reference: tag_ref(sentinel),
                name: sentinel.into()
            }
        ),
        format!(
            "{:?}",
            Contact {
                reference: contact_ref(sentinel),
                email: Some(sentinel.into()),
                first_name: sentinel.into(),
                last_name: sentinel.into()
            }
        ),
        format!(
            "{:?}",
            CampaignDraft {
                reference: DraftRef::new(sentinel).unwrap(),
                subject: sentinel.into(),
                body: sentinel.into()
            }
        ),
        format!(
            "{:?}",
            DraftPayload {
                subject: sentinel.into(),
                body: sentinel.into()
            }
        ),
    ];
    for value in values {
        assert!(!value.contains(sentinel), "{value}");
    }
    let debug = format!(
        "{:?}",
        List {
            reference: list_ref(sentinel),
            title: "título".into()
        }
    );
    assert!(
        debug.contains("title_bytes: 7") && debug.contains("ListRef([oculto])"),
        "{debug}"
    );
}

fn account(id: &str) -> AccountRef {
    AccountRef::new(id).unwrap()
}

fn list_ref(id: &str) -> ListRef {
    ListRef::new(id).unwrap()
}

fn contact_ref(id: &str) -> ContactRef {
    ContactRef::new(id).unwrap()
}

fn tag_ref(id: &str) -> TagRef {
    TagRef::new(id).unwrap()
}

fn seeded_list(id: &str) -> List {
    List {
        reference: list_ref(id),
        title: "Lista sintética".into(),
    }
}

fn seeded_contact(id: &str) -> Contact {
    Contact {
        reference: contact_ref(id),
        email: Some("persona-ejemplo@ficticio.test".into()),
        first_name: "Ana".into(),
        last_name: "Ficticia".into(),
    }
}

fn seeded_tag(id: &str) -> Tag {
    Tag {
        reference: tag_ref(id),
        name: "Etiqueta sintética".into(),
    }
}

fn seeded(account_a: &AccountRef, account_b: &AccountRef) -> MemoryActiveCampaign {
    let mut memory = MemoryActiveCampaign::default();
    memory.insert_list(account_a.clone(), seeded_list("lista-a"));
    memory.insert_list(account_b.clone(), seeded_list("lista-b"));
    memory.insert_contact(account_a.clone(), seeded_contact("contacto-a"));
    memory.insert_contact(account_b.clone(), seeded_contact("contacto-b"));
    memory.insert_tag(account_a.clone(), seeded_tag("etiqueta-a"));
    memory.insert_tag(account_b.clone(), seeded_tag("etiqueta-b"));
    memory
}

#[test]
fn reads_require_grant_with_matching_scope() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![
            Permission::ReadLists,
            Permission::ReadContacts,
            Permission::ReadTags,
        ],
    )]);
    let reader = auth.reader(memory);
    let grant = reader_grant_lists(&auth, &account_a, &list_ref("lista-a"));

    assert_eq!(
        reader
            .list(&grant, &account_a, &list_ref("lista-a"))
            .unwrap()
            .unwrap()
            .title,
        "Lista sintética"
    );
    assert_eq!(lookups.get(), 1);
    // La lista existe en el doble, pero no está en la selección.
    assert_eq!(
        reader.list(&grant, &account_a, &list_ref("lista-b")),
        Err(ActiveCampaignError::NotSelected)
    );
    // La misma selección en otra cuenta no la autoriza.
    assert_eq!(
        reader.list(&grant, &account_b, &list_ref("lista-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    // Una concesión de listas no autoriza leer contactos ni etiquetas.
    assert_eq!(
        reader.contact(&grant, &account_a, &contact_ref("contacto-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(
        reader.tag(&grant, &account_a, &tag_ref("etiqueta-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 1);
}

fn reader_grant_lists(
    auth: &ActiveCampaignAuthorizer,
    account: &AccountRef,
    list: &ListRef,
) -> crate::activecampaign::ActiveCampaignGrant {
    auth.authorize(
        account,
        Selection::new([list.clone()], [], []),
        Permission::ReadLists,
    )
    .unwrap()
}

#[test]
fn every_read_revalidates_the_grant() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![
            Permission::ReadLists,
            Permission::ReadContacts,
            Permission::ReadTags,
            Permission::CreateDrafts,
        ],
    )]);
    let reader = auth.reader(memory);
    let own = reader_grant_lists(&auth, &account_a, &list_ref("lista-a"));
    let foreign = ActiveCampaignAuthorizer::new([(account_a.clone(), vec![Permission::ReadLists])])
        .authorize(
            &account_a,
            Selection::new([list_ref("lista-a")], [], []),
            Permission::ReadLists,
        )
        .unwrap();

    // Alternar concesiones propias y ajenas: ninguna lectura previa deja paso
    // a la siguiente.
    assert!(
        reader
            .list(&own, &account_a, &list_ref("lista-a"))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reader.list(&foreign, &account_a, &list_ref("lista-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert!(
        reader
            .list(&own, &account_a, &list_ref("lista-a"))
            .unwrap()
            .is_some()
    );
    assert_eq!(lookups.get(), 2);
}

#[test]
fn grant_without_permission_is_denied_without_effect() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    // Sin el permiso ReadTags no se emite concesión alguna.
    let partial = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![Permission::ReadLists, Permission::ReadContacts],
    )]);
    assert_eq!(
        partial
            .authorize(
                &account_a,
                Selection::new([list_ref("lista-a")], [], []),
                Permission::ReadTags,
            )
            .err(),
        Some(ActiveCampaignError::PermissionDenied)
    );
    // Una concesión de otra instancia no vale aquí y no toca el doble.
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![Permission::ReadLists, Permission::ReadContacts],
    )]);
    let foreign_grant =
        ActiveCampaignAuthorizer::new([(account_a.clone(), vec![Permission::ReadLists])])
            .authorize(
                &account_a,
                Selection::new([list_ref("lista-a")], [], []),
                Permission::ReadLists,
            )
            .unwrap();
    let reader = auth.reader(memory);
    assert_eq!(
        reader.list(&foreign_grant, &account_a, &list_ref("lista-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);
}

#[test]
fn same_provider_id_is_isolated_between_accounts_and_debug_hides_ids() {
    let account_a = account("cuenta-interna-a");
    let account_b = account("cuenta-interna-b");
    let reference = contact_ref("id-proveedor-sintetico");
    let mut memory = MemoryActiveCampaign::default();
    memory.insert_contact(account_a.clone(), seeded_contact("id-proveedor-sintetico"));
    let memory_debug = format!("{memory:?}");
    let auth = ActiveCampaignAuthorizer::new([
        (account_a.clone(), vec![Permission::ReadContacts]),
        (account_b.clone(), vec![Permission::ReadContacts]),
    ]);
    let reader = auth.reader(memory);
    let grant_a = auth
        .authorize(
            &account_a,
            Selection::new([], [reference.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();
    let grant_b = auth
        .authorize(
            &account_b,
            Selection::new([], [reference.clone()], []),
            Permission::ReadContacts,
        )
        .unwrap();

    assert!(
        reader
            .contact(&grant_a, &account_a, &reference)
            .unwrap()
            .is_some()
    );
    // La cuenta b no tiene sembrado ese ID: la misma referencia no cruza el
    // aislamiento.
    assert_eq!(
        reader.contact(&grant_b, &account_b, &reference).unwrap(),
        None
    );
    // Sustituir la cuenta con una concesión ajena tampoco lo permite.
    assert_eq!(
        reader.contact(&grant_b, &account_a, &reference),
        Err(ActiveCampaignError::InvalidGrant)
    );

    let debug = format!("{account_a:?}{reference:?}{grant_a:?}{auth:?}{reader:?}{memory_debug}");
    assert!(!debug.contains("id-proveedor-sintetico"));
    assert!(!debug.contains("cuenta-interna-a"));
    assert!(!debug.contains("borrador-secreto"));
    assert!(format!("{grant_a:?}").contains("oculto"));
    assert!(memory_debug.contains("oculto"));
    assert!(!memory_debug.contains("cuenta-interna-a"));
}

#[test]
fn grants_are_instance_scoped_and_cross_instance_has_no_effect() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let first = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![
            Permission::ReadLists,
            Permission::ReadContacts,
            Permission::ReadTags,
        ],
    )]);
    let grant = reader_grant_lists(&first, &account_a, &list_ref("lista-a"));
    // Otra instancia del autorizador no conoce la concesión de la primera.
    let second = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![
            Permission::ReadLists,
            Permission::ReadContacts,
            Permission::ReadTags,
        ],
    )]);
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let reader = second.reader(memory);

    assert_eq!(
        reader.list(&grant, &account_a, &list_ref("lista-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(
        reader.contact(&grant, &account_a, &contact_ref("contacto-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(
        reader.tag(&grant, &account_a, &tag_ref("etiqueta-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);
}

fn draft(subject: &str) -> DraftPayload {
    draft_with_body(subject, "Cuerpo sintético")
}

fn draft_with_body(subject: &str, body: &str) -> DraftPayload {
    DraftPayload {
        subject: subject.into(),
        body: body.into(),
    }
}

fn draft_grant(
    auth: &ActiveCampaignAuthorizer,
    account: &AccountRef,
) -> crate::activecampaign::ActiveCampaignGrant {
    auth.authorize(
        account,
        Selection::new([], [], []),
        Permission::CreateDrafts,
    )
    .unwrap()
}

#[test]
fn create_draft_is_idempotent_for_same_key_and_payload() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(account_a.clone(), vec![Permission::CreateDrafts])]);
    let reader = auth.reader(memory);
    let grant = draft_grant(&auth, &account_a);

    let first = reader
        .create_draft(&grant, &account_a, "clave-1", draft("Campaña de prueba"))
        .unwrap();
    let again = reader
        .create_draft(&grant, &account_a, "clave-1", draft("Campaña de prueba"))
        .unwrap();
    // La misma clave con la misma carga devuelve el mismo borrador.
    assert_eq!(
        first,
        CampaignDraft {
            reference: first.reference.clone(),
            subject: "Campaña de prueba".into(),
            body: "Cuerpo sintético".into(),
        }
    );
    assert_eq!(first, again);
    // La referencia es interna: no se deriva de la clave de quien llama.
    assert_ne!(first.reference, DraftRef::new("clave-1").unwrap());
    assert_ne!(first.reference, DraftRef::new("borrador-clave-1").unwrap());
    // La misma carga con otra forma (espacios en los extremos, CRLF) es la
    // misma carga normalizada y devuelve el mismo borrador.
    let crlf = reader
        .create_draft(
            &grant,
            &account_a,
            "clave-1",
            draft_with_body("  Campaña de prueba\r\n", "Cuerpo sintético\r\n"),
        )
        .unwrap();
    assert_eq!(crlf, first);
    // Otra clave con la misma carga es otro borrador con otra referencia.
    let other = reader
        .create_draft(&grant, &account_a, "clave-1b", draft("Campaña de prueba"))
        .unwrap();
    assert_ne!(other.reference, first.reference);
    assert_eq!(lookups.get(), 4);
}

#[test]
fn same_key_with_other_payload_is_rejected_without_effect() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(account_a.clone(), vec![Permission::CreateDrafts])]);
    let reader = auth.reader(memory);
    let grant = draft_grant(&auth, &account_a);

    let first = reader
        .create_draft(&grant, &account_a, "clave-2", draft("Asunto original"))
        .unwrap();
    // La misma clave con otra carga se rechaza sin efectos.
    assert_eq!(
        reader.create_draft(&grant, &account_a, "clave-2", draft("Otro asunto")),
        Err(ActiveCampaignError::IdempotencyConflict)
    );
    // El mismo asunto con otro cuerpo también es otra carga: conflicto.
    assert_eq!(
        reader.create_draft(
            &grant,
            &account_a,
            "clave-2",
            draft_with_body("Asunto original", "Otro cuerpo")
        ),
        Err(ActiveCampaignError::IdempotencyConflict)
    );
    // La clave sigue ligada a la carga original.
    assert_eq!(
        reader
            .create_draft(&grant, &account_a, "clave-2", draft("Asunto original"))
            .unwrap(),
        first
    );
    assert_eq!(first.body, "Cuerpo sintético");
    assert_eq!(lookups.get(), 4);
}

#[test]
fn draft_reference_does_not_reach_another_account() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([
        (
            account_a.clone(),
            vec![Permission::CreateDrafts, Permission::ReadDrafts],
        ),
        (
            account_b.clone(),
            vec![Permission::CreateDrafts, Permission::ReadDrafts],
        ),
    ]);
    let reader = auth.reader(memory);
    let create_a = draft_grant(&auth, &account_a);
    let create_b = draft_grant(&auth, &account_b);
    let read_a = auth
        .authorize(
            &account_a,
            Selection::new([], [], []),
            Permission::ReadDrafts,
        )
        .unwrap();
    let read_b = auth
        .authorize(
            &account_b,
            Selection::new([], [], []),
            Permission::ReadDrafts,
        )
        .unwrap();

    // Misma clave y misma carga en las dos cuentas: referencias distintas.
    let in_a = reader
        .create_draft(&create_a, &account_a, "clave-comun", draft("Asunto"))
        .unwrap();
    let in_b = reader
        .create_draft(&create_b, &account_b, "clave-comun", draft("Asunto"))
        .unwrap();
    assert_ne!(in_a.reference, in_b.reference);

    // Cada cuenta alcanza su borrador con su referencia.
    assert_eq!(
        reader.draft(&read_a, &account_a, &in_a.reference).unwrap(),
        Some(in_a.clone())
    );
    assert_eq!(
        reader.draft(&read_b, &account_b, &in_b.reference).unwrap(),
        Some(in_b.clone())
    );
    // La referencia de a, usada en b con la concesión de b, no alcanza nada.
    assert_eq!(
        reader.draft(&read_b, &account_b, &in_a.reference).unwrap(),
        None
    );
    assert_eq!(
        reader.draft(&read_a, &account_a, &in_b.reference).unwrap(),
        None
    );
    // Ni con la concesión de a sobre la cuenta b: se rechaza sin tocar el doble.
    let before = lookups.get();
    assert_eq!(
        reader.draft(&read_a, &account_b, &in_a.reference),
        Err(ActiveCampaignError::InvalidGrant)
    );
    // Una concesión de creación no lee borradores.
    assert_eq!(
        reader.draft(&create_a, &account_a, &in_a.reference),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(lookups.get(), before);
    // La referencia tampoco se filtra por `Debug`.
    assert!(!format!("{:?}{:?}", in_a.reference, in_b.reference).contains("borrador-"));
}

#[test]
fn draft_keys_are_scoped_per_account_and_validated() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([
        (
            account_a.clone(),
            vec![Permission::CreateDrafts, Permission::ReadLists],
        ),
        (account_b.clone(), vec![Permission::CreateDrafts]),
    ]);
    let reader = auth.reader(memory);
    let grant_a = draft_grant(&auth, &account_a);
    let grant_b = draft_grant(&auth, &account_b);

    // Las claves se aíslan por cuenta: la misma clave «clave-4» convive en a
    // y en b con cargas distintas, y el conflicto solo aparece dentro de la
    // cuenta que ya la usó.
    let first_a = reader
        .create_draft(&grant_a, &account_a, "clave-4", draft("Asunto de a"))
        .unwrap();
    let first_b = reader
        .create_draft(&grant_b, &account_b, "clave-4", draft("Asunto de b"))
        .unwrap();
    assert_eq!(first_a.subject, "Asunto de a");
    assert_eq!(first_b.subject, "Asunto de b");
    // El mismo borrador de a es distinto del de b: no se intercambian.
    assert_ne!(first_a.subject, first_b.subject);
    // Con la misma clave, la referencia de a y la de b son distintas.
    assert_ne!(first_a.reference, first_b.reference);
    // El `Debug` de la referencia está redactado: no filtra el identificador.
    assert!(format!("{:?}", first_a.reference).contains("oculto"));
    assert!(format!("{:?}", first_b.reference).contains("oculto"));
    // Cada cuenta sigue recibiendo SU propio borrador con la misma clave:
    // la carga de a no pisa la de b.
    assert_eq!(
        reader
            .create_draft(&grant_a, &account_a, "clave-4", draft("Asunto de a"))
            .unwrap(),
        first_a
    );
    assert_eq!(
        reader
            .create_draft(&grant_b, &account_b, "clave-4", draft("Asunto de b"))
            .unwrap(),
        first_b
    );
    // Y una carga nueva para una clave ya usada en SU cuenta se rechaza sin
    // efectos, mientras que en la otra cuenta esa misma clave sigue libre.
    assert_eq!(
        reader.create_draft(&grant_a, &account_a, "clave-4", draft("Otro asunto")),
        Err(ActiveCampaignError::IdempotencyConflict)
    );
    assert_eq!(
        reader.create_draft(&grant_b, &account_b, "clave-4", draft("Otro asunto")),
        Err(ActiveCampaignError::IdempotencyConflict)
    );
    // La cuenta b no ha usado «clave-5»: una concesión de a no puede crear
    // nada en b y se rechaza antes de tocar el doble.
    assert_eq!(
        reader.create_draft(&grant_a, &account_b, "clave-5", draft("Asunto de a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    // Con la concesión de b esa clave nueva se crea sin conflicto.
    assert_eq!(
        reader
            .create_draft(&grant_b, &account_b, "clave-5", draft("Asunto de b"))
            .unwrap()
            .subject,
        "Asunto de b"
    );
    // La clave vacía se rechaza sin tocar el doble.
    assert_eq!(
        reader.create_draft(&grant_a, &account_a, "", draft("Asunto")),
        Err(ActiveCampaignError::InvalidId)
    );
    // Y una concesión sin el permiso CreateDrafts tampoco.
    let read_grant = reader_grant_lists(&auth, &account_a, &list_ref("lista-a"));
    assert_eq!(
        reader.create_draft(&read_grant, &account_a, "clave-6", draft("Asunto")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    // El doble recibió siete operaciones: en a, creación, repetición y
    // conflicto de «clave-4»; en b, creación, repetición y conflicto de
    // «clave-4» y creación de «clave-5». Los rechazos por concesión ajena o
    // permiso y la clave vacía no llegan al doble.
    assert_eq!(lookups.get(), 7);
}

#[test]
fn read_grants_cannot_create_and_draft_grants_cannot_read() {
    let account_a = account("cuenta-a");
    let account_b = account("cuenta-b");
    let memory = seeded(&account_a, &account_b);
    let lookups = memory.lookup_counter();
    let auth = ActiveCampaignAuthorizer::new([(
        account_a.clone(),
        vec![Permission::ReadLists, Permission::CreateDrafts],
    )]);
    let reader = auth.reader(memory);
    let read_grant = reader_grant_lists(&auth, &account_a, &list_ref("lista-a"));
    let draft_grant = draft_grant(&auth, &account_a);

    // Una concesión de lectura no crea borradores.
    assert_eq!(
        reader.create_draft(&read_grant, &account_a, "clave-6", draft("Asunto")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    // Una concesión de borradores no lee listas, contactos ni etiquetas.
    assert_eq!(
        reader.list(&draft_grant, &account_a, &list_ref("lista-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(
        reader.contact(&draft_grant, &account_a, &contact_ref("contacto-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(
        reader.tag(&draft_grant, &account_a, &tag_ref("etiqueta-a")),
        Err(ActiveCampaignError::InvalidGrant)
    );
    assert_eq!(lookups.get(), 0);
}

#[test]
fn debug_redacts_contact_and_campaign_content() {
    let contact = Contact {
        reference: contact_ref("contacto-secreto"),
        email: Some("correo-secreto@ficticio.test".into()),
        first_name: "NombreSecreto".into(),
        last_name: "ApellidoSecreto".into(),
    };
    let draft = CampaignDraft {
        reference: DraftRef::new("borrador-secreto").unwrap(),
        subject: "AsuntoSecreto".into(),
        body: "CuerpoSecreto".into(),
    };

    let payload = DraftPayload {
        subject: "AsuntoPayloadSecreto".into(),
        body: "CuerpoPayloadSecreto".into(),
    };
    let debug = format!("{contact:?}{draft:?}{payload:?}");
    for sensitive in [
        "correo-secreto",
        "NombreSecreto",
        "ApellidoSecreto",
        "AsuntoSecreto",
        "CuerpoSecreto",
        "AsuntoPayloadSecreto",
        "CuerpoPayloadSecreto",
    ] {
        assert!(!debug.contains(sensitive), "Debug filtró {sensitive}");
    }
    assert!(debug.contains("[oculto]"));
}
