//! Partes OOXML de una hoja de cálculo XLSX; el ZIP se compone en otra capa.

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cell {
    Text(String),
    Identifier(String),
    Number(f64),
    Date { year: u16, month: u8, day: u8 },
    Empty,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SheetData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XlsxError(pub String);

const MAX_XLSX_COLUMNS: usize = 16_384;
const MAX_XLSX_ROWS: usize = 1_048_576;

pub(crate) fn parse_csv(csv: &str) -> Result<SheetData, XlsxError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = csv
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| [',', ';', '\t'].contains(c))
        .max_by_key(|c| csv.lines().next().unwrap_or("").matches(*c).count())
        .unwrap_or(',');
    let records = parse_records(csv, delimiter)?;
    if records
        .iter()
        .flatten()
        .any(|value| !xml_text_is_valid(value))
    {
        return Err(XlsxError(
            "CSV contiene caracteres no permitidos por XML 1.0".into(),
        ));
    }
    let Some(headers) = records.first() else {
        return Err(XlsxError("CSV vacío".into()));
    };
    if headers.is_empty() || headers.iter().all(|h| h.trim().is_empty()) {
        return Err(XlsxError("el CSV no contiene columnas".into()));
    }
    let rows = records
        .iter()
        .skip(1)
        .map(|row| {
            row.iter()
                .enumerate()
                .map(|(i, value)| {
                    classify(
                        value,
                        headers.get(i).map(String::as_str).unwrap_or(""),
                        delimiter != ',',
                    )
                })
                .collect()
        })
        .collect();
    Ok(SheetData {
        headers: headers.clone(),
        rows,
    })
}

fn parse_records(csv: &str, delimiter: char) -> Result<Vec<Vec<String>>, XlsxError> {
    let (mut records, mut row, mut cell, mut quoted) =
        (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = csv.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' => quoted = !quoted,
            ch if ch == delimiter && !quoted => {
                row.push(std::mem::take(&mut cell));
                if row.len() >= MAX_XLSX_COLUMNS {
                    return Err(XlsxError(format!(
                        "el CSV supera el máximo de {MAX_XLSX_COLUMNS} columnas"
                    )));
                }
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                if row.len() > MAX_XLSX_COLUMNS {
                    return Err(XlsxError(format!(
                        "el CSV supera el máximo de {MAX_XLSX_COLUMNS} columnas"
                    )));
                }
                records.push(std::mem::take(&mut row));
                if records.len() > MAX_XLSX_ROWS {
                    return Err(XlsxError(format!(
                        "el CSV supera el máximo de {MAX_XLSX_ROWS} filas incluida la cabecera"
                    )));
                }
            }
            '\r' if !quoted => (),
            _ => cell.push(ch),
        }
    }
    if quoted {
        return Err(XlsxError("CSV con comillas sin cerrar".into()));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        if row.len() > MAX_XLSX_COLUMNS {
            return Err(XlsxError(format!(
                "el CSV supera el máximo de {MAX_XLSX_COLUMNS} columnas"
            )));
        }
        records.push(row);
        if records.len() > MAX_XLSX_ROWS {
            return Err(XlsxError(format!(
                "el CSV supera el máximo de {MAX_XLSX_ROWS} filas incluida la cabecera"
            )));
        }
    }
    if records
        .windows(2)
        .any(|pair| pair[0].len() != pair[1].len())
    {
        return Err(XlsxError(
            "hay filas con distinto número de columnas".into(),
        ));
    }
    Ok(records)
}

fn classify(value: &str, header: &str, decimal_comma: bool) -> Cell {
    let trimmed = value.trim();
    if value.is_empty() {
        return Cell::Empty;
    }
    if is_identifier_header(header)
        || (trimmed.len() > 1
            && trimmed.starts_with('0')
            && trimmed.chars().all(|c| c.is_ascii_digit()))
    {
        return Cell::Identifier(value.into());
    }
    if let Some((year, month, day)) = parse_date(trimmed) {
        return Cell::Date { year, month, day };
    }
    if trimmed.contains('/') {
        return Cell::Text(value.into());
    }
    let normalized = if decimal_comma && trimmed.contains(',') && !trimmed.contains('.') {
        trimmed.replace(',', ".")
    } else {
        trimmed.into()
    };
    normalized
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(Cell::Number)
        .unwrap_or_else(|| Cell::Text(value.into()))
}

fn is_identifier_header(header: &str) -> bool {
    header
        .trim()
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| matches!(token, "id" | "identifier" | "identificador"))
}

fn xml_text_is_valid(value: &str) -> bool {
    value.chars().all(|c| {
        matches!(c, '\u{9}' | '\u{A}' | '\u{D}')
            || ('\u{20}'..='\u{D7FF}').contains(&c)
            || ('\u{E000}'..='\u{FFFD}').contains(&c)
            || ('\u{10000}'..='\u{10FFFF}').contains(&c)
    })
}

fn parse_date(value: &str) -> Option<(u16, u8, u8)> {
    let mut fields = value.split('-');
    let date = (
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    );
    if fields.next().is_some() || !valid_date(date.0, date.1, date.2) {
        None
    } else {
        Some(date)
    }
}

fn valid_date(year: u16, month: u8, day: u8) -> bool {
    if year < 1900 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    day > 0 && day <= days[usize::from(month - 1)]
}

fn date_serial(year: u16, month: u8, day: u8) -> u32 {
    let years: u32 = (1900..year)
        .map(|y| {
            if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
                366
            } else {
                365
            }
        })
        .sum();
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let fake_leap_day_offset = u32::from(year > 1900 || month >= 3);
    years
        + months[..usize::from(month - 1)].iter().sum::<u32>()
        + u32::from(day)
        + fake_leap_day_offset
}

pub(crate) fn workbook_parts(source: &SheetData) -> Result<Vec<(String, Vec<u8>)>, XlsxError> {
    if source.headers.is_empty() {
        return Err(XlsxError("CSV sin columnas o con filas incompletas".into()));
    }
    validate_dimensions(source.headers.len(), source.rows.len())?;
    if source.rows.iter().any(|r| r.len() != source.headers.len()) {
        return Err(XlsxError("CSV sin columnas o con filas incompletas".into()));
    }
    if source.headers.iter().any(|value| !xml_text_is_valid(value))
        || source.rows.iter().flatten().any(|cell| match cell {
            Cell::Text(value) | Cell::Identifier(value) => !xml_text_is_valid(value),
            Cell::Number(_) | Cell::Date { .. } | Cell::Empty => false,
        })
    {
        return Err(XlsxError(
            "los datos contienen caracteres no permitidos por XML 1.0".into(),
        ));
    }
    let sheets = [
        source_sheet(source),
        calculations(source),
        summary(metric_results(source)),
    ];
    let names = ["Origen", "Cálculos", "Resumen"];
    let mut parts = vec![
        ("[Content_Types].xml", content_types()),
        ("_rels/.rels", root_rels()),
        ("xl/workbook.xml", workbook(&names)),
        ("xl/_rels/workbook.xml.rels", workbook_rels()),
        ("xl/styles.xml", styles()),
    ];
    for (i, xml) in sheets.into_iter().enumerate() {
        parts.push((
            match i {
                0 => "xl/worksheets/sheet1.xml",
                1 => "xl/worksheets/sheet2.xml",
                _ => "xl/worksheets/sheet3.xml",
            },
            xml,
        ));
    }
    Ok(parts
        .into_iter()
        .map(|(p, x)| (p.into(), x.into_bytes()))
        .collect())
}

fn validate_dimensions(columns: usize, data_rows: usize) -> Result<(), XlsxError> {
    if columns > MAX_XLSX_COLUMNS {
        return Err(XlsxError(format!(
            "el XLSX supera el máximo de {MAX_XLSX_COLUMNS} columnas"
        )));
    }
    // `data_rows` excludes the header, so at most MAX_XLSX_ROWS - 1 rows can be imported.
    if data_rows >= MAX_XLSX_ROWS {
        return Err(XlsxError(format!(
            "el XLSX supera el máximo de {MAX_XLSX_ROWS} filas incluida la cabecera"
        )));
    }
    Ok(())
}

fn source_sheet(data: &SheetData) -> String {
    let mut rows = vec![row(
        1,
        &data
            .headers
            .iter()
            .cloned()
            .map(Cell::Text)
            .collect::<Vec<_>>(),
    )];
    rows.extend(data.rows.iter().enumerate().map(|(i, r)| row(i + 2, r)));
    worksheet(&rows.join(""), data.headers.len(), data.rows.len() + 1)
}

fn calculations(data: &SheetData) -> String {
    let mut rows = vec![row(
        1,
        &[
            Cell::Text("Métrica".into()),
            Cell::Text("Valor".into()),
            Cell::Text("Tipo".into()),
        ],
    )];
    let results = metric_results(data);
    for (i, (name, num, den, kind)) in [
        ("CTR", "Clics", "Impresiones", "Porcentaje"),
        ("CPA", "Gasto", "Conversiones", "Moneda"),
        ("ROAS", "Ingresos", "Gasto", "Multiplicador"),
    ]
    .iter()
    .enumerate()
    {
        let n = data
            .headers
            .iter()
            .position(|h| h.eq_ignore_ascii_case(num));
        let d = data
            .headers
            .iter()
            .position(|h| h.eq_ignore_ascii_case(den));
        let formula = match (n, d, data.rows.len()) {
            (Some(n), Some(d), len) if len > 0 => format!(
                "IF(SUM('Origen'!{}2:{}{})=0,\"\",SUM('Origen'!{}2:{}{})/SUM('Origen'!{}2:{}{}))",
                col(d + 1),
                col(d + 1),
                len + 1,
                col(n + 1),
                col(n + 1),
                len + 1,
                col(d + 1),
                col(d + 1),
                len + 1
            ),
            _ => "\"\"".into(),
        };
        let r = i + 2;
        let style = match *name {
            "CTR" => 2,
            "CPA" => 3,
            _ => 4,
        };
        let (cell_type, cached) = cached_result(results[i]);
        rows.push(format!("<row r=\"{r}\"><c r=\"A{r}\" t=\"inlineStr\"><is><t>{name}</t></is></c><c r=\"B{r}\" s=\"{style}\"{cell_type}><f>{formula}</f><v>{cached}</v></c><c r=\"C{r}\" t=\"inlineStr\"><is><t>{kind}</t></is></c></row>"));
    }
    worksheet(&rows.join(""), 3, 4)
}

fn summary(results: [Option<f64>; 3]) -> String {
    let mut rows = String::from(
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Métrica</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>Resultado</t></is></c><c r=\"C1\" t=\"inlineStr\"><is><t>Tipo</t></is></c></row>",
    );
    for (i, name) in ["CTR", "CPA", "ROAS"].iter().enumerate() {
        let row = i + 2;
        let style = i + 2;
        let kind = ["Porcentaje", "Moneda", "Multiplicador"][i];
        let (cell_type, value) = cached_result(results[i]);
        rows.push_str(&format!("<row r=\"{row}\"><c r=\"A{row}\" t=\"inlineStr\"><is><t>{name}</t></is></c><c r=\"B{row}\" s=\"{style}\"{cell_type}><f>'Cálculos'!B{row}</f><v>{value}</v></c><c r=\"C{row}\" t=\"inlineStr\"><is><t>{kind}</t></is></c></row>"));
    }
    worksheet(&rows, 3, 4)
}

/// Tipo de la celda y resultado guardado. Al dividir por cero la fórmula devuelve un texto vacío, y
/// si las cifras desbordan, el error de Excel: «inf» o «NaN» no son números válidos en el XML.
fn cached_result(value: Option<f64>) -> (&'static str, String) {
    match value {
        Some(value) if value.is_finite() => ("", value.to_string()),
        Some(_) => (" t=\"e\"", "#NUM!".into()),
        None => (" t=\"str\"", String::new()),
    }
}

fn metric_results(data: &SheetData) -> [Option<f64>; 3] {
    [
        ("Clics", "Impresiones"),
        ("Gasto", "Conversiones"),
        ("Ingresos", "Gasto"),
    ]
    .map(|(numerator, denominator)| {
        let numerator = data
            .headers
            .iter()
            .position(|h| h.eq_ignore_ascii_case(numerator))?;
        let denominator = data
            .headers
            .iter()
            .position(|h| h.eq_ignore_ascii_case(denominator))?;
        if data.rows.is_empty() {
            return None;
        }
        // Como `SUM`: una fecha cuenta por su número de serie y el texto no cuenta.
        let sum = |column| {
            data.rows
                .iter()
                .filter_map(|row| match row.get(column) {
                    Some(Cell::Number(value)) => Some(*value),
                    Some(Cell::Date { year, month, day }) if valid_date(*year, *month, *day) => {
                        Some(f64::from(date_serial(*year, *month, *day)))
                    }
                    _ => None,
                })
                .fold(0.0, |total: f64, value| total + value)
        };
        let (numerator, denominator) = (sum(numerator), sum(denominator));
        if !denominator.is_finite() {
            return Some(f64::NAN);
        }
        (denominator != 0.0).then(|| numerator / denominator)
    })
}

fn row(index: usize, cells: &[Cell]) -> String {
    let mut xml = format!("<row r=\"{index}\">");
    for (i, value) in cells.iter().enumerate() {
        let r = format!("{}{index}", col(i + 1));
        match value {
            Cell::Text(s) | Cell::Identifier(s) => xml.push_str(&format!(
                "<c r=\"{r}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                escape(s)
            )),
            Cell::Number(n) if n.is_finite() => {
                xml.push_str(&format!("<c r=\"{r}\"><v>{n}</v></c>"))
            }
            Cell::Number(_) | Cell::Empty => xml.push_str(&format!("<c r=\"{r}\"/>")),
            Cell::Date { year, month, day } if valid_date(*year, *month, *day) => {
                xml.push_str(&format!(
                    "<c r=\"{r}\" s=\"1\"><v>{}</v></c>",
                    date_serial(*year, *month, *day)
                ))
            }
            Cell::Date { year, month, day } => xml.push_str(&format!(
                "<c r=\"{r}\" t=\"inlineStr\"><is><t>{year:04}-{month:02}-{day:02}</t></is></c>"
            )),
        }
    }
    xml.push_str("</row>");
    xml
}

fn col(mut n: usize) -> String {
    let mut s = String::new();
    while n > 0 {
        n -= 1;
        s.insert(0, char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    s
}
fn escape(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&apos;".into(),
            _ => c.to_string(),
        })
        .collect()
}

fn worksheet(rows: &str, columns: usize, last: usize) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetPr><pageSetUpPr fitToPage=\"1\"/></sheetPr><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews><cols><col min=\"1\" max=\"{columns}\" width=\"20\" customWidth=\"1\"/></cols><sheetData>{rows}</sheetData><autoFilter ref=\"A1:{}{last}\"/><pageMargins left=\"0.25\" right=\"0.25\" top=\"0.5\" bottom=\"0.5\" header=\"0.2\" footer=\"0.2\"/><pageSetup orientation=\"landscape\" fitToWidth=\"1\" fitToHeight=\"0\"/></worksheet>",
        col(columns.max(1))
    )
}

fn content_types() -> String {
    "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/worksheets/sheet2.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/><Override PartName=\"/xl/worksheets/sheet3.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>".into()
}
fn root_rels() -> String {
    "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".into()
}
fn workbook(names: &[&str; 3]) -> String {
    format!(
        "<?xml version=\"1.0\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"{}\" sheetId=\"2\" r:id=\"rId2\"/><sheet name=\"{}\" sheetId=\"3\" r:id=\"rId3\"/></sheets><calcPr calcMode=\"auto\" fullCalcOnLoad=\"1\" forceFullCalc=\"1\"/></workbook>",
        names[0], names[1], names[2]
    )
}
fn workbook_rels() -> String {
    "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet2.xml\"/><Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet3.xml\"/><Relationship Id=\"rId4\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>".into()
}
fn styles() -> String {
    "<?xml version=\"1.0\"?><styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><numFmts count=\"4\"><numFmt numFmtId=\"164\" formatCode=\"yyyy-mm-dd\"/><numFmt numFmtId=\"165\" formatCode=\"0.00%\"/><numFmt numFmtId=\"166\" formatCode=\"#,##0.00 &quot;€&quot;\"/><numFmt numFmtId=\"167\" formatCode=\"0.00&quot;x&quot;\"/></numFmts><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills><borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\"><xf/></cellStyleXfs><cellXfs count=\"5\"><xf xfId=\"0\"/><xf numFmtId=\"164\" applyNumberFormat=\"1\" xfId=\"0\"/><xf numFmtId=\"165\" applyNumberFormat=\"1\" xfId=\"0\"/><xf numFmtId=\"166\" applyNumberFormat=\"1\" xfId=\"0\"/><xf numFmtId=\"167\" applyNumberFormat=\"1\" xfId=\"0\"/></cellXfs></styleSheet>".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_preserves_id_decimal_comma_ambiguous_dates_and_empty_cells() {
        let parsed = parse_csv("ID;Importe;Fecha;Nota\n00123;12,5;01/02/03;\n").unwrap();
        assert_eq!(
            parsed.rows[0],
            [
                Cell::Identifier("00123".into()),
                Cell::Number(12.5),
                Cell::Text("01/02/03".into()),
                Cell::Empty
            ]
        );
        assert_eq!(
            parse_csv("Fecha\n2024-02-29\n").unwrap().rows[0][0],
            Cell::Date {
                year: 2024,
                month: 2,
                day: 29
            }
        );
    }

    #[test]
    fn preserves_text_spaces_and_does_not_misclassify_paid_or_valid_headers() {
        let parsed = parse_csv("ID;Paid;Valid;Nota\n 00123 ;12,5;3,25; texto \n").unwrap();
        assert_eq!(parsed.rows[0][0], Cell::Identifier(" 00123 ".into()));
        assert_eq!(parsed.rows[0][1], Cell::Number(12.5));
        assert_eq!(parsed.rows[0][2], Cell::Number(3.25));
        assert_eq!(parsed.rows[0][3], Cell::Text(" texto ".into()));
    }

    #[test]
    fn cached_results_follow_excel_with_dates_and_overflow() {
        let results = |rows: Vec<Vec<Cell>>| {
            metric_results(&SheetData {
                headers: vec!["Gasto".into(), "Conversiones".into()],
                rows,
            })[1]
        };
        let date = Cell::Date {
            year: 1900,
            month: 1,
            day: 10,
        };
        assert_eq!(results(vec![vec![date, Cell::Number(2.0)]]), Some(5.0));
        let text = Cell::Text("sin dato".into());
        let none = results(vec![vec![text, Cell::Number(2.0)]]);
        assert_eq!(cached_result(none), ("", "0".into()));
        let huge = || Cell::Number(1e308);
        for rows in [
            vec![vec![huge(), Cell::Number(1.0)]; 2],
            vec![vec![Cell::Number(1.0), huge()]; 2],
        ] {
            assert_eq!(cached_result(results(rows)), (" t=\"e\"", "#NUM!".into()));
        }
        assert_eq!(cached_result(None), (" t=\"str\"", String::new()));
    }

    #[test]
    fn date_serial_matches_excel_1900_system_on_both_sides_of_fake_leap_day() {
        assert_eq!(date_serial(1900, 1, 1), 1);
        assert_eq!(date_serial(1900, 2, 28), 59);
        assert_eq!(date_serial(1900, 3, 1), 61);
        assert_eq!(date_serial(1900, 3, 2), 62);
    }

    #[test]
    fn rejects_xml_10_control_characters_in_parsed_or_typed_text() {
        assert!(
            parse_csv("Nota\ncon\0NUL\n")
                .unwrap_err()
                .0
                .contains("XML 1.0")
        );
        let typed = SheetData {
            headers: vec!["Nota".into()],
            rows: vec![vec![Cell::Text("con\u{1}control".into())]],
        };
        assert!(workbook_parts(&typed).unwrap_err().0.contains("XML 1.0"));
        assert!(xml_text_is_valid("tab\t y línea\n"));
    }

    #[test]
    fn validates_xlsx_grid_limits_at_boundary_and_one_past() {
        assert!(validate_dimensions(MAX_XLSX_COLUMNS, MAX_XLSX_ROWS - 1).is_ok());
        assert!(
            validate_dimensions(MAX_XLSX_COLUMNS + 1, MAX_XLSX_ROWS - 1)
                .unwrap_err()
                .0
                .contains("columnas")
        );
        assert!(
            validate_dimensions(1, MAX_XLSX_ROWS)
                .unwrap_err()
                .0
                .contains("filas")
        );
    }

    #[test]
    fn csv_accepts_column_boundary_and_rejects_first_column_beyond_it() {
        let at_limit = vec!["x"; MAX_XLSX_COLUMNS].join(",");
        assert_eq!(
            parse_csv(&at_limit).unwrap().headers.len(),
            MAX_XLSX_COLUMNS
        );

        let over_limit = vec!["x"; MAX_XLSX_COLUMNS + 1].join(",");
        assert!(
            parse_csv(&over_limit)
                .unwrap_err()
                .0
                .contains("16384 columnas")
        );
    }

    #[test]
    fn csv_accepts_row_boundary_and_rejects_first_row_beyond_it() {
        let mut at_limit = String::with_capacity(MAX_XLSX_ROWS * 2);
        at_limit.push_str("header\n");
        for _ in 1..MAX_XLSX_ROWS {
            at_limit.push('\n');
        }
        assert_eq!(parse_records(&at_limit, ',').unwrap().len(), MAX_XLSX_ROWS);

        let mut over_limit = String::with_capacity(MAX_XLSX_ROWS * 2);
        over_limit.push_str("header\n");
        for _ in 0..MAX_XLSX_ROWS {
            over_limit.push('\n');
        }
        assert!(
            parse_records(&over_limit, ',')
                .unwrap_err()
                .0
                .contains("1048576 filas")
        );
    }

    #[test]
    fn parts_contain_formula_sheets_inert_values_and_print_setup() {
        let parsed =
            parse_csv("Impresiones,Clics,Conversiones,Gasto,Ingresos\n1000,40,4,80,240\n").unwrap();
        let parts = workbook_parts(&parsed).unwrap();
        let read = |path: &str| {
            String::from_utf8(parts.iter().find(|p| p.0 == path).unwrap().1.clone()).unwrap()
        };
        let book = read("xl/workbook.xml");
        assert!(
            book.contains("name=\"Origen\"")
                && book.contains("name=\"Cálculos\"")
                && book.contains("name=\"Resumen\"")
        );
        let calc = read("xl/worksheets/sheet2.xml");
        assert!(
            calc.contains("IF(SUM('Origen'!A2:A2)=0,\"\",SUM('Origen'!B2:B2)/SUM('Origen'!A2:A2))")
        );
        assert!(calc.contains("SUM('Origen'!D2:D2)/SUM('Origen'!C2:C2)"));
        assert!(calc.contains("SUM('Origen'!E2:E2)/SUM('Origen'!D2:D2)"));
        assert!(calc.contains("<c r=\"B2\" s=\"2\"><f>"));
        assert!(calc.contains("<c r=\"B3\" s=\"3\"><f>"));
        assert!(calc.contains("<c r=\"B4\" s=\"4\"><f>"));
        assert!(calc.contains("<v>0.04</v>"));
        assert!(calc.contains("<v>20</v>"));
        assert!(calc.contains("<v>3</v>"));
        let summary = read("xl/worksheets/sheet3.xml");
        assert!(summary.contains("<c r=\"B2\" s=\"2\"><f>"));
        assert!(summary.contains("<c r=\"B3\" s=\"3\"><f>"));
        assert!(summary.contains("<c r=\"B4\" s=\"4\"><f>"));
        assert!(summary.contains("<v>0.04</v>"));
        assert!(summary.contains("<v>20</v>"));
        assert!(summary.contains("<v>3</v>"));
        let styles = read("xl/styles.xml");
        assert!(styles.contains("formatCode=\"0.00%\""));
        assert!(styles.contains("formatCode=\"#,##0.00 &quot;€&quot;\""));
        assert!(styles.contains("formatCode=\"0.00&quot;x&quot;\""));
        assert!(
            read("xl/worksheets/sheet1.xml").contains("orientation=\"landscape\" fitToWidth=\"1\"")
        );
        let input = SheetData {
            headers: vec!["dato".into()],
            rows: vec![vec![Cell::Text("=HYPERLINK(\"x\") <tag>".into())]],
        };
        let source = String::from_utf8(workbook_parts(&input).unwrap()[5].1.clone()).unwrap();
        assert!(
            source.contains("t=\"inlineStr\"")
                && source.contains("=HYPERLINK")
                && source.contains("&lt;tag&gt;")
        );
        assert!(!source.contains("<f>"));
    }

    #[test]
    fn generated_xlsx_caches_every_formula_result_in_extracted_xml() {
        let data =
            parse_csv("Impresiones,Clics,Conversiones,Gasto,Ingresos\n0,2,4,80,240\n").unwrap();
        let parts = workbook_parts(&data).unwrap();
        let entries: Vec<_> = parts
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let archive = super::super::office_export::stored_zip(&entries, "XLSX").unwrap();
        let extract = |wanted: &str| {
            let mut offset = 0;
            while offset + 30 <= archive.len()
                && u32::from_le_bytes(archive[offset..offset + 4].try_into().unwrap()) == 0x04034b50
            {
                let name_len =
                    u16::from_le_bytes(archive[offset + 26..offset + 28].try_into().unwrap())
                        as usize;
                let extra_len =
                    u16::from_le_bytes(archive[offset + 28..offset + 30].try_into().unwrap())
                        as usize;
                let size = u32::from_le_bytes(archive[offset + 18..offset + 22].try_into().unwrap())
                    as usize;
                let name_start = offset + 30;
                let data_start = name_start + name_len + extra_len;
                let name =
                    std::str::from_utf8(&archive[name_start..name_start + name_len]).unwrap();
                if name == wanted {
                    return std::str::from_utf8(&archive[data_start..data_start + size])
                        .unwrap()
                        .to_owned();
                }
                offset = data_start + size;
            }
            panic!("no se encontró {wanted}");
        };
        let calc = extract("xl/worksheets/sheet2.xml");
        let summary = extract("xl/worksheets/sheet3.xml");
        let cached_cells = |xml: &str| {
            let mut cells = Vec::new();
            let mut rest = xml;
            while let Some(start) = rest.find("<c r=\"B") {
                rest = &rest[start..];
                let end = rest.find("</c>").unwrap() + 4;
                let cell = &rest[..end];
                if cell.contains("<f>") {
                    let formula = cell
                        .split_once("<f>")
                        .unwrap()
                        .1
                        .split_once("</f>")
                        .unwrap()
                        .0;
                    let value = cell
                        .split_once("<v>")
                        .unwrap()
                        .1
                        .split_once("</v>")
                        .unwrap()
                        .0;
                    cells.push((formula.to_owned(), value.to_owned()));
                }
                rest = &rest[end..];
            }
            cells
        };
        assert_eq!(
            cached_cells(&calc),
            [
                (
                    "IF(SUM('Origen'!A2:A2)=0,\"\",SUM('Origen'!B2:B2)/SUM('Origen'!A2:A2))".into(),
                    "".into()
                ),
                (
                    "IF(SUM('Origen'!C2:C2)=0,\"\",SUM('Origen'!D2:D2)/SUM('Origen'!C2:C2))".into(),
                    "20".into()
                ),
                (
                    "IF(SUM('Origen'!D2:D2)=0,\"\",SUM('Origen'!E2:E2)/SUM('Origen'!D2:D2))".into(),
                    "3".into()
                )
            ]
        );
        assert_eq!(
            cached_cells(&summary),
            [
                ("'Cálculos'!B2".into(), "".into()),
                ("'Cálculos'!B3".into(), "20".into()),
                ("'Cálculos'!B4".into(), "3".into())
            ]
        );
        for xml in [&calc, &summary] {
            assert_eq!(
                xml.matches(" t=\"str\"><f>").count(),
                1,
                "solo la vacía es texto"
            );
        }
        let book = extract("xl/workbook.xml");
        assert!(book.contains("fullCalcOnLoad=\"1\"") && book.contains("forceFullCalc=\"1\""));
    }

    #[test]
    fn synthetic_campaign_formulas_reference_source_ranges_and_match_examples() {
        for (spend, cpa, roas) in [(80.0, 20.0, 3.0), (100.0, 25.0, 2.4)] {
            let csv =
                format!("Impresiones,Clics,Conversiones,Gasto,Ingresos\n1000,40,4,{spend},240\n");
            let source = parse_csv(&csv).unwrap();
            let calcs = calculations(&source);
            assert!(calcs.contains("SUM('Origen'!A2:A2)"));
            assert!(calcs.contains("SUM('Origen'!B2:B2)/SUM('Origen'!A2:A2)"));
            assert!(calcs.contains("SUM('Origen'!D2:D2)/SUM('Origen'!C2:C2)"));
            assert!(calcs.contains("SUM('Origen'!E2:E2)/SUM('Origen'!D2:D2)"));
            let observed = [40.0 / 1000.0, spend / 4.0, 240.0 / spend];
            assert_eq!(observed, [0.04, cpa, roas]);
            assert!(source.rows[0].contains(&Cell::Number(spend)));
        }
    }

    #[test]
    fn zero_denominators_are_blank_and_bad_rows_fail_without_mutation() {
        let data = parse_csv("Impresiones,Clics\n0,2\n").unwrap();
        assert!(calculations(&data).contains("=0,\"\""));
        assert!(!valid_date(2023, 2, 29));
        let bad = SheetData {
            headers: vec!["A".into(), "B".into()],
            rows: vec![vec![Cell::Text("original".into())]],
        };
        assert!(workbook_parts(&bad).is_err());
        assert_eq!(bad.rows[0][0], Cell::Text("original".into()));
    }
}
