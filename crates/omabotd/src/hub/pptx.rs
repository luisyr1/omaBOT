//! Partes OOXML editables para una presentación de resultados.
//!
//! Este módulo no empaqueta ZIP ni depende de la Biblioteca: devuelve rutas y bytes para que
//! una capa de exportación los consuma. El contenido se representa con formas y texto nativos.

const RESULTS_TABLE_X: u32 = 760_000;
const RESULTS_TABLE_Y: u32 = 1_800_000;
const RESULTS_TABLE_WIDTH: u32 = 10_500_000;
const RESULTS_TABLE_MAX_HEIGHT: u32 = 2_550_000;
const RESULTS_CHART_Y: u32 = RESULTS_TABLE_Y + RESULTS_TABLE_MAX_HEIGHT + 150_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlideKind {
    Objective,
    Results,
    Explanation,
    Proposals,
    Decision,
}

impl SlideKind {
    pub(crate) const DEFAULT_ORDER: [Self; 5] = [
        Self::Objective,
        Self::Results,
        Self::Explanation,
        Self::Proposals,
        Self::Decision,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Objective => "Objetivo",
            Self::Results => "Resultados",
            Self::Explanation => "Explicación",
            Self::Proposals => "Propuestas",
            Self::Decision => "Decisión solicitada",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResultValue {
    pub label: String,
    pub value: Option<String>,
    pub unit: Option<String>,
    pub source: String,
    pub period: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Presentation {
    pub title: String,
    pub objective: String,
    pub results: Vec<ResultValue>,
    pub explanation: String,
    pub proposals: Vec<String>,
    pub decision: String,
    pub assumptions: Vec<String>,
}

/// Genera las partes OOXML de cinco diapositivas en el orden elegido.
/// `order` es el guion reordenable; debe contener cada sección una vez.
pub(super) fn build_parts(
    presentation: &Presentation,
    order: &[SlideKind],
) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
    if order.len() != 5
        || SlideKind::DEFAULT_ORDER
            .iter()
            .any(|kind| order.iter().filter(|item| *item == kind).count() != 1)
    {
        return Err("el guion debe incluir las cinco secciones una vez");
    }
    let mut parts = vec![
        ("[Content_Types].xml".into(), content_types().into_bytes()),
        ("_rels/.rels".into(), root_rels().into_bytes()),
        ("ppt/presentation.xml".into(), presentation_xml().into_bytes()),
        ("ppt/_rels/presentation.xml.rels".into(), presentation_rels().into_bytes()),
        ("ppt/slideMasters/slideMaster1.xml".into(), master().into_bytes()),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), master_rels().into_bytes()),
        ("ppt/slideLayouts/slideLayout1.xml".into(), layout().into_bytes()),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), layout_rels().into_bytes()),
        ("ppt/theme/theme1.xml".into(), theme().into_bytes()),
        ("ppt/notesMasters/notesMaster1.xml".into(), notes_master().into_bytes()),
        ("ppt/notesMasters/_rels/notesMaster1.xml.rels".into(), notes_master_rels().into_bytes()),
        ("ppt/presProps.xml".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:presentationPr xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"/>".as_bytes().to_vec()),
        ("ppt/viewProps.xml".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:viewPr xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"/>".as_bytes().to_vec()),
        ("ppt/tableStyles.xml".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><a:tblStyleLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" def=\"{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}\"/>".as_bytes().to_vec()),
    ];
    let mut ids = String::new();
    let results_slide = order
        .iter()
        .position(|kind| *kind == SlideKind::Results)
        .unwrap_or(1)
        + 1;
    for (index, kind) in order.iter().enumerate() {
        let n = index + 1;
        ids.push_str(&format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 255 + n, n));
        parts.push((
            format!("ppt/slides/slide{n}.xml"),
            slide_xml(presentation, *kind).into_bytes(),
        ));
        if *kind == SlideKind::Results {
            parts.push((
                "ppt/charts/chart1.xml".into(),
                chart_xml(presentation).into_bytes(),
            ));
            parts.push((
                "ppt/charts/_rels/chart1.xml.rels".into(),
                chart_rels().into_bytes(),
            ));
            parts.push((
                "ppt/embeddings/workbook.xlsx".into(),
                chart_workbook(presentation),
            ));
        }
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            slide_rels(n).into_bytes(),
        ));
        parts.push((
            format!("ppt/notesSlides/notesSlide{n}.xml"),
            notes_xml(presentation, *kind).into_bytes(),
        ));
        parts.push((
            format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
            notes_rels(n).into_bytes(),
        ));
    }
    let pres = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:presentation xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId6\"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\" type=\"screen16x9\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/><p:defaultTextStyle/></p:presentation>"
    );
    parts[2].1 = pres.into_bytes();
    parts[3].1 = presentation_rels().into_bytes();
    let types = content_types();
    parts[0].1 = types.into_bytes();
    let slide_path = format!("ppt/slides/slide{results_slide}.xml");
    if let Some((_, slide)) = parts.iter_mut().find(|(name, _)| *name == slide_path) {
        let xml = String::from_utf8_lossy(slide).into_owned();
        *slide = xml
            .replacen("</p:spTree>", &format!("{}</p:spTree>", chart_frame()), 1)
            .into_bytes();
    }
    if let Some((_, rels)) = parts
        .iter_mut()
        .find(|(name, _)| *name == format!("ppt/slides/_rels/slide{results_slide}.xml.rels"))
    {
        let xml = String::from_utf8_lossy(rels).into_owned();
        *rels = xml.replacen("</Relationships>", "<Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart\" Target=\"../charts/chart1.xml\"/></Relationships>", 1).into_bytes();
    }
    Ok(parts)
}

fn content_types() -> String {
    let mut entries = String::new();
    for n in 1..=5 {
        entries.push_str(&format!("<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/><Override PartName=\"/ppt/notesSlides/notesSlide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml\"/>"));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/><Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/><Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/><Override PartName=\"/ppt/notesMasters/notesMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml\"/><Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/><Override PartName=\"/ppt/charts/chart1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/><Default Extension=\"xlsx\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\"/>{entries}</Types>"
    )
}
fn root_rels() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/></Relationships>".into()
}
fn presentation_xml() -> String {
    String::new()
}
fn presentation_rels() -> String {
    let mut rs = String::new();
    for n in 1..=5 {
        rs.push_str(&format!("<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{n}.xml\"/>"));
    }
    rs.push_str("<Relationship Id=\"rId6\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/><Relationship Id=\"rId12\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster\" Target=\"notesMasters/notesMaster1.xml\"/><Relationship Id=\"rId13\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/presProps\" Target=\"presProps.xml\"/><Relationship Id=\"rId14\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/viewProps\" Target=\"viewProps.xml\"/><Relationship Id=\"rId15\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/tableStyles\" Target=\"tableStyles.xml\"/>");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rs}</Relationships>"
    )
}
fn master() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:sldMaster xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree>{}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"1\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles/></p:sldMaster>",
        tree_start()
    )
}
fn master_rels() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" Target=\"../theme/theme1.xml\"/></Relationships>".into()
}
fn layout() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:sldLayout xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" type=\"blank\" preserve=\"1\"><p:cSld name=\"En blanco\"><p:spTree>{}</p:spTree></p:cSld><p:clrMapOvr><a masterClrMapping/></p:clrMapOvr></p:sldLayout>",
        tree_start()
    )
}
fn layout_rels() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>".into()
}
fn theme() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"omaBOT\"><a:themeElements><a:clrScheme name=\"omaBOT\"><a:dk1><a:srgbClr val=\"172B4D\"/></a:dk1><a:lt1><a:srgbClr val=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"344563\"/></a:dk2><a:lt2><a:srgbClr val=\"F4F5F7\"/></a:lt2><a:accent1><a:srgbClr val=\"0052CC\"/></a:accent1><a:accent2><a:srgbClr val=\"00875A\"/></a:accent2><a:accent3><a:srgbClr val=\"FFAB00\"/></a:accent3><a:accent4><a:srgbClr val=\"6554C0\"/></a:accent4><a:accent5><a:srgbClr val=\"00B8D9\"/></a:accent5><a:accent6><a:srgbClr val=\"FF5630\"/></a:accent6><a:hlink><a:srgbClr val=\"0563C1\"/></a:hlink><a:folHlink><a:srgbClr val=\"954F72\"/></a:folHlink></a:clrScheme><a:fontScheme name=\"Aptos\"><a:majorFont><a:latin typeface=\"Aptos Display\"/></a:majorFont><a:minorFont><a:latin typeface=\"Aptos\"/></a:minorFont></a:fontScheme><a:fmtScheme name=\"omaBOT\"><a:fillStyleLst/><a:lnStyleLst/><a:effectStyleLst/><a:bgFillStyleLst/></a:fmtScheme></a:themeElements></a:theme>".into()
}
fn notes_master() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:notesMaster xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree>{}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:notesStyle/></p:notesMaster>",
        tree_start()
    )
}
fn notes_master_rels() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" Target=\"../theme/theme1.xml\"/></Relationships>".into()
}
fn tree_start() -> String {
    "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>".into()
}
fn esc(s: &str) -> String {
    s.chars()
        .filter(|ch| {
            matches!(*ch, '\u{9}' | '\u{A}' | '\u{D}')
                || matches!(*ch as u32, 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
        })
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
struct Shape<'a> {
    id: usize,
    name: &'a str,
    text: &'a str,
    bounds: [u32; 4],
    font_size: u32,
    color: &'a str,
    fill: Option<&'a str>,
}

fn shape(shape: Shape<'_>) -> String {
    let Shape {
        id,
        name,
        text,
        bounds: [x, y, w, h],
        font_size,
        color,
        fill,
    } = shape;
    let fill = fill
        .map(|c| format!("<a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>"))
        .unwrap_or_else(|| "<a:noFill/>".into());
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>{fill}<a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr wrap=\"square\" anchor=\"t\" lIns=\"45720\" rIns=\"45720\" tIns=\"22860\" bIns=\"22860\"/><a:lstStyle/><a:p><a:pPr/><a:r><a:rPr lang=\"es-ES\" sz=\"{font_size}\" dirty=\"0\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill><a:latin typeface=\"Aptos\"/></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang=\"es-ES\"/></a:p></p:txBody></p:sp>",
        esc(name),
        esc(text)
    )
}

fn chart_frame() -> String {
    format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"20\" name=\"Gráfico de resultados\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"760000\" y=\"{RESULTS_CHART_Y}\"/><a:ext cx=\"10500000\" cy=\"1600000\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"rId3\"/></a:graphicData></a:graphic></p:graphicFrame>"
    )
}

fn table_cell(text: &str, header: bool) -> String {
    let fill = if header { "DCE6F1" } else { "FFFFFF" };
    let bold = if header { " b=\"1\"" } else { "" };
    // Color de texto explícito: el estilo de tabla pone la cabecera en blanco,
    // ilegible sobre el fondo claro.
    format!(
        "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr/><a:r><a:rPr lang=\"es-ES\" sz=\"1100\"{bold}><a:solidFill><a:srgbClr val=\"172B4D\"/></a:solidFill></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang=\"es-ES\"/></a:p></a:txBody><a:tcPr><a:solidFill><a:srgbClr val=\"{fill}\"/></a:solidFill></a:tcPr></a:tc>",
        esc(text)
    )
}

fn results_table(p: &Presentation) -> String {
    const X: u32 = RESULTS_TABLE_X;
    const Y: u32 = RESULTS_TABLE_Y;
    const WIDTH: u32 = RESULTS_TABLE_WIDTH;
    let row_count = p.results.len() + 1;
    let row_height = (RESULTS_TABLE_MAX_HEIGHT / row_count as u32).min(340_000);
    let headers = ["Métrica", "Valor", "Fuente", "Periodo"];
    let widths = [3_000_000, 1_800_000, 3_000_000, 2_700_000];
    let mut rows = format!(
        "<a:tr h=\"{row_height}\">{}</a:tr>",
        headers
            .iter()
            .map(|header| table_cell(header, true))
            .collect::<String>()
    );
    for result in &p.results {
        let value = match (&result.value, &result.unit) {
            (Some(value), Some(unit)) if !unit.is_empty() => format!("{value} {unit}"),
            (Some(value), _) => value.clone(),
            // Sin valor no se muestra la unidad: «Sin dato €» parece una cantidad.
            (None, _) => "Sin dato".into(),
        };
        let cells = [
            result.label.as_str(),
            value.as_str(),
            result.source.as_str(),
            result.period.as_str(),
        ];
        rows.push_str(&format!(
            "<a:tr h=\"{row_height}\">{}</a:tr>",
            cells
                .iter()
                .map(|cell| table_cell(cell, false))
                .collect::<String>()
        ));
    }
    let grid = widths
        .iter()
        .map(|width| format!("<a:gridCol w=\"{width}\"/>"))
        .collect::<String>();
    let height = row_height * row_count as u32;
    format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"19\" name=\"Tabla de resultados\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{X}\" y=\"{Y}\"/><a:ext cx=\"{WIDTH}\" cy=\"{height}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"><a:tableStyleId>{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}</a:tableStyleId></a:tblPr><a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
    )
}

fn chart_rels() -> String {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/package\" Target=\"../embeddings/workbook.xlsx\"/></Relationships>".into()
}

pub(super) fn numeric_result(value: Option<&str>) -> Option<f64> {
    let value = value?.trim().replace([' ', '\u{00a0}', '\u{202f}'], "");
    let normalized = if value.contains(',') && value.contains('.') {
        if value.rfind(',') > value.rfind('.') {
            value.replace('.', "").replace(',', ".")
        } else {
            value.replace(',', "")
        }
    } else if value.contains(',') {
        value.replace(',', ".")
    } else if let Some((whole, fraction)) = value.split_once('.') {
        if fraction.len() == 3 && !whole.is_empty() {
            value.replace('.', "")
        } else {
            value
        }
    } else {
        value
    };
    normalized
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

fn chart_xml(p: &Presentation) -> String {
    let chart_title =
        if p.results.iter().any(|result| {
            result.value.is_some() && numeric_result(result.value.as_deref()).is_none()
        }) {
            "Resultados (solo valores numéricos)"
        } else {
            "Resultados"
        };
    let rows = p
        .results
        .iter()
        .enumerate()
        .map(|(i, r)| {
            numeric_result(r.value.as_deref())
                .map(|value| format!("<c:pt idx=\"{i}\"><c:v>{value}</c:v></c:pt>"))
                .unwrap_or_default()
        })
        .collect::<String>();
    let labels = p
        .results
        .iter()
        .enumerate()
        .map(|(i, r)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(&r.label)))
        .collect::<String>();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><c:lang val=\"es-ES\"/><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"es-ES\"/><a:t>{chart_title}</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout/><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/><c:varyColors val=\"0\"/><c:ser><c:idx val=\"0\"/><c:order val=\"0\"/><c:tx><c:v>Valor</c:v></c:tx><c:spPr><a:solidFill><a:srgbClr val=\"0052CC\"/></a:solidFill></c:spPr><c:invertIfNegative val=\"0\"/><c:cat><c:strRef><c:f>'Datos'!$A$2:$A${}</c:f><c:strCache><c:ptCount val=\"{}\"/>{labels}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>'Datos'!$B$2:$B${}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{rows}</c:numCache></c:numRef></c:val></c:ser><c:axId val=\"123456\"/><c:axId val=\"123457\"/></c:barChart><c:catAx><c:axId val=\"123456\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"b\"/><c:crossAx val=\"123457\"/></c:catAx><c:valAx><c:axId val=\"123457\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"l\"/><c:crossAx val=\"123456\"/></c:valAx></c:plotArea><c:legend><c:legendPos val=\"b\"/></c:legend><c:plotVisOnly val=\"1\"/></c:chart><c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData></c:chartSpace>",
        p.results.len() + 1,
        p.results.len(),
        p.results.len() + 1,
        p.results.len()
    )
}

fn chart_workbook(p: &Presentation) -> Vec<u8> {
    let mut rows = String::from(
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Resultado</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>Valor</t></is></c><c r=\"C1\" t=\"inlineStr\"><is><t>Fuente</t></is></c><c r=\"D1\" t=\"inlineStr\"><is><t>Periodo</t></is></c></row>",
    );
    for (i, result) in p.results.iter().enumerate() {
        rows.push_str(&format!(
            "<row r=\"{}\"><c r=\"A{}\" t=\"inlineStr\"><is><t>{}</t></is></c>{}<c r=\"C{}\" t=\"inlineStr\"><is><t>{}</t></is></c><c r=\"D{}\" t=\"inlineStr\"><is><t>{}</t></is></c></row>",
            i + 2,
            i + 2,
            esc(&result.label),
            numeric_result(result.value.as_deref())
                .map(|value| format!("<c r=\"B{}\"><v>{value}</v></c>", i + 2))
                .unwrap_or_default(),
            i + 2,
            esc(&result.source),
            i + 2,
            esc(&result.period)
        ));
    }
    let sheet = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{rows}</sheetData></worksheet>"
    );
    let files = [
        (
            "[Content_Types].xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>",
        ),
        (
            "_rels/.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>",
        ),
        (
            "xl/workbook.xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Datos\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>",
        ),
    ];
    let mut entries: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (*n, b.as_bytes())).collect();
    entries.push(("xl/worksheets/sheet1.xml", sheet.as_bytes()));
    stored_zip(&entries)
}

fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32(data);
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let central_offset = out.len() as u32;
    let central_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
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

fn slide_xml(p: &Presentation, kind: SlideKind) -> String {
    let mut shapes = tree_start();
    shapes.push_str(&shape(Shape {
        id: 2,
        name: "Barra superior",
        text: "",
        bounds: [0, 0, 12192000, 115000],
        font_size: 1800,
        color: "FFFFFF",
        fill: Some("0052CC"),
    }));
    let title = format!("{} — {}", p.title, kind.title());
    let title_font_size = title_font_size(title.chars().count());
    shapes.push_str(&shape(Shape {
        id: 3,
        name: "Título",
        text: &title,
        bounds: [610000, 350000, 10972800, 1100000],
        font_size: title_font_size,
        color: "172B4D",
        fill: None,
    }));
    let body = match kind {
        SlideKind::Objective => p.objective.clone(),
        SlideKind::Results => String::new(),
        SlideKind::Explanation => p.explanation.clone(),
        SlideKind::Proposals => p
            .proposals
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n"),
        SlideKind::Decision => p.decision.clone(),
    };
    if kind != SlideKind::Results {
        shapes.push_str(&shape(Shape {
            id: 4,
            name: "Contenido editable",
            text: &body,
            bounds: [760000, 1900000, 10500000, 4100000],
            font_size: 2000,
            color: "172B4D",
            fill: Some("F4F5F7"),
        }));
    }
    if kind == SlideKind::Results {
        shapes.push_str(&results_table(p));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    )
}

fn title_font_size(title_len: usize) -> u32 {
    const CHARS_AT_28: usize = 48;
    const BOX_HEIGHT_TENTHS: usize = 830;
    (10..=28usize)
        .rev()
        .find(|size| {
            let per_line = CHARS_AT_28 * 28 / size;
            title_len.div_ceil(per_line) * size * 12 <= BOX_HEIGHT_TENTHS
        })
        .unwrap_or(10) as u32
        * 100
}

fn slide_rels(n: usize) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide\" Target=\"../notesSlides/notesSlide{n}.xml\"/></Relationships>"
    )
}
fn notes_xml(p: &Presentation, kind: SlideKind) -> String {
    let mut text = format!("Notas: {}. ", kind.title());
    for r in &p.results {
        let value = match (&r.value, &r.unit) {
            (Some(value), Some(unit)) if !unit.is_empty() => format!("{value} {unit}"),
            (Some(value), _) => value.clone(),
            (None, _) => "Sin dato".into(),
        };
        text.push_str(&format!(
            "{}: {}; fuente: {}; periodo: {}. ",
            r.label, value, r.source, r.period
        ));
    }
    if !p.assumptions.is_empty() {
        text.push_str("Hipótesis: ");
        text.push_str(&p.assumptions.join("; "));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><p:notes xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree>{}<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Notas\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"es-ES\"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>",
        tree_start(),
        esc(&text)
    )
}
fn notes_rels(n: usize) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"../slides/slide{n}.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster\" Target=\"../notesMasters/notesMaster1.xml\"/></Relationships>"
    )
}

#[cfg(test)]
mod title_layout_tests {
    use super::title_font_size;

    #[test]
    fn titulos_de_una_a_222_letras_caben_sin_invadir_el_cuerpo() {
        let mut previous_size = u32::MAX;
        for title_len in 1..=222 {
            let font_size = title_font_size(title_len) as usize / 100;
            let per_line = 48 * 28 / font_size;
            let estimated_height_tenths = title_len.div_ceil(per_line) * font_size * 12;

            assert!(estimated_height_tenths <= 830);
            assert!(font_size as u32 * 100 <= previous_size);
            if title_len <= 96 {
                assert_eq!(font_size, 28);
            }
            previous_size = font_size as u32 * 100;
        }
    }
}
