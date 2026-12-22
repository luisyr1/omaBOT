//! Exportación PPTX integrada con el ZIP común y versiones de Biblioteca.
#![cfg(target_os = "linux")]

mod support;

use base64::Engine as _;
use omabot_proto::{
    Bot, BotSpec, LibraryFileRef, PptxPresentation, PptxResultValue, Reply, Request,
};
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
        let Reply::BotLibraryFileData { data, eof, .. } = client
            .request(Request::ReadBotLibraryFile {
                bot_id,
                file: LibraryFileRef::Workspace { path: path.clone() },
                offset,
            })
            .await
        else {
            panic!("no se pudo leer el PPTX")
        };
        let part = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        offset += part.len() as u64;
        result.extend(part);
        if eof {
            return result;
        }
    }
}

fn presentation(objective: &str) -> PptxPresentation {
    PptxPresentation {
        title: "Resultados ficticios".into(),
        objective: objective.into(),
        results: vec![
            PptxResultValue {
                label: "Conversión".into(),
                value: Some("12,5".into()),
                unit: Some("%".into()),
                source: "conjunto de prueba".into(),
                period: "mayo de 2026".into(),
            },
            PptxResultValue {
                label: "Coste ficticio".into(),
                value: Some("8,25".into()),
                unit: Some("€".into()),
                source: "conjunto de prueba".into(),
                period: "mayo de 2026".into(),
            },
        ],
        explanation: "Muestra ficticia".into(),
        proposals: vec!["Validar".into()],
        decision: "Aprobar".into(),
        assumptions: vec!["Misma atribución".into()],
    }
}

fn stored_entry<'a>(bytes: &'a [u8], wanted: &str) -> &'a [u8] {
    let mut offset = 0;
    while bytes.get(offset..offset + 4) == Some(b"PK\x03\x04") {
        let name_len =
            u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
        let name_start = offset + 30;
        let data_start = name_start + name_len + extra_len;
        if &bytes[name_start..name_start + name_len] == wanted.as_bytes() {
            return &bytes[data_start..data_start + size];
        }
        offset = data_start + size;
    }
    panic!("no se encontró la parte ZIP {wanted}")
}

fn assert_stored_zip_integrity(bytes: &[u8]) {
    let mut offset = 0;
    let mut files = 0;
    while bytes.get(offset..offset + 4) == Some(b"PK\x03\x04") {
        let name_len =
            u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
        let expected_crc = u32::from_le_bytes(bytes[offset + 14..offset + 18].try_into().unwrap());
        let data_start = offset + 30 + name_len + extra_len;
        let data = &bytes[data_start..data_start + size];
        assert_eq!(crc32(data), expected_crc);
        offset = data_start + size;
        files += 1;
    }
    assert!(files > 0);
    assert_eq!(bytes.get(offset..offset + 4), Some(&b"PK\x01\x02"[..]));
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[tokio::test]
async fn exporta_pptx_valido_a_biblioteca_y_conserva_versiones_anteriores() {
    let dir = TempDir::new("pptx-export");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;

    let request = |objective: &str| Request::ExportPptx {
        bot_id: bot.id,
        presentation: presentation(objective),
        order: Vec::new(),
    };
    let Reply::PptxSaved {
        name: first_name,
        file: LibraryFileRef::Workspace { path: first_path },
        ..
    } = client.request(request("Primera versión")).await
    else {
        panic!("no se guardó el PPTX")
    };
    let first = read_all(&mut client, bot.id, first_path).await;
    assert!(first.starts_with(b"PK\x03\x04"));
    assert_stored_zip_integrity(&first);
    let chart = String::from_utf8(stored_entry(&first, "ppt/charts/chart1.xml").to_vec()).unwrap();
    assert!(chart.contains("<c:chartSpace"));
    assert!(chart.contains("<c:v>Conversión</c:v>"));
    assert!(chart.contains("<c:v>Coste ficticio</c:v>"));
    assert!(chart.contains("<c:v>12.5</c:v>"));
    assert!(chart.contains("<c:v>8.25</c:v>"));
    assert!(chart.contains("r:id=\"rId1\""));
    let results_slide =
        String::from_utf8(stored_entry(&first, "ppt/slides/slide2.xml").to_vec()).unwrap();
    assert!(results_slide.contains("<p:graphicFrame>"));
    assert!(results_slide.contains("r:id=\"rId3\""));
    let slide_rels =
        String::from_utf8(stored_entry(&first, "ppt/slides/_rels/slide2.xml.rels").to_vec())
            .unwrap();
    assert!(slide_rels.contains("Target=\"../charts/chart1.xml\""));
    let workbook = stored_entry(&first, "ppt/embeddings/workbook.xlsx");
    assert!(workbook.starts_with(b"PK\x03\x04"));
    assert!(
        workbook
            .windows(b"xl/worksheets/sheet1.xml".len())
            .any(|w| w == b"xl/worksheets/sheet1.xml")
    );
    assert!(
        workbook
            .windows(b"Conversi\xC3\xB3n".len())
            .any(|w| w == b"Conversi\xC3\xB3n")
    );
    assert!(
        workbook
            .windows(b"<v>12.5</v>".len())
            .any(|w| w == b"<v>12.5</v>")
    );
    assert!(
        first
            .windows(b"ppt/presentation.xml".len())
            .any(|window| window == b"ppt/presentation.xml")
    );
    let first_marker = "Primera versión".as_bytes();
    assert!(
        first
            .windows(first_marker.len())
            .any(|window| window == first_marker)
    );

    let Reply::PptxSaved {
        name: second_name,
        file: LibraryFileRef::Workspace { path: second_path },
        ..
    } = client.request(request("Segunda versión")).await
    else {
        panic!("no se guardó la segunda versión")
    };
    assert_ne!(first_name, second_name);
    assert!(second_name.ends_with("-v2.pptx"));
    assert_eq!(read_all(&mut client, bot.id, first_name).await, first);
    let second = read_all(&mut client, bot.id, second_path).await;
    let second_marker = "Segunda versión".as_bytes();
    assert!(
        second
            .windows(second_marker.len())
            .any(|window| window == second_marker)
    );
}

#[tokio::test]
async fn ajusta_titulos_largos_y_conserva_acentos_y_valores_ausentes() {
    let dir = TempDir::new("pptx-titulo-largo");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = create_bot(&mut client).await;
    let mut deck = presentation("Objetivo ficticio");
    deck.title = "Á".repeat(100);
    deck.results[0].value = None;
    deck.results[0].unit = Some("%".into());

    let Reply::PptxSaved {
        file: LibraryFileRef::Workspace { path },
        ..
    } = client
        .request(Request::ExportPptx {
            bot_id: bot.id,
            presentation: deck,
            order: Vec::new(),
        })
        .await
    else {
        panic!("no se guardó el PPTX")
    };
    let bytes = read_all(&mut client, bot.id, path).await;
    let title_slide =
        String::from_utf8(stored_entry(&bytes, "ppt/slides/slide1.xml").to_vec()).unwrap();
    assert!(title_slide.contains("ÁÁÁ"));
    assert!(title_slide.contains("sz=\"2400\""));
    assert!(title_slide.contains("x=\"610000\" y=\"350000\""));
    assert!(title_slide.contains("cx=\"10972800\" cy=\"1100000\""));
    assert!(title_slide.contains("x=\"760000\" y=\"1900000\""));

    let results_slide =
        String::from_utf8(stored_entry(&bytes, "ppt/slides/slide2.xml").to_vec()).unwrap();
    assert!(results_slide.contains("Sin dato"));
    assert!(!results_slide.contains("Sin dato %"));
    assert!(results_slide.contains("Conversión"));
}
