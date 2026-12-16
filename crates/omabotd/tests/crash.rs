//! Un pánico provocado deja un informe local redactado y sin la ruta de casa (#27). En su
//! propio binario de tests: el hook de pánico es global al proceso.

#[test]
fn provoked_panic_writes_a_redacted_report() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("crashes");
    omabotd::crash::install_in(dir.clone());

    // Token falso partido para que no parezca uno de verdad en el repo.
    let fake = concat!("ghp_", "0123456789abcdefghij", "KLMNOPQRSTUV");
    let home = std::env::var("HOME").unwrap_or_default();
    let message = format!("fallo de prueba con {fake} en {home}/proyecto-de-prueba");
    let joined = std::thread::Builder::new()
        .name("hilo-de-prueba".into())
        .spawn(move || panic!("{message}"))
        .unwrap()
        .join();
    assert!(joined.is_err());

    let reports = omabotd::crash::list_reports(&dir).unwrap();
    assert_eq!(reports.len(), 1);
    let text = std::fs::read_to_string(&reports[0]).unwrap();
    assert!(text.contains("fallo de prueba con [redactado]"), "{text}");
    assert!(text.contains("hilo-de-prueba"));
    assert!(text.contains(omabotd::DAEMON_VERSION));
    assert!(text.contains("## Traza"));
    assert!(!text.contains(fake));
    if home.len() > 1 {
        assert!(text.contains("~/proyecto-de-prueba"), "{text}");
        assert!(!text.contains(&format!("{home}/")));
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&reports[0]).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
