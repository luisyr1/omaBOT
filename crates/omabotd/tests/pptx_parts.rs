#[path = "../src/hub/pptx.rs"]
mod pptx;

use pptx::{Presentation, ResultValue, SlideKind, build_parts, numeric_result};

fn sample() -> Presentation {
    Presentation {
        title: "Evolución de la campaña: un título deliberadamente largo para comprobar ajuste"
            .into(),
        objective: "Evaluar resultados ficticios de mayo".into(),
        results: vec![
            ResultValue {
                label: "Conversión".into(),
                value: Some("12,5".into()),
                unit: Some("%".into()),
                source: "conjunto ficticio A".into(),
                period: "mayo de 2026".into(),
            },
            ResultValue {
                label: "Coste ficticio".into(),
                value: Some("8,25".into()),
                unit: Some("€".into()),
                source: "conjunto ficticio A".into(),
                period: "mayo de 2026".into(),
            },
            ResultValue {
                label: "Coste sin dato".into(),
                value: None,
                unit: Some("€".into()),
                source: "conjunto ficticio A".into(),
                period: "mayo de 2026".into(),
            },
        ],
        explanation: "La variación observada no prueba causalidad.".into(),
        proposals: vec!["Repetir la muestra".into(), "Validar la hipótesis".into()],
        decision: "Aprobar una prueba de dos semanas".into(),
        assumptions: vec!["Se mantiene la atribución actual".into()],
    }
}

#[test]
fn exporta_cinco_secciones_editables_con_notas_fuentes_y_formato_16_9() {
    let result = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let presentation = String::from_utf8(
        result
            .iter()
            .find(|p| p.0 == "ppt/presentation.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(presentation.contains("cx=\"12192000\" cy=\"6858000\" type=\"screen16x9\""));
    for n in 1..=5 {
        let slide = String::from_utf8(
            result
                .iter()
                .find(|p| p.0 == format!("ppt/slides/slide{n}.xml"))
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        assert!(slide.contains("<p:sp>"));
        assert!(slide.contains("Evolución de la campaña"));
        assert!(!slide.contains("https://"));
        let notes = String::from_utf8(
            result
                .iter()
                .find(|p| p.0 == format!("ppt/notesSlides/notesSlide{n}.xml"))
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        assert!(notes.contains("conjunto ficticio A"));
        assert!(notes.contains("mayo de 2026"));
        assert!(notes.contains("Se mantiene la atribución actual"));
    }
    let results = String::from_utf8(
        result
            .iter()
            .find(|p| p.0 == "ppt/slides/slide2.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(results.contains("Sin dato"));
    assert!(results.contains("12,5 %"));
}

#[test]
fn respeta_el_guion_reordenado_y_escapa_texto_xml() {
    let order = [
        SlideKind::Decision,
        SlideKind::Objective,
        SlideKind::Results,
        SlideKind::Explanation,
        SlideKind::Proposals,
    ];
    let result = build_parts(&sample(), &order).unwrap();
    let first = String::from_utf8(
        result
            .iter()
            .find(|p| p.0 == "ppt/slides/slide1.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(first.contains("Decisión solicitada"));
    let mut escaped = sample();
    escaped.objective = "A < B & C".into();
    let parts = build_parts(&escaped, &SlideKind::DEFAULT_ORDER).unwrap();
    let slide = String::from_utf8(
        parts
            .iter()
            .find(|p| p.0 == "ppt/slides/slide1.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(slide.contains("A &lt; B &amp; C"));
}

#[test]
fn rechaza_guiones_duplicados_o_incompletos() {
    assert!(build_parts(&sample(), &[SlideKind::Objective; 5]).is_err());
    assert!(build_parts(&sample(), &SlideKind::DEFAULT_ORDER[..4]).is_err());
}

#[test]
fn relaciones_de_presentacion_tienen_un_solo_elemento_raiz_cerrado() {
    let parts = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let relationships = String::from_utf8(
        parts
            .iter()
            .find(|part| part.0 == "ppt/_rels/presentation.xml.rels")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert_eq!(relationships.matches("<Relationships ").count(), 1);
    assert_eq!(relationships.matches("</Relationships>").count(), 1);
    assert!(relationships.ends_with("</Relationships>"));
}

#[test]
fn elimina_caracteres_no_permitidos_por_xml_10_sin_perder_acentos() {
    let mut presentation = sample();
    presentation.objective = "A\0B\u{1} y canción".into();
    let parts = build_parts(&presentation, &SlideKind::DEFAULT_ORDER).unwrap();
    let objective = String::from_utf8(
        parts
            .iter()
            .find(|part| part.0 == "ppt/slides/slide1.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(objective.contains("AB y canción"));
    assert!(!objective.contains('\0'));
    assert!(!objective.contains('\u{1}'));
}

#[test]
fn el_grafico_nativo_incluye_datos_y_libro_editable() {
    let parts = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let part = |name: &str| {
        parts
            .iter()
            .find(|(path, _)| path == name)
            .unwrap_or_else(|| panic!("falta la parte {name}"))
    };
    let chart = String::from_utf8(part("ppt/charts/chart1.xml").1.clone()).unwrap();
    assert!(chart.contains("<c:chartSpace"));
    assert!(chart.contains("<c:v>Conversión</c:v>"));
    assert!(chart.contains("<c:v>12.5</c:v>"));
    assert!(chart.contains("<c:v>Coste ficticio</c:v>"));
    let slide = String::from_utf8(part("ppt/slides/slide2.xml").1.clone()).unwrap();
    assert!(slide.contains("<p:graphicFrame>"));
    assert!(slide.contains("r:id=\"rId3\""));
    let rels = String::from_utf8(part("ppt/slides/_rels/slide2.xml.rels").1.clone()).unwrap();
    assert!(rels.contains("Target=\"../charts/chart1.xml\""));
    let chart_rels = String::from_utf8(part("ppt/charts/_rels/chart1.xml.rels").1.clone()).unwrap();
    assert!(chart_rels.contains("Id=\"rId1\""));
    assert!(chart_rels.contains(
        "Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/package\""
    ));
    assert!(chart_rels.contains("Target=\"../embeddings/workbook.xlsx\""));
    assert!(chart.contains("'Datos'!$A$2:$A$4"));
    assert!(chart.contains("'Datos'!$B$2:$B$4"));
    assert!(chart.contains("r:id=\"rId1\""));
    let workbook = &part("ppt/embeddings/workbook.xlsx").1;
    assert!(workbook.starts_with(b"PK\x03\x04"));
    let sheet = String::from_utf8(stored_zip_entry(workbook, "xl/worksheets/sheet1.xml")).unwrap();
    assert!(sheet.contains("<c r=\"B2\"><v>12.5</v></c>"));
    assert!(sheet.contains("<c r=\"B3\"><v>8.25</v></c>"));
    assert!(!sheet.contains("<c r=\"B4\"><v>"));
    assert!(sheet.contains("<c r=\"C2\" t=\"inlineStr\"><is><t>conjunto ficticio A</t></is></c>"));
    assert!(sheet.contains("<c r=\"D2\" t=\"inlineStr\"><is><t>mayo de 2026</t></is></c>"));
    assert!(sheet.contains("<c r=\"C4\" t=\"inlineStr\"><is><t>conjunto ficticio A</t></is></c>"));
    assert!(sheet.contains("<c r=\"D4\" t=\"inlineStr\"><is><t>mayo de 2026</t></is></c>"));
}

#[test]
fn la_diapo_resultados_tiene_una_tabla_unica_con_fuente_y_periodo() {
    let parts = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let results = String::from_utf8(
        parts
            .iter()
            .find(|(path, _)| path == "ppt/slides/slide2.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();

    assert_eq!(results.matches("<a:tbl>").count(), 1);
    assert!(results.contains("<a:t>Métrica</a:t>"));
    assert!(results.contains("<a:t>Valor</a:t>"));
    assert!(results.contains("<a:t>Fuente</a:t>"));
    assert!(results.contains("<a:t>Periodo</a:t>"));
    assert_eq!(results.matches("12,5 %").count(), 1);
    assert_eq!(results.matches("8,25 €").count(), 1);
    assert_eq!(results.matches("<a:t>Sin dato</a:t>").count(), 1);
    assert!(!results.contains("Sin dato €"));
    assert!(results.contains("<a:t>conjunto ficticio A</a:t>"));
    assert!(results.contains("<a:t>mayo de 2026</a:t>"));
    assert_eq!(results.matches("conjunto ficticio A").count(), 3);
    assert_eq!(results.matches("mayo de 2026").count(), 3);
    assert!(!results.contains("Contenido editable"));
    assert!(!results.contains("Dato editable"));
    assert!(results.contains("y=\"1800000\""));
    assert!(results.contains("cy=\"1360000\""));
    assert!(results.contains("y=\"4500000\""));
}

#[test]
fn el_grafico_queda_bajo_la_tabla_en_su_altura_maxima() {
    let mut presentation = sample();
    presentation.results = (0..8)
        .map(|index| ResultValue {
            label: format!("Métrica {index}"),
            value: Some(format!("{index},5")),
            unit: Some("%".into()),
            source: format!("fuente {index}"),
            period: "mayo de 2026".into(),
        })
        .collect();
    let parts = build_parts(&presentation, &SlideKind::DEFAULT_ORDER).unwrap();
    let results = String::from_utf8(
        parts
            .iter()
            .find(|(path, _)| path == "ppt/slides/slide2.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();

    assert!(results.contains("y=\"1800000\""));
    assert!(results.contains("cy=\"2549997\""));
    assert!(results.contains("y=\"4500000\""));
}

fn part_text(parts: &[(String, Vec<u8>)], name: &str) -> String {
    String::from_utf8(
        parts
            .iter()
            .find(|(path, _)| path == name)
            .unwrap_or_else(|| panic!("falta la parte {name}"))
            .1
            .clone(),
    )
    .unwrap()
}

#[test]
fn la_serie_del_grafico_tiene_relleno_explicito_para_barras_y_leyenda() {
    let parts = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let chart = part_text(&parts, "ppt/charts/chart1.xml");
    let ser = &chart[chart.find("<c:ser>").unwrap()..chart.find("</c:ser>").unwrap()];
    let fill = "<c:spPr><a:solidFill><a:srgbClr val=\"0052CC\"/></a:solidFill></c:spPr>";
    assert!(ser.contains(fill));
    // CT_BarSer exige spPr tras tx y antes de cat.
    let tx = ser.find("</c:tx>").unwrap();
    let sp = ser.find(fill).unwrap();
    let cat = ser.find("<c:cat>").unwrap();
    assert!(tx < sp && sp < cat);
}

#[test]
fn la_cabecera_de_tabla_fija_texto_oscuro_legible() {
    let parts = build_parts(&sample(), &SlideKind::DEFAULT_ORDER).unwrap();
    let results = part_text(&parts, "ppt/slides/slide2.xml");
    for header in ["Métrica", "Valor", "Fuente", "Periodo"] {
        let run = format!(
            "<a:rPr lang=\"es-ES\" sz=\"1100\" b=\"1\"><a:solidFill><a:srgbClr val=\"172B4D\"/></a:solidFill></a:rPr><a:t>{header}</a:t>"
        );
        assert!(results.contains(&run), "cabecera sin color: {header}");
    }
    assert!(!results.contains("sz=\"1100\" b=\"1\"/>"));
}

#[test]
fn un_valor_ausente_muestra_sin_dato_sin_unidad() {
    let mut presentation = sample();
    presentation.results[2].unit = Some("%".into());
    let parts = build_parts(&presentation, &SlideKind::DEFAULT_ORDER).unwrap();
    let results = part_text(&parts, "ppt/slides/slide2.xml");
    assert!(results.contains("<a:t>Sin dato</a:t>"));
    assert!(!results.contains("Sin dato %"));
    assert!(results.contains("<a:t>12,5 %</a:t>"));
}

fn stored_zip_entry(bytes: &[u8], wanted: &str) -> Vec<u8> {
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
            return bytes[data_start..data_start + size].to_vec();
        }
        offset = data_start + size;
    }
    panic!("falta la parte {wanted}")
}

#[test]
fn convierte_numeros_localizados_y_omite_metricas_textuales() {
    assert_eq!(numeric_result(Some("1.234,56")), Some(1234.56));
    assert_eq!(numeric_result(Some("1,234.56")), Some(1234.56));
    assert_eq!(numeric_result(Some("métrica alta")), None);
    let mut textual = sample();
    textual.results[0].value = Some("métrica alta".into());
    let parts = build_parts(&textual, &SlideKind::DEFAULT_ORDER).unwrap();
    let chart = String::from_utf8(
        parts
            .iter()
            .find(|(path, _)| path == "ppt/charts/chart1.xml")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(chart.contains("Resultados (solo valores numéricos)"));
    assert!(!chart.contains("<c:pt idx=\"0\"><c:v>0</c:v></c:pt>"));
}
