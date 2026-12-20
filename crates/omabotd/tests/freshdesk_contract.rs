use omabotd::freshdesk::{
    ConversationPart, FreshdeskAuthorizer, FreshdeskDoubleBuilder, FreshdeskError, FreshdeskReader,
    Permission,
};

#[test]
fn consumer_externo_solo_puede_leer_con_concesion_emitida() {
    let mut setup = FreshdeskDoubleBuilder::new();
    setup.insert_ticket(
        "cuenta-ficticia",
        "seleccion-ficticia",
        "provider-id-interno",
        vec![ConversationPart::RequesterMessage {
            text: "solicitud ficticia".into(),
        }],
    );
    // El consumidor solo recibe el doble construido; no puede sembrar tickets ni ámbitos.
    let store = setup.build();
    let grant = store
        .authorize(
            "cuenta-ficticia",
            "seleccion-ficticia",
            Permission::ReadTickets,
        )
        .unwrap();
    let tickets = store.list(&grant).unwrap();
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0].service_deadline, None);
    assert_eq!(
        store.conversation(&grant, &tickets[0].reference).unwrap(),
        tickets[0].parts
    );
    assert!(!format!("{:?}", tickets[0]).contains("provider-id-interno"));
}

#[test]
fn consumidor_externo_no_puede_ampliar_ambitos_ni_autorizarlos() {
    let mut setup = FreshdeskDoubleBuilder::new();
    setup.insert_ticket(
        "cuenta-ficticia",
        "seleccion-ficticia",
        "provider-id-interno",
        vec![ConversationPart::PrivateNote {
            text: "nota ficticia".into(),
        }],
    );
    // El consumidor no puede registrar ámbitos: el doble que recibe no tiene métodos para ello.
    let store = setup.build();
    // Cuenta y selección no concedidas: no genera concesión, ni siquiera tras pedirlo.
    assert_eq!(
        store.authorize(
            "cuenta-ajena",
            "seleccion-ficticia",
            Permission::ReadTickets
        ),
        Err(FreshdeskError::GrantRejected)
    );
    assert_eq!(
        store.authorize(
            "cuenta-ficticia",
            "seleccion-ajena",
            Permission::ReadTickets
        ),
        Err(FreshdeskError::GrantRejected)
    );
    assert_eq!(
        store.authorize("cuenta-ajena", "seleccion-ajena", Permission::ReadTickets),
        Err(FreshdeskError::GrantRejected)
    );
    // El rechazo no tiene efectos: la cuenta registrada sigue leyendo solo sus tickets.
    let grant = store
        .authorize(
            "cuenta-ficticia",
            "seleccion-ficticia",
            Permission::ReadTickets,
        )
        .unwrap();
    assert_eq!(store.list(&grant).unwrap().len(), 1);
}
