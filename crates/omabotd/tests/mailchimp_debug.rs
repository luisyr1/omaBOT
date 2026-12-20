use omabotd::mailchimp::{
    AccountId, Audience, AudienceSeed, Contact, ContactSeed, DraftContent, MemoryMailchimp,
    SubscriptionStatus,
};

#[test]
fn public_debug_outputs_hide_sensitive_audience_contact_and_campaign_fields() {
    let account = AccountId::new("cuenta-debug").unwrap();
    let mut memory = MemoryMailchimp::default();
    let audience_ref = memory.add_audience(
        account.clone(),
        AudienceSeed {
            provider_id: "audience-internal".into(),
            name: "segmento-cliente-sensible".into(),
        },
    );
    let contact_ref = memory
        .add_contact(
            &account,
            audience_ref,
            ContactSeed {
                provider_id: "contact-internal".into(),
                email: "correo-centinela@example.invalid".into(),
                display_name: "nombre-centinela".into(),
                status: SubscriptionStatus::Cleaned,
            },
        )
        .unwrap();

    let audience = Audience {
        reference: audience_ref,
        name: "segmento-cliente-sensible".into(),
    };
    let contact = Contact {
        reference: contact_ref,
        email: "correo-centinela@example.invalid".into(),
        display_name: "nombre-centinela".into(),
        status: SubscriptionStatus::Cleaned,
    };
    let content = DraftContent {
        subject: "asunto-campaña-secreto".into(),
        preview_text: "preview-campaña-secreto".into(),
        from_name: "remitente-campaña-secreto".into(),
        body: "cuerpo-campaña-secreto".into(),
    };

    let debug = format!("{audience:?}{contact:?}{content:?}");
    for sentinel in [
        "segmento-cliente-sensible",
        "correo-centinela@example.invalid",
        "nombre-centinela",
        "Cleaned",
        "asunto-campaña-secreto",
        "preview-campaña-secreto",
        "remitente-campaña-secreto",
        "cuerpo-campaña-secreto",
    ] {
        assert!(!debug.contains(sentinel), "se filtró {sentinel}");
    }
}
