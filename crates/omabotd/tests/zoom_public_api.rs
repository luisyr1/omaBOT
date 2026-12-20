use omabotd::zoom::{MemoryZoom, Permissions, ZoomError};

#[test]
fn external_consumer_can_emit_reference_and_select_synthetic_meeting() {
    let mut zoom = MemoryZoom::default();
    let seed = zoom.add_meeting("account-a", "Planificación", "2030-01-02T10:00:00Z", 30);

    let selection = zoom
        .select("account-a", [seed])
        .expect("el doble acepta la reunión sintética");
    let reference = selection.references()[0].clone();
    let metadata = zoom
        .list(
            &selection,
            Permissions {
                list_meetings: true,
            },
        )
        .expect("la reunión sintética está autorizada");

    assert_eq!(metadata.len(), 1);
    assert_eq!(metadata[0].reference, reference);
    assert_eq!(metadata[0].topic, "Planificación");
    assert!(!format!("{metadata:?}").contains(reference.as_str()));
}

#[test]
fn rejects_seed_from_another_double_or_account_and_reference_from_another_selection() {
    let mut issuer = MemoryZoom::default();
    let seed = issuer.add_meeting("account-a", "Reunión sintética", "2030-01-02T10:00:00Z", 30);

    let mut other_double = MemoryZoom::default();
    assert_eq!(
        other_double.select("account-a", [seed.clone()]),
        Err(ZoomError::InvalidReference)
    );
    assert_eq!(
        issuer.select("account-b", [seed.clone()]),
        Err(ZoomError::InvalidReference)
    );

    let first_selection = issuer.select("account-a", [seed.clone()]).unwrap();
    let first_reference = first_selection.references()[0].clone();
    let second_selection = issuer.select("account-a", [seed]).unwrap();
    assert_eq!(
        issuer.validate_reference(
            &second_selection,
            &first_reference,
            Permissions {
                list_meetings: true,
            },
        ),
        Err(ZoomError::InvalidReference)
    );
}
