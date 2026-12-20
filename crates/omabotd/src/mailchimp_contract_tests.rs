//! Regresiones internas del contrato local de Mailchimp. Las pruebas externas de límites
//! de visibilidad están en los doctests `compile_fail` del módulo.

use crate::mailchimp::{
    AccountId, AudienceRef, AudienceSeed, ContactSeed, DraftContent, DraftStatus, IdempotencyKey,
    MailchimpAuthority, MailchimpError, MemoryMailchimp, Permission, Selection, SubscriptionStatus,
};

fn account(name: &str) -> AccountId {
    AccountId::new(name).unwrap()
}

fn key(name: &str) -> IdempotencyKey {
    IdempotencyKey::new(name).unwrap()
}

fn content(subject: &str) -> DraftContent {
    DraftContent {
        subject: subject.into(),
        preview_text: "Vista previa ficticia".into(),
        from_name: "Equipo ficticio".into(),
        body: "Cuerpo sintético".into(),
    }
}

fn audience(memory: &mut MemoryMailchimp, account: &AccountId, id: &str) -> AudienceRef {
    let reference = memory.add_audience(
        account.clone(),
        AudienceSeed {
            provider_id: id.into(),
            name: format!("Audiencia {}", id.len()),
        },
    );
    memory
        .add_contact(
            account,
            reference,
            ContactSeed {
                provider_id: format!("{id}-contacto"),
                email: "persona@example.invalid".into(),
                display_name: "Persona ficticia".into(),
                status: SubscriptionStatus::Subscribed,
            },
        )
        .unwrap();
    reference
}

const ALL: [Permission; 3] = [
    Permission::ReadAudiences,
    Permission::ReadContacts,
    Permission::DraftCampaigns,
];

#[test]
fn reads_only_selected_audiences_and_contacts() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let selected = audience(&mut memory, &account_id, "lista-a");
    let other = audience(&mut memory, &account_id, "lista-b");
    let probe = memory.probe();
    let auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = auth.client(memory);
    let audiences = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::ReadAudiences,
        )
        .unwrap();
    let contacts = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::ReadContacts,
        )
        .unwrap();

    let listed = client.audiences(&audiences, &account_id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].reference, selected);
    assert_eq!(
        client.contacts(&contacts, &account_id, selected).unwrap()[0].status,
        SubscriptionStatus::Subscribed
    );
    assert_eq!(probe.lookups(), 2);

    // La audiencia existe, pero no está seleccionada; y el permiso no se intercambia.
    assert_eq!(
        client.contacts(&contacts, &account_id, other),
        Err(MailchimpError::AudienceNotSelected)
    );
    assert_eq!(
        client.contacts(&audiences, &account_id, selected),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(
        client.audiences(&contacts, &account("cuenta-b")),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(probe.lookups(), 2);
}

#[test]
fn drafts_are_idempotent_and_bound_to_payload() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let selected = audience(&mut memory, &account_id, "lista-a");
    let probe = memory.probe();
    let auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::DraftCampaigns,
        )
        .unwrap();

    let first = client
        .create_draft(&grant, &account_id, selected, &key("k1"), content("Hola"))
        .unwrap();
    assert!(first.created);
    let again = client
        .create_draft(&grant, &account_id, selected, &key("k1"), content("Hola"))
        .unwrap();
    assert_eq!(again.reference, first.reference);
    assert!(!again.created);
    assert_eq!(probe.drafts_created(), 1);

    // Misma clave, otra carga: conflicto sin efectos.
    assert_eq!(
        client.create_draft(&grant, &account_id, selected, &key("k1"), content("Otro")),
        Err(MailchimpError::IdempotencyConflict)
    );
    let stored = client.draft(&grant, &account_id, first.reference).unwrap();
    assert_eq!(stored.content.subject, "Hola");
    assert_eq!(stored.status, DraftStatus::Draft);
    assert_eq!(probe.drafts_created(), 1);

    // Otra clave crea otro borrador.
    let second = client
        .create_draft(&grant, &account_id, selected, &key("k2"), content("Hola"))
        .unwrap();
    assert_ne!(second.reference, first.reference);
    assert_eq!(probe.drafts_created(), 2);
}

#[test]
fn rejections_have_no_effect() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let selected = audience(&mut memory, &account_id, "lista-a");
    let other = audience(&mut memory, &account_id, "lista-b");
    let probe = memory.probe();
    let auth = MailchimpAuthority::new([
        (account_id.clone(), ALL.to_vec()),
        (
            account("cuenta-solo-lectura"),
            vec![Permission::ReadAudiences],
        ),
    ]);
    let client = auth.client(memory);
    let read_only = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::ReadContacts,
        )
        .unwrap();
    let drafts = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::DraftCampaigns,
        )
        .unwrap();
    let foreign = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())])
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::DraftCampaigns,
        )
        .unwrap();

    assert_eq!(
        auth.authorize(
            &account("cuenta-solo-lectura"),
            Selection::new([selected]),
            Permission::DraftCampaigns
        )
        .err(),
        Some(MailchimpError::PermissionDenied)
    );
    assert_eq!(
        client.create_draft(&read_only, &account_id, selected, &key("k"), content("x")),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(
        client.create_draft(&foreign, &account_id, selected, &key("k"), content("x")),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(
        client.create_draft(&drafts, &account_id, other, &key("k"), content("x")),
        Err(MailchimpError::AudienceNotSelected)
    );
    assert_eq!(
        client.create_draft(&drafts, &account_id, selected, &key("k"), content(" ")),
        Err(MailchimpError::InvalidDraft)
    );
    assert_eq!(probe.lookups(), 0);
    assert_eq!(probe.drafts_created(), 0);

    // La clave no quedó consumida por los rechazos.
    assert!(
        client
            .create_draft(&drafts, &account_id, selected, &key("k"), content("x"))
            .unwrap()
            .created
    );
}

#[test]
fn revoked_grants_stop_working_on_the_next_operation() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let selected = audience(&mut memory, &account_id, "lista-a");
    let probe = memory.probe();
    let auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = auth.client(memory);
    let grant = auth
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::DraftCampaigns,
        )
        .unwrap();
    let receipt = client
        .create_draft(&grant, &account_id, selected, &key("k"), content("Hola"))
        .unwrap();
    let lookups = probe.lookups();

    auth.revoke(&grant);
    assert_eq!(
        client.draft(&grant, &account_id, receipt.reference),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(
        client.create_draft(&grant, &account_id, selected, &key("k2"), content("Hola")),
        Err(MailchimpError::InvalidGrant)
    );
    assert_eq!(probe.lookups(), lookups);
    assert_eq!(probe.drafts_created(), 1);
}

#[test]
fn drafts_from_unselected_audiences_are_not_readable() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let a = audience(&mut memory, &account_id, "lista-a");
    let b = audience(&mut memory, &account_id, "lista-b");
    let auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = auth.client(memory);
    let grant_a = auth
        .authorize(&account_id, Selection::new([a]), Permission::DraftCampaigns)
        .unwrap();
    let grant_b = auth
        .authorize(&account_id, Selection::new([b]), Permission::DraftCampaigns)
        .unwrap();
    let receipt = client
        .create_draft(&grant_a, &account_id, a, &key("k"), content("Hola"))
        .unwrap();

    assert_eq!(
        client.draft(&grant_b, &account_id, receipt.reference),
        Err(MailchimpError::AudienceNotSelected)
    );
}

#[test]
fn out_of_selection_draft_refs_touch_nothing_and_reveal_nothing() {
    let account_id = account("cuenta-a");
    let mut memory = MemoryMailchimp::default();
    let a = audience(&mut memory, &account_id, "lista-a");
    let b = audience(&mut memory, &account_id, "lista-b");
    let probe = memory.probe();
    let auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = auth.client(memory);
    let grant_b = auth
        .authorize(&account_id, Selection::new([b]), Permission::DraftCampaigns)
        .unwrap();
    // Borrador que existe en este origen, en la audiencia B.
    let existing = client
        .create_draft(&grant_b, &account_id, b, &key("k"), content("Hola"))
        .unwrap()
        .reference;

    // Borrador que no existe en este origen: lo emite otro doble, en una audiencia ajena.
    let mut other = MemoryMailchimp::default();
    let c = audience(&mut other, &account_id, "lista-c");
    let other_auth = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let other_client = other_auth.client(other);
    let other_grant = other_auth
        .authorize(&account_id, Selection::new([c]), Permission::DraftCampaigns)
        .unwrap();
    let missing = other_client
        .create_draft(&other_grant, &account_id, c, &key("k"), content("Hola"))
        .unwrap()
        .reference;

    let grant_a = auth
        .authorize(&account_id, Selection::new([a]), Permission::DraftCampaigns)
        .unwrap();
    let lookups = probe.lookups();
    let existing_result = client.draft(&grant_a, &account_id, existing);
    let missing_result = client.draft(&grant_a, &account_id, missing);
    assert_eq!(existing_result, Err(MailchimpError::AudienceNotSelected));
    assert_eq!(existing_result, missing_result);
    assert_eq!(probe.lookups(), lookups);
}

#[test]
fn same_provider_id_is_isolated_between_accounts_and_debug_hides_ids() {
    let account_a = account("cuenta-interna-a");
    let account_b = account("cuenta-interna-b");
    let mut memory = MemoryMailchimp::default();
    let ref_a = audience(&mut memory, &account_a, "id-proveedor-sintetico");
    let ref_b = audience(&mut memory, &account_b, "id-proveedor-sintetico");
    assert_ne!(ref_a, ref_b);
    let memory_debug = format!("{memory:?}");
    let auth = MailchimpAuthority::new([
        (account_a.clone(), ALL.to_vec()),
        (account_b.clone(), ALL.to_vec()),
    ]);
    let client = auth.client(memory);
    let grant_b = auth
        .authorize(
            &account_b,
            Selection::new([ref_a]),
            Permission::ReadContacts,
        )
        .unwrap();
    // La referencia de la cuenta A no sirve en la cuenta B, aunque esté seleccionada.
    assert_eq!(
        client.contacts(&grant_b, &account_b, ref_a),
        Err(MailchimpError::UnknownAudience)
    );
    // Y la concesión de B no vale para A.
    assert_eq!(
        client.contacts(&grant_b, &account_a, ref_a),
        Err(MailchimpError::InvalidGrant)
    );

    let grant_a = auth
        .authorize(
            &account_a,
            Selection::new([ref_a]),
            Permission::ReadContacts,
        )
        .unwrap();
    let contacts = client.contacts(&grant_a, &account_a, ref_a).unwrap();
    let debug = format!(
        "{account_a:?}{ref_a:?}{grant_a:?}{auth:?}{client:?}{memory_debug}{contacts:?}{:?}",
        key("clave-sintetica")
    );
    assert!(!debug.contains("id-proveedor-sintetico"));
    assert!(!debug.contains("cuenta-interna-a"));
    assert!(!debug.contains("example.invalid"));
    assert!(!debug.contains("Persona ficticia"));
    assert!(!debug.contains("clave-sintetica"));
}

#[test]
fn debug_hides_campaign_content_and_audience_names() {
    let account_id = account("cuenta-debug");
    let mut memory = MemoryMailchimp::default();
    let selected = memory.add_audience(
        account_id.clone(),
        AudienceSeed {
            provider_id: "id-interno".into(),
            name: "segmento-cliente-sensible".into(),
        },
    );
    let probe = memory.probe();
    let authority = MailchimpAuthority::new([(account_id.clone(), ALL.to_vec())]);
    let client = authority.client(memory);
    let audience_grant = authority
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::ReadAudiences,
        )
        .unwrap();
    let campaign_grant = authority
        .authorize(
            &account_id,
            Selection::new([selected]),
            Permission::DraftCampaigns,
        )
        .unwrap();

    let audience_debug = format!(
        "{:?}",
        client.audiences(&audience_grant, &account_id).unwrap()
    );
    assert!(!audience_debug.contains("segmento-cliente-sensible"));

    let content = DraftContent {
        subject: "asunto-campaña-secreto".into(),
        preview_text: "preview-campaña-secreto".into(),
        from_name: "remitente-campaña-secreto".into(),
        body: "cuerpo-campaña-secreto".into(),
    };
    let content_debug = format!("{content:?}");
    let draft = client
        .create_draft(
            &campaign_grant,
            &account_id,
            selected,
            &key("key-debug"),
            content,
        )
        .unwrap();
    let stored = client
        .draft(&campaign_grant, &account_id, draft.reference)
        .unwrap();
    let campaign_debug = format!("{stored:?}");
    for sentinel in [
        "asunto-campaña-secreto",
        "preview-campaña-secreto",
        "remitente-campaña-secreto",
        "cuerpo-campaña-secreto",
    ] {
        assert!(!content_debug.contains(sentinel));
        assert!(!campaign_debug.contains(sentinel));
    }
    assert_eq!(probe.drafts_created(), 1);
}
