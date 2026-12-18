//! Exportación de informes a DOCX y guardado versionado en la Biblioteca.
#![cfg(target_os = "linux")]

mod support;

use base64::Engine as _;
use omabot_proto::{Bot, BotSpec, ErrorCode, LibraryFileRef, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon};

async fn create_bot(client: &mut Client) -> Bot {
    let Reply::Bot { bot } = client
        .request(Request::CreateBot(BotSpec::new("Escriba")))
        .await
    else {
        panic!("no se pudo crear el bot")
    };
    bot
}

async fn read_all(client: &mut Client, bot_id: omabot_proto::BotId, path: String) -> Vec<u8> {
    let mut result = Vec::new();
    let mut offset = 0;
    loop {
        let Reply::BotLibraryFileData {
            data, eof, size, ..
        } = client
            .request(Request::ReadBotLibraryFile {
                bot_id,
                file: LibraryFileRef::Workspace { path: path.clone() },
                offset,
            })
            .await
        else {
            panic!("no se pudo leer el DOCX")
        };
        let part = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        offset += part.len() as u64;
        result.extend(part);
        assert!(offset <= size);
        if eof {
            assert_eq!(offset, size);
            return result;
        }
    }
}

#[tokio::test]
async fn exports_docx_into_library_versions_regeneration_and_leaves_no_partial_on_error() {
    let dir = TempDir::new("office-export");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;

    let invalid = client
        .request(Request::ExportOfficeReportDocx {
            bot_id: bot.id,
            title: "   ".into(),
            revision: 1,
            markdown: "No se debe guardar".into(),
            allowed_origins: Vec::new(),
        })
        .await;
    assert!(matches!(
        invalid,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));

    let export = |markdown: &str| Request::ExportOfficeReportDocx {
        bot_id: bot.id,
        title: "Informe de Café".into(),
        revision: 7,
        markdown: markdown.into(),
        allowed_origins: vec!["https://ejemplo.test".into()],
    };
    let first = client.request(export(
        "## Encabezado largo con acentos y detalle\n\n| Concepto | Importe |\n|---|---:|\n| Café | 1.234,56 € |\n\nDato [^1].\n\n[^1]: https://ejemplo.test/fuente",
    )).await;
    let Reply::OfficeReportDocxSaved {
        file: LibraryFileRef::Workspace { path: first_path },
        warnings,
        ..
    } = first
    else {
        panic!("no se guardó el DOCX: {first:?}")
    };
    assert!(warnings.iter().any(|warning| warning.contains("fuentes")));
    let first_bytes = read_all(&mut client, bot.id, first_path.clone()).await;
    assert!(first_bytes.starts_with(b"PK\x03\x04"));

    let second = client
        .request(export("## Nueva revisión\n\nContenido actualizado."))
        .await;
    let Reply::OfficeReportDocxSaved {
        file: LibraryFileRef::Workspace { path: second_path },
        warnings: second_warnings,
        ..
    } = second
    else {
        panic!("no se guardó la regeneración: {second:?}")
    };
    assert_ne!(first_path, second_path);
    assert!(
        second_warnings
            .iter()
            .any(|warning| warning.contains("cambiaron"))
    );
    assert_eq!(read_all(&mut client, bot.id, first_path).await, first_bytes);
    let library = client
        .request(Request::ListBotLibrary { bot_id: bot.id })
        .await;
    let Reply::BotLibrary { library } = library else {
        panic!("no se listó la Biblioteca")
    };
    let reports: Vec<_> = library
        .files
        .iter()
        .filter(|file| file.name.ends_with(".docx"))
        .collect();
    assert_eq!(reports.len(), 2);
    daemon.stop().await;
}

#[tokio::test]
async fn exports_csv_as_inert_xlsx_and_saves_each_export_as_a_library_version() {
    let dir = TempDir::new("xlsx-export");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;
    let export = || {
        Request::ExportCsvXlsx {
        bot_id: bot.id,
        title: "Datos de campaña".into(),
        csv: "Impresiones,Clics,Conversiones,Gasto,Ingresos,Nota\n1000,40,4,80,240,\"=HYPERLINK(\"\"x\"\")\"\n".into(),
    }
    };
    let first = client.request(export()).await;
    let Reply::CsvXlsxSaved {
        file: LibraryFileRef::Workspace { path: first_path },
        size,
        ..
    } = first
    else {
        panic!("no se guardó el XLSX: {first:?}")
    };
    let first_bytes = read_all(&mut client, bot.id, first_path.clone()).await;
    assert_eq!(first_bytes.len() as u64, size);
    assert!(first_bytes.starts_with(b"PK\x03\x04"));
    let zip_contents = String::from_utf8_lossy(&first_bytes);
    assert!(zip_contents.contains("xl/workbook.xml"));
    assert!(zip_contents.contains("name=\"Resumen\""));
    assert!(zip_contents.contains("SUM('Origen'!D2:D2)"));
    assert!(zip_contents.contains("=HYPERLINK"));
    assert!(!zip_contents.contains("<f>=HYPERLINK"));

    let second = client.request(export()).await;
    let Reply::CsvXlsxSaved {
        file: LibraryFileRef::Workspace { path: second_path },
        ..
    } = second
    else {
        panic!("no se guardó la segunda versión XLSX: {second:?}")
    };
    assert_ne!(first_path, second_path);
    assert_eq!(
        read_all(&mut client, bot.id, first_path.clone()).await,
        first_bytes
    );
    let Reply::BotLibrary { library } = client
        .request(Request::ListBotLibrary { bot_id: bot.id })
        .await
    else {
        panic!("no se listó la Biblioteca")
    };
    assert_eq!(
        library
            .files
            .iter()
            .filter(|file| file.name.ends_with(".xlsx"))
            .count(),
        2
    );
    daemon.stop().await;
}
