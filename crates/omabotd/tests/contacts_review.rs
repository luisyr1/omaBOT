//! Revisión de contactos CSV para la app (#916): solo lectura, sin dejar rastro del CSV.
#![cfg(target_os = "linux")]

mod support;

use std::path::Path;

use omabot_proto::contacts_report::{ContactClass, ExclusionCause};
use omabot_proto::{ErrorCode, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon};

/// Marca ficticia que no debe quedar en ningún fichero del daemon.
const MARKER: &str = "zz-marca-916@example.com";

fn files_containing(dir: &Path, needle: &[u8], found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_containing(&path, needle, found);
        } else if let Ok(bytes) = std::fs::read(&path)
            && bytes.windows(needle.len()).any(|w| w == needle)
        {
            found.push(path.display().to_string());
        }
    }
}

#[tokio::test]
async fn reviews_contacts_csv_without_storing_or_logging_it() {
    let dir = TempDir::new("contacts-review");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;

    let csv = format!(
        "Correo,Nombre,Empresa,Baja,Permiso\n\
         {MARKER},Ana,Sur,no,si\n\
         {MARKER},Ana,Sur,no,si\n\
         leo@example.com,Leo,Norte,si,si\n"
    );
    let reply = client
        .request(Request::ReviewContactsCsv { csv: csv.into() })
        .await;
    let Reply::ContactsCsvReviewed { review } = reply else {
        panic!("sin revisión: {reply:?}")
    };
    assert_eq!(review.unique_contacts, 2);
    assert_eq!(review.exact_duplicates, 1);
    assert_eq!(review.eligible_contacts, 1);
    assert_eq!(review.rows[1].class, ContactClass::ExactDuplicate);
    assert_eq!(
        review.rows[2].exclusion_cause,
        Some(ExclusionCause::Unsubscribed)
    );
    assert!(review.eligible_csv.contains(MARKER));
    assert!(!review.eligible_csv.contains("leo@example.com"));

    // Un CSV roto se rechaza sin citar celdas.
    let reply = client
        .request(Request::ReviewContactsCsv {
            csv: format!("Correo,Baja\n\"{MARKER},no\n").into(),
        })
        .await;
    let Reply::Error { code, message, .. } = reply else {
        panic!("se esperaba un error: {reply:?}")
    };
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(!message.contains(MARKER), "{message}");

    daemon.stop().await;
    let mut found = Vec::new();
    files_containing(&dir.0, MARKER.as_bytes(), &mut found);
    assert!(found.is_empty(), "el CSV quedó en: {found:?}");
}
