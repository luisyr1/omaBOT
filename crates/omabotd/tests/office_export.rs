//! Exportación de informes a DOCX y guardado versionado en la Biblioteca.
#![cfg(target_os = "linux")]

mod support;

use base64::Engine as _;
use omabot_proto::{
    Bot, BotSpec, ErrorCode, LibraryFileRef, OfficeReportComment, OfficeReportTemplate,
    OfficeReportTemplateTable, Reply, Request,
};
use std::{fs, process::Command};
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
            comments: Vec::new(),
        })
        .await;
    assert!(matches!(
        invalid,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));

    let export = |markdown: &str, quote: &str| Request::ExportOfficeReportDocx {
        bot_id: bot.id,
        title: "Informe de Café".into(),
        revision: 7,
        markdown: markdown.into(),
        allowed_origins: vec!["https://ejemplo.test".into()],
        comments: vec![OfficeReportComment {
            quote: quote.into(),
            occurrence: 0,
            note: "Mantener esta celda revisada".into(),
            stale: false,
        }],
    };
    let first = client.request(export(
        "## Encabezado largo con acentos y detalle\n\n| Concepto | Importe |\n|---|---:|\n| Café | 1.234,56 € |\n\nDato [^1].\n\n[^1]: https://ejemplo.test/fuente",
        "Café",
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

    let stale = client
        .request(Request::ExportOfficeReportDocx {
            bot_id: bot.id,
            title: "Informe de Café".into(),
            revision: 7,
            markdown: "El contenido ya cambió".into(),
            allowed_origins: Vec::new(),
            comments: vec![OfficeReportComment {
                quote: "Café".into(),
                occurrence: 0,
                note: "Comentario huérfano".into(),
                stale: false,
            }],
        })
        .await;
    assert!(matches!(
        stale,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));

    let hidden_anchor = client
        .request(Request::ExportOfficeReportDocx {
            bot_id: bot.id,
            title: "Informe de Café".into(),
            revision: 7,
            markdown: "Texto visible.\n\n<!-- ancla privada -->".into(),
            allowed_origins: Vec::new(),
            comments: vec![OfficeReportComment {
                quote: "ancla privada".into(),
                occurrence: 0,
                note: "No debe filtrarse al documento".into(),
                stale: false,
            }],
        })
        .await;
    assert!(matches!(
        hidden_anchor,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));

    let second = client
        .request(export(
            "## Nueva revisión\n\nContenido actualizado.",
            "Contenido",
        ))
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
async fn exports_pdf_with_sanitized_spanish_text_and_saves_new_library_versions() {
    let dir = TempDir::new("office-pdf-export");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;
    let export = || {
        Request::ExportOfficeReportPdf {
        bot_id: bot.id,
        title: "Informe de Café".into(),
        revision: 3,
        markdown: "## Resumen\n\n| Concepto | Importe |\n|---|---:|\n| Café | 1.234,56 € |\n\nLa revisión señala acción y año [^1].\n\n[^1]: https://ejemplo.test/fuente".into(),
        allowed_origins: vec!["https://ejemplo.test".into()],
        comments: vec![OfficeReportComment {
            quote: "acción y año".into(),
            occurrence: 0,
            note: "Este comentario no debe salir en el PDF".into(),
            stale: true,
        }],
    }
    };
    let Reply::OfficeReportPdfSaved {
        file: LibraryFileRef::Workspace { path: first_path },
        warnings,
        ..
    } = client.request(export()).await
    else {
        panic!("no se guardó el PDF")
    };
    assert!(warnings.iter().any(|warning| warning.contains("Helvetica")));
    let first_bytes = read_all(&mut client, bot.id, first_path.clone()).await;
    assert!(first_bytes.starts_with(b"%PDF-"));
    let extracted = printpdf::PdfDocument::parse(
        &first_bytes,
        &printpdf::PdfParseOptions::default(),
        &mut Vec::new(),
    )
    .unwrap()
    .extract_text()
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    for text in [
        "Informe de Café",
        "Concepto",
        "acción y año",
        "[1] https://ejemplo.test/fuente",
    ] {
        assert!(extracted.contains(text), "falta {text:?} en {extracted:?}");
    }
    assert!(!extracted.contains("Este comentario no debe salir en el PDF"));
    assert!(!extracted.contains("Comentarios de revisión"));

    let Reply::OfficeReportPdfSaved {
        file: LibraryFileRef::Workspace { path: second_path },
        ..
    } = client.request(export()).await
    else {
        panic!("no se guardó la versión PDF nueva")
    };
    assert_ne!(first_path, second_path);
    assert_eq!(read_all(&mut client, bot.id, first_path).await, first_bytes);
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
            .filter(|file| file.name.ends_with(".pdf"))
            .count(),
        2
    );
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

#[tokio::test]
#[ignore = "Requiere LibreOffice y pdftotext en PATH"]
async fn libreoffice_recalculates_metrics_in_the_generated_xlsx() {
    let dir = TempDir::new("xlsx-recalc");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;
    let output = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();

    let Reply::CsvXlsxSaved {
        file: LibraryFileRef::Workspace { path },
        ..
    } = client
        .request(Request::ExportCsvXlsx {
            bot_id: bot.id,
            title: "Campaña sintética".into(),
            csv: "Impresiones,Clics,Conversiones,Gasto,Ingresos\n1000,40,4,80,240\n".into(),
        })
        .await
    else {
        panic!("no se generó el XLSX de prueba")
    };
    let input = output.path().join("campana.xlsx");
    fs::write(&input, read_all(&mut client, bot.id, path).await).unwrap();

    let convert_pdf = |file: &std::path::Path| {
        Command::new("libreoffice")
            .arg("--headless")
            .arg(format!(
                "-env:UserInstallation=file://{}",
                profile.path().display()
            ))
            .arg("--convert-to")
            .arg("pdf")
            .arg("--outdir")
            .arg(output.path())
            .arg(file)
            .output()
            .unwrap()
    };
    let converted = convert_pdf(&input);
    assert!(
        converted.status.success(),
        "{}",
        String::from_utf8_lossy(&converted.stderr)
    );
    let first_text = Command::new("pdftotext")
        .arg(output.path().join("campana.pdf"))
        .arg("-")
        .output()
        .unwrap();
    assert!(first_text.status.success());
    let first_text = String::from_utf8_lossy(&first_text.stdout).replace(',', ".");
    assert!(
        first_text.contains("4.00%"),
        "CTR no recalculado: {first_text}"
    );
    assert!(first_text.contains("20.00 €"), "CPA esperado: {first_text}");
    assert!(first_text.contains("3.00x"), "ROAS esperado: {first_text}");

    // Edición mediante LibreOffice UNO: se modifica Gasto (Origen!D2) en el mismo libro.
    let script = output.path().join("editar_gasto.py");
    fs::write(&script, format!(
        "import time, uno\nfrom com.sun.star.beans import PropertyValue\nfrom com.sun.star.connection import NoConnectException\nlocal_ctx = uno.getComponentContext()\nresolver = local_ctx.ServiceManager.createInstanceWithContext('com.sun.star.bridge.UnoUrlResolver', local_ctx)\nfor _ in range(100):\n try:\n  ctx = resolver.resolve('uno:socket,host=localhost,port=2002;urp;StarOffice.ComponentContext'); break\n except NoConnectException: time.sleep(0.1)\nsmgr = ctx.ServiceManager\ndesktop = smgr.createInstanceWithContext('com.sun.star.frame.Desktop', ctx)\ndef prop(n,v):\n p=PropertyValue(); p.Name=n; p.Value=v; return p\ndoc = desktop.loadComponentFromURL(uno.systemPathToFileUrl({:?}), '_blank', 0, (prop('Hidden', True),))\ndoc.Sheets.getByName('Origen').getCellRangeByName('D2').Value = 100\ndoc.calculateAll()\ndoc.store()\ndoc.close(True)\n", input.to_string_lossy()
    )).unwrap();
    fs::remove_file(output.path().join("campana.pdf")).unwrap();
    let mut listener = Command::new("libreoffice")
        .arg("--headless")
        .arg(format!(
            "-env:UserInstallation=file://{}",
            profile.path().display()
        ))
        .arg("--accept=socket,host=localhost,port=2002;urp;StarOffice.ServiceManager")
        .arg("--norestore")
        .arg("--nodefault")
        .spawn()
        .unwrap();
    let edited = Command::new("python3").arg(&script).status().unwrap();
    assert!(
        edited.success(),
        "LibreOffice no pudo editar Gasto en el XLSX"
    );
    let _ = listener.kill();
    let _ = listener.wait();
    let converted = convert_pdf(&input);
    assert!(
        converted.status.success(),
        "{}",
        String::from_utf8_lossy(&converted.stderr)
    );
    let text = Command::new("pdftotext")
        .arg(output.path().join("campana.pdf"))
        .arg("-")
        .output()
        .unwrap();
    assert!(text.status.success());
    let text = String::from_utf8_lossy(&text.stdout).replace(',', ".");
    assert!(text.contains("4.00%"), "CTR no recalculado: {text}");
    assert!(text.contains("25.00 €"), "CPA esperado: {text}");
    assert!(text.contains("2.40x"), "ROAS esperado: {text}");
    daemon.stop().await;
}

fn report_template() -> OfficeReportTemplate {
    OfficeReportTemplate {
        sections: vec!["Resumen".into(), "Datos".into(), "Conclusiones".into()],
        table: Some(OfficeReportTemplateTable {
            section: 1,
            headers: vec!["Concepto".into(), "Valor".into()],
        }),
        footer: "Documento interno de prueba.".into(),
    }
}

async fn report_files(client: &mut Client, bot_id: omabot_proto::BotId) -> Vec<String> {
    let Reply::BotLibrary { library } = client.request(Request::ListBotLibrary { bot_id }).await
    else {
        panic!("no se listó la Biblioteca")
    };
    let mut names: Vec<_> = library
        .files
        .into_iter()
        .map(|file| file.name)
        .filter(|name| name.ends_with(".docx") || name.ends_with(".pdf"))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn template_export_saves_docx_and_pdf_from_one_snapshot_and_rejects_or_rolls_back() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDir::new("office-template-export");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;
    let mut source = String::from(
        "Contexto previo.\n\n## Encabezado largo con acentos: extraordinariamente detallado para probar el ajuste de línea\n\n| Concepto | Importe |\n|---|---:|\n",
    );
    for row in 0..60 {
        source.push_str(&format!("| Café {row} | 1.234,56 € |\n"));
    }
    source.push_str(
        "\nCitas [^1], [^2] y [^3]. Cita excluida [^4].\n\n[^1]: https://ejemplo.test/uno\n[^2]: https://ejemplo.test/dos\n[^3]: https://ejemplo.test/tres\n[^4]: https://otro.test/no",
    );
    let export = |title: &str, revision: u32, template: OfficeReportTemplate| {
        Request::ExportOfficeReportTemplate {
            bot_id: bot.id,
            title: title.into(),
            revision,
            markdown: source.clone(),
            allowed_origins: vec!["https://ejemplo.test".into()],
            template,
        }
    };

    // Entradas inválidas: se rechazan antes de escribir nada.
    let invalid = [
        export("   ", 1, report_template()),
        export("Informe", 0, report_template()),
        export(
            "Informe",
            1,
            OfficeReportTemplate {
                sections: vec!["Ver https://remoto.test/logo.png".into()],
                table: None,
                ..report_template()
            },
        ),
        export(
            "Informe",
            1,
            OfficeReportTemplate {
                footer: "Contacto: persona@ejemplo.test".into(),
                ..report_template()
            },
        ),
        export(
            "Informe",
            1,
            OfficeReportTemplate {
                footer: "Copia en /home/usuario/informes".into(),
                ..report_template()
            },
        ),
        export(
            "Informe",
            1,
            OfficeReportTemplate {
                table: Some(OfficeReportTemplateTable {
                    section: u32::MAX,
                    headers: vec!["A".into()],
                }),
                ..report_template()
            },
        ),
    ];
    for request in invalid {
        let reply = client.request(request.clone()).await;
        assert!(
            matches!(
                reply,
                Reply::Error {
                    code: ErrorCode::BadRequest,
                    ..
                }
            ),
            "{request:?} → {reply:?}"
        );
    }
    assert_eq!(
        report_files(&mut client, bot.id).await,
        Vec::<String>::new()
    );

    // Resultado: DOCX y PDF de la misma revisión, contenido y citas permitidas.
    let reply = client
        .request(export("Informe de Café", 4, report_template()))
        .await;
    let Reply::OfficeReportTemplateSaved {
        docx: LibraryFileRef::Workspace { path: docx_path },
        pdf: Some(LibraryFileRef::Workspace { path: pdf_path }),
        warnings,
    } = reply
    else {
        panic!("no se guardó el par con plantilla: {reply:?}")
    };
    assert_eq!(docx_path, "informe-de-cafe-revision-4.docx");
    assert_eq!(pdf_path, "informe-de-cafe-revision-4.pdf");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("cita con origen no permitido")),
        "{warnings:?}"
    );
    let docx = read_all(&mut client, bot.id, docx_path).await;
    let pdf = read_all(&mut client, bot.id, pdf_path).await;
    assert!(docx.starts_with(b"PK\x03\x04"));
    assert!(pdf.starts_with(b"%PDF-"));
    let docx_text = String::from_utf8_lossy(&docx);
    let pdf_pages =
        printpdf::PdfDocument::parse(&pdf, &printpdf::PdfParseOptions::default(), &mut Vec::new())
            .unwrap()
            .extract_text();
    let pdf_text = pdf_pages
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "Informe de Café — revisión 4",
        "Encabezado largo con acentos",
        "Citas [1], [2] y [3]",
        "Documento interno de prueba.",
        "https://ejemplo.test/uno",
        "https://ejemplo.test/dos",
        "https://ejemplo.test/tres",
    ] {
        assert!(docx_text.contains(text), "falta {text:?} en DOCX");
        assert!(pdf_text.contains(text), "falta {text:?} en PDF: {pdf_text}");
    }
    let find_label = |text: &str, label: &str| {
        text.match_indices(label)
            .find(|(index, _)| {
                text[*index + label.len()..]
                    .chars()
                    .next()
                    .is_none_or(|character| !character.is_ascii_digit())
            })
            .map(|(index, _)| index)
    };
    for row in 0..60 {
        let label = format!("Café {row}");
        let next_label = format!("Café {}", row + 1);
        let docx_start =
            find_label(&docx_text, &label).unwrap_or_else(|| panic!("falta {label:?} en DOCX"));
        let docx_end = if row < 59 {
            find_label(&docx_text[docx_start..], &next_label)
                .map(|offset| docx_start + offset)
                .unwrap_or_else(|| panic!("falta {next_label:?} después de {label:?} en DOCX"))
        } else {
            docx_text.len()
        };
        assert!(
            docx_text[docx_start..docx_end].contains("1.234,56 €"),
            "falta el importe de {label:?} en DOCX"
        );

        let pdf_start =
            find_label(&pdf_text, &label).unwrap_or_else(|| panic!("falta {label:?} en PDF"));
        let pdf_end = if row < 59 {
            find_label(&pdf_text[pdf_start..], &next_label)
                .map(|offset| pdf_start + offset)
                .unwrap_or_else(|| panic!("falta {next_label:?} después de {label:?} en PDF"))
        } else {
            pdf_text.len()
        };
        assert!(
            pdf_text[pdf_start..pdf_end].contains("1.234,56 €"),
            "falta el importe de {label:?} en PDF"
        );
    }
    assert!(docx_text.contains("ejemplo.test/uno"));
    assert!(docx_text.contains("ejemplo.test/dos"));
    assert!(docx_text.contains("ejemplo.test/tres"));
    assert!(!docx_text.contains("otro.test"));
    assert!(!pdf_text.contains("otro.test"));
    assert!(pdf_pages.len() >= 2, "el PDF debe tener dos páginas");
    let first_table_row = "Café 0";
    let last_table_row = "Café 59";
    let first_page = pdf_pages
        .iter()
        .position(|page| page.iter().any(|text| text.contains(first_table_row)))
        .expect("la primera fila debe aparecer en el PDF");
    let last_page = pdf_pages
        .iter()
        .position(|page| page.iter().any(|text| text.contains(last_table_row)))
        .expect("la última fila debe aparecer en el PDF");
    assert!(
        first_page < last_page,
        "la tabla debe continuar en otra página: primera fila en {first_page}, última en {last_page}"
    );
    let saved = report_files(&mut client, bot.id).await;
    assert_eq!(
        saved,
        [
            "informe-de-cafe-revision-4.docx",
            "informe-de-cafe-revision-4.pdf"
        ]
    );

    // Fallo de escritura: error interno, sin artefactos nuevos ni cambios en los anteriores.
    let workspace = daemon.cfg.data_dir.join("bots").join(bot.id.to_string());
    let original = std::fs::metadata(&workspace).unwrap().permissions();
    std::fs::set_permissions(&workspace, std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = client
        .request(export("Informe de Café", 4, report_template()))
        .await;
    std::fs::set_permissions(&workspace, original).unwrap();
    assert!(
        matches!(
            failed,
            Reply::Error {
                code: ErrorCode::Internal,
                ..
            }
        ),
        "{failed:?}"
    );
    assert_eq!(report_files(&mut client, bot.id).await, saved);
    assert_eq!(
        read_all(
            &mut client,
            bot.id,
            "informe-de-cafe-revision-4.docx".into()
        )
        .await,
        docx
    );
    daemon.stop().await;
}
