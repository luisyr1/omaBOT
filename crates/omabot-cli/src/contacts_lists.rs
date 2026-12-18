//! `omabot revisar-contactos A.csv B.csv …`: cruce local de varias listas de contactos (#916).
//!
//! Combina las listas por correo normalizado con
//! [`omabot_proto::contacts_report::combine_csv_lists`]. Cada fila se identifica como
//! «lista N, fila M», con las listas numeradas en el orden de los argumentos: nunca por el
//! nombre del archivo ni por sus celdas, tampoco en los errores ni en el JSON.

use std::path::Path;

use omabot_proto::contacts_report::{
    CauseOrigin, CombinedReport, CombinedRow, ContactClass, ExclusionCause, ListOrigin,
    combine_csv_lists,
};
use serde::Serialize;

use crate::Res;
use crate::contacts_report::{
    COMBINED_CAUSES, ELIGIBLE, JsonPossibleMatch, MAX_FULL_TABLE, SAME_PERSON, cause_id,
    cause_label, class_pair, json_possible_matches, missing_effect, read_unnamed,
    render_possible_matches, render_ranking,
};
use crate::local_csv::plain;

const PRIVACY: &str = "Por privacidad no se muestran correos, nombres, empresas ni nombres de archivo: cada fila se identifica como «lista N, fila M». Las listas se numeran en el orden en que se indican y la cabecera de cada CSV es su fila 1.";
const PRECEDENCE: &str = "Las listas se cruzan por correo. Si discrepan sobre la baja, hay que aclararlo antes de contactar; si cualquiera indica baja o un permiso denegado o desconocido, el contacto queda excluido aunque otra lista dé permiso.";

/// Cuántos orígenes de la causa se citan en cada fila de la tabla.
const MAX_CITED: usize = 3;

pub(super) fn build(paths: &[&Path], json: bool) -> Res<String> {
    let mut csvs = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        csvs.push(read_unnamed(path).map_err(|e| format!("lista {}: {e}", index + 1))?);
    }
    let csvs: Vec<&str> = csvs.iter().map(String::as_str).collect();
    let report = combine_csv_lists(&csvs).map_err(|e| {
        format!(
            "lista {}: no se pudo interpretar el archivo: {}",
            e.list,
            plain(&e.error.0)
        )
    })?;
    if let Some(empty) = report.lists.iter().find(|list| list.rows == 0) {
        return Err(format!(
            "lista {}: el archivo no tiene filas de datos",
            empty.list
        ));
    }
    if json {
        render_json(&report)
    } else {
        Ok(render_markdown(&report))
    }
}

struct Totals {
    uncertain_rows: usize,
    eligible_rows: usize,
    excluded: [(ExclusionCause, usize); 6],
}

fn totals(report: &CombinedReport) -> Totals {
    let count =
        |keep: &dyn Fn(&CombinedRow) -> bool| report.rows.iter().filter(|r| keep(r)).count();
    Totals {
        uncertain_rows: count(&|r| r.class == ContactClass::UncertainMatch),
        eligible_rows: count(&|r| r.eligible),
        excluded: COMBINED_CAUSES
            .map(|cause| (cause, count(&|r| r.exclusion_cause == Some(cause)))),
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    privacy_note: &'a str,
    eligible_note: &'a str,
    precedence_note: &'a str,
    ranking_note: &'a str,
    lists: Vec<JsonList<'a>>,
    summary: JsonSummary,
    rows: Vec<JsonRow>,
    same_person_note: &'a str,
    possible_same_person: Vec<JsonPossibleMatch>,
    possible_same_person_truncated: bool,
}

#[derive(Serialize)]
struct JsonList<'a> {
    list: usize,
    rows: usize,
    missing_columns: &'a [String],
}

#[derive(Serialize)]
struct JsonSummary {
    lists: usize,
    rows: usize,
    unique_contacts: usize,
    contacts_in_several_lists: usize,
    exact_duplicate_rows: usize,
    uncertain_match_rows: usize,
    eligible_contacts: usize,
    eligible_rows: usize,
    excluded_rows: Vec<JsonExcluded>,
}

#[derive(Serialize)]
struct JsonExcluded {
    cause: &'static str,
    rows: usize,
}

#[derive(Serialize)]
struct JsonRow {
    list: usize,
    row: usize,
    contact: Option<usize>,
    class: &'static str,
    eligible: bool,
    exclusion_cause: Option<&'static str>,
    cause_origin: Option<&'static str>,
    cause_rows: Vec<JsonOrigin>,
    reason: String,
    position: Option<usize>,
}

#[derive(Serialize)]
struct JsonOrigin {
    list: usize,
    row: usize,
}

/// Un solo objeto en una línea, siempre con todas las filas.
fn render_json(report: &CombinedReport) -> Res<String> {
    let totals = totals(report);
    let value = JsonReport {
        privacy_note: PRIVACY,
        eligible_note: ELIGIBLE,
        precedence_note: PRECEDENCE,
        ranking_note: report.ranking.explanation(),
        lists: report
            .lists
            .iter()
            .map(|list| JsonList {
                list: list.list,
                rows: list.rows,
                missing_columns: &list.missing_columns,
            })
            .collect(),
        summary: JsonSummary {
            lists: report.lists.len(),
            rows: report.rows.len(),
            unique_contacts: report.unique_contacts,
            contacts_in_several_lists: report.contacts_in_several_lists,
            exact_duplicate_rows: report.exact_duplicates,
            uncertain_match_rows: totals.uncertain_rows,
            eligible_contacts: report.eligible_contacts,
            eligible_rows: totals.eligible_rows,
            excluded_rows: totals
                .excluded
                .iter()
                .map(|(cause, rows)| JsonExcluded {
                    cause: cause_id(*cause),
                    rows: *rows,
                })
                .collect(),
        },
        rows: report
            .rows
            .iter()
            .map(|row| JsonRow {
                list: row.origin.list,
                row: row.origin.row,
                contact: row.contact,
                class: class_pair(row.class, row.exclusion_cause).0,
                eligible: row.eligible,
                exclusion_cause: row.exclusion_cause.map(cause_id),
                cause_origin: row.cause_origin.map(origin_id),
                cause_rows: row
                    .cause_rows
                    .iter()
                    .map(|o| JsonOrigin {
                        list: o.list,
                        row: o.row,
                    })
                    .collect(),
                reason: reason(row),
                position: row.position,
            })
            .collect(),
        same_person_note: SAME_PERSON,
        possible_same_person: json_possible_matches(&report.possible_matches),
        possible_same_person_truncated: report.possible_matches_truncated,
    };
    let mut out = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

fn render_markdown(report: &CombinedReport) -> String {
    let totals = totals(report);
    let total = report.rows.len();
    let mut out = format!(
        "# Revisión de varias listas de contactos\n\n{PRIVACY}\n{ELIGIBLE}\n{PRECEDENCE}\n\n## Listas\n\n"
    );
    for list in &report.lists {
        out.push_str(&format!(
            "- Lista {}: {} filas con datos\n",
            list.list, list.rows
        ));
    }
    out.push_str(&format!(
        "\n## Resumen\n\n\
         - Filas con datos: {total}\n\
         - Contactos únicos (correos válidos distintos entre todas las listas): {}\n\
         - Contactos que aparecen en más de una lista: {}\n\
         - Filas que son duplicado exacto: {}\n\
         - Filas con coincidencia dudosa: {}\n\
         - Parejas con posible misma persona: {} (aviso, no cambia los recuentos)\n\
         - Contactos aptos: {} (filas aptas, contando repetidas: {})\n\
         - Filas excluidas: {}\n",
        report.unique_contacts,
        report.contacts_in_several_lists,
        report.exact_duplicates,
        totals.uncertain_rows,
        report.possible_matches.len(),
        report.eligible_contacts,
        totals.eligible_rows,
        total - totals.eligible_rows,
    ));
    for (cause, rows) in totals.excluded {
        if rows > 0 {
            out.push_str(&format!("  - {}: {rows}\n", cause_label(cause)));
        }
    }
    if report.lists.iter().any(|l| !l.missing_columns.is_empty()) {
        out.push_str("\n## Columnas ausentes\n\n");
        for list in &report.lists {
            for column in &list.missing_columns {
                out.push_str(&format!(
                    "- Lista {}, {column}: {}\n",
                    list.list,
                    missing_effect(column)
                ));
            }
        }
    }
    out.push_str(&render_ranking(
        report.ranking,
        "Contacto | Primera aparición",
        report
            .rows
            .iter()
            .filter_map(|row| Some((row.position?, format!("{} | {}", row.contact?, row.origin)))),
    ));

    out.push_str("\n## Filas\n\n");
    let full = total <= MAX_FULL_TABLE;
    let shown: Vec<_> = report
        .rows
        .iter()
        .filter(|r| full || !r.eligible || r.class == ContactClass::UncertainMatch)
        .collect();
    if !full {
        out.push_str(&format!(
            "Hay más de {MAX_FULL_TABLE} filas: solo se muestran las excluidas y las dudosas. Filas omitidas: {}. Con --json salen todas.\n\n",
            total - shown.len()
        ));
    }
    if shown.is_empty() {
        out.push_str("No hay filas excluidas ni dudosas.\n");
    } else {
        out.push_str(
            "| Origen | Contacto | Clase | Apto | Motivo |\n| --- | ---: | --- | --- | --- |\n",
        );
        for row in shown {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                row.origin,
                row.contact.map_or("—".into(), |id| id.to_string()),
                class_pair(row.class, row.exclusion_cause).1,
                if row.eligible { "sí" } else { "no" },
                reason(row),
            ));
        }
    }
    out.push_str(
        "\nEl número de contacto agrupa las filas con el mismo correo en todas las listas. \
         La clase compara solo filas con el mismo correo; las de correos distintos se avisan aparte, en «Posible misma persona».\n\
         Si una fila tiene varias causas de exclusión, se indica una.\n",
    );
    out.push_str(&render_possible_matches(
        &report.possible_matches,
        report.possible_matches_truncated,
    ));
    out
}

fn origin_id(origin: CauseOrigin) -> &'static str {
    match origin {
        CauseOrigin::ThisRow => "this_row",
        CauseOrigin::SameList => "same_list",
        CauseOrigin::OtherList => "other_list",
    }
}

/// Lo que indican las filas que causan la exclusión: (una fila, varias).
fn verb(cause: ExclusionCause) -> (&'static str, &'static str) {
    match cause {
        ExclusionCause::InvalidEmail => ("tiene un correo vacío o no válido", ""),
        ExclusionCause::UnsubscribeConflict => {
            ("discrepa sobre la baja", "discrepan sobre la baja")
        }
        ExclusionCause::Unsubscribed => ("indica baja", "indican baja"),
        ExclusionCause::PermissionUnknown => {
            ("no indica si hay permiso", "no indican si hay permiso")
        }
        ExclusionCause::PermissionDenied => {
            ("indica que no hay permiso", "indican que no hay permiso")
        }
        ExclusionCause::UnsubscribeUnknown => ("no indica si hay baja", "no indican si hay baja"),
    }
}

/// «lista 2, fila 7; lista 3, fila 2», con como mucho [`MAX_CITED`] orígenes.
fn cite(origins: &[ListOrigin]) -> String {
    let mut text = origins
        .iter()
        .take(MAX_CITED)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    if origins.len() > MAX_CITED {
        text.push_str(&format!(" y {} más", origins.len() - MAX_CITED));
    }
    text
}

/// Explicación en español, sin datos del CSV: solo listas y filas.
pub(super) fn reason(row: &CombinedRow) -> String {
    if row.exclusion_cause == Some(ExclusionCause::UnsubscribeConflict) {
        let mut text = String::from("Bajas discrepantes: aclarar antes de contactar.");
        match row.class {
            ContactClass::Unique => {}
            ContactClass::ExactDuplicate => {
                text.push_str(" Repite una fila anterior: es el mismo contacto.");
            }
            ContactClass::UncertainMatch => {
                text.push_str(" Otra fila tiene el mismo correo y datos distintos: revísalas.");
            }
        }
        return text;
    }
    let mut text = match (row.exclusion_cause, row.cause_origin) {
        (None, _) | (Some(_), None) => {
            "Todas las filas con este correo indican permiso y ninguna indica baja.".to_string()
        }
        (Some(cause), Some(CauseOrigin::ThisRow)) => format!("Esta fila {}.", verb(cause).0),
        (Some(cause), Some(origin)) => {
            let others: Vec<ListOrigin> = row
                .cause_rows
                .iter()
                .copied()
                .filter(|o| *o != row.origin)
                .collect();
            let (one, many) = verb(cause);
            let several_lists = others.iter().any(|o| o.list != others[0].list);
            let subject = match (origin, others.len() > 1) {
                (CauseOrigin::SameList, false) => "Otra fila de esta lista con el mismo correo",
                (CauseOrigin::SameList, true) => "Otras filas con el mismo correo",
                (_, _) if several_lists => "Otras listas",
                _ => "Otra lista",
            };
            let plural = others.len() > 1;
            format!(
                "{subject} {} ({}).",
                if plural { many } else { one },
                cite(&others)
            )
        }
    };
    match row.class {
        ContactClass::Unique => {}
        ContactClass::ExactDuplicate => {
            text.push_str(" Repite una fila anterior: es el mismo contacto.");
        }
        ContactClass::UncertainMatch => {
            text.push_str(" Otra fila tiene el mismo correo y datos distintos: revísalas.");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    const HEADER: &str = "Correo,Nombre,Empresa,Baja,Permiso\n";
    const EIGHT: &str = "ana@example.com,Anabel,\"Árbol, Verde\",no,si\n\
        ana@example.com,Anabel,\"Árbol, Verde\",no,si\n\
        luis@example.com,Luisón,Surtidora,no,si\n\
        luis@example.com,Luisón,Surtidora,no,si\n\
        sol@example.com,Solana,Norteña,no,si\n\
        mar@example.com,Marcela,Esteña,si,si\n\
        leo@example.com,Leocadio,Oesteña,no,quizá\n\
        eva@example.com,Evarista,Céntrica,no,si\n";
    const PERSONAL: [&str; 16] = [
        "@",
        "example",
        "Anabel",
        "Luisón",
        "Solana",
        "Marcela",
        "Leocadio",
        "Evarista",
        "Árbol",
        "Surtidora",
        "Norteña",
        "Esteña",
        "Oesteña",
        "Céntrica",
        "clientes",
        ".csv",
    ];

    /// Escribe cada CSV en `clientes-N.csv`: el nombre tampoco debe salir.
    fn report(csvs: &[&str], json: bool) -> Res<String> {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = csvs
            .iter()
            .enumerate()
            .map(|(i, csv)| {
                let path = dir.path().join(format!("clientes-{i}.csv"));
                fs::write(&path, csv).unwrap();
                path
            })
            .collect();
        let paths: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let out = build(&paths, json);
        let (Ok(text) | Err(text)) = &out;
        assert!(!text.contains(&*dir.path().to_string_lossy()), "{text}");
        out
    }

    fn assert_private(text: &str) {
        for value in PERSONAL {
            assert!(!text.contains(value), "{value}: {text}");
        }
    }

    fn has_line(out: &str, line: &str) {
        assert!(out.lines().any(|l| l == line), "{line}\n{out}");
    }

    #[test]
    fn repeating_the_eight_rows_keeps_six_unique_and_four_eligible() {
        let eight = format!("{HEADER}{EIGHT}");
        let out = report(&[&eight, &eight], false).unwrap();
        for line in [
            PRIVACY,
            ELIGIBLE,
            PRECEDENCE,
            "- Lista 1: 8 filas con datos",
            "- Lista 2: 8 filas con datos",
            "- Filas con datos: 16",
            "- Contactos únicos (correos válidos distintos entre todas las listas): 6",
            "- Contactos que aparecen en más de una lista: 6",
            "- Filas que son duplicado exacto: 10",
            "- Contactos aptos: 4 (filas aptas, contando repetidas: 12)",
            "- Filas excluidas: 4",
            "  - Consta una baja: 2",
            "  - Permiso desconocido: 2",
            "| lista 1, fila 7 | 4 | Única o primera aparición | no | Esta fila indica baja. |",
            "| lista 2, fila 7 | 4 | Duplicado exacto | no | Esta fila indica baja. Repite una fila anterior: es el mismo contacto. |",
            "| lista 2, fila 8 | 5 | Duplicado exacto | no | Esta fila no indica si hay permiso. Repite una fila anterior: es el mismo contacto. |",
        ] {
            has_line(&out, line);
        }
        assert!(!out.contains("## Columnas ausentes"), "{out}");
        assert_private(&out);
    }

    #[test]
    fn exclusion_from_another_list_wins_and_is_explained() {
        let granted = format!(
            "{HEADER}ana@example.com,Anabel,Árbol,no,si\nleo@example.com,Leocadio,Oesteña,no,si\n\
             eva@example.com,Evarista,Céntrica,no,si\n"
        );
        let other = "correo;baja;permiso\nANA@example.com;si;si\nleo@example.com;no;no\n";
        let third = "correo,baja,permiso\nleo@example.com,no,quizá\neva@example.com,no,si\n";
        let out = report(&[&granted, other, third], false).unwrap();
        for line in [
            "- Contactos aptos: 1 (filas aptas, contando repetidas: 2)",
            "| lista 1, fila 2 | 1 | Coincidencia dudosa | no | Bajas discrepantes: aclarar antes de contactar. Otra fila tiene el mismo correo y datos distintos: revísalas. |",
            "| lista 2, fila 2 | 1 | Coincidencia dudosa | no | Bajas discrepantes: aclarar antes de contactar. Otra fila tiene el mismo correo y datos distintos: revísalas. |",
            "| lista 1, fila 3 | 2 | Coincidencia dudosa | no | Otra lista no indica si hay permiso (lista 3, fila 2). Otra fila tiene el mismo correo y datos distintos: revísalas. |",
            "| lista 2, fila 3 | 2 | Coincidencia dudosa | no | Otra lista no indica si hay permiso (lista 3, fila 2). Otra fila tiene el mismo correo y datos distintos: revísalas. |",
            "- Lista 2, nombre: no se compara; filas que solo se distinguen en ese dato salen como duplicado exacto.",
        ] {
            has_line(&out, line);
        }
        assert_private(&out);

        let json: serde_json::Value =
            serde_json::from_str(&report(&[&granted, other, third], true).unwrap()).unwrap();
        assert_eq!(json["summary"]["lists"], 3);
        assert_eq!(json["summary"]["unique_contacts"], 3);
        assert_eq!(json["summary"]["eligible_contacts"], 1);
        assert_eq!(
            json["rows"][0],
            serde_json::json!({
                "list": 1,
                "row": 2,
                "contact": 1,
                "class": "uncertain_match",
                "eligible": false,
                "exclusion_cause": "unsubscribe_conflict",
                "cause_origin": "this_row",
                "cause_rows": [{"list": 1, "row": 2}, {"list": 2, "row": 2}],
                "reason": "Bajas discrepantes: aclarar antes de contactar. Otra fila tiene el mismo correo y datos distintos: revísalas.",
                "position": null,
            })
        );
        assert_eq!(json["precedence_note"], PRECEDENCE);
    }

    #[test]
    fn ranks_contacts_across_lists_once_each() {
        let first = "correo,baja,permiso\nana@example.com,no,si\neva@example.com,no,si\n";
        let second = "correo,baja,permiso,interes,fecha\nleo@example.com,no,si,medio,2026-05-01\n\
                      eva@example.com,no,si,alto,2025-01-01\nmar@example.com,si,si,alto,2026-12-01\n";
        let out = report(&[first, second], false).unwrap();
        for line in [
            "## Orden de los aptos",
            "| Puesto | Contacto | Primera aparición |",
            "| ---: | --- | --- |",
            "| 1 | 2 | lista 1, fila 3 |",
            "| 2 | 3 | lista 2, fila 2 |",
            "| 3 | 1 | lista 1, fila 2 |",
        ] {
            has_line(&out, line);
        }
        assert_eq!(
            crate::contacts_report::tests::ranking_rows(&out),
            3,
            "{out}"
        );
        assert!(!out.contains("2026-"), "{out}");
        assert_private(&out);

        let json: serde_json::Value =
            serde_json::from_str(&report(&[first, second], true).unwrap()).unwrap();
        let positions: Vec<_> = json["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["position"].clone())
            .collect();
        assert_eq!(
            positions,
            serde_json::json!([3, 1, 2, 1, null])
                .as_array()
                .unwrap()
                .clone()
        );
        assert!(
            json["ranking_note"]
                .as_str()
                .unwrap()
                .starts_with("Orden de los aptos: interés")
        );
    }

    #[test]
    fn reason_explains_disagreement_without_personal_data() {
        let base = "correo,baja,permiso\nana@example.com,no,si\nana@example.com,si,si\n";
        let other = "correo,baja,permiso\nana@example.com,si,si\n";
        // La fila 2 dice «no» a la baja y otras listas dicen «sí»: queda excluida.
        let first_row = "| lista 1, fila 2 | 1 | Coincidencia dudosa | no | ";
        let out = report(&[base, other, other], false).unwrap();
        let text = format!(
            "{first_row}Bajas discrepantes: aclarar antes de contactar. Otra fila tiene el mismo correo y datos distintos: revísalas."
        );
        for text in [
            text,
            "Bajas discrepantes: aclarar antes de contactar.".into(),
        ] {
            assert!(out.contains(&text), "{text}\n{out}");
        }
        let out = report(&[base, other], false).unwrap();
        let text = format!(
            "{first_row}Bajas discrepantes: aclarar antes de contactar. Otra fila tiene el mismo correo y datos distintos: revísalas."
        );
        assert!(out.contains(&text), "{text}\n{out}");
        let eva = "correo,baja,permiso\neva@example.com,no,si\n";
        let out = report(&[base, eva], false).unwrap();
        let text = format!(
            "{first_row}Otra fila de esta lista con el mismo correo indica baja (lista 1, fila 3). Otra fila tiene el mismo correo y datos distintos: revísalas."
        );
        assert!(out.contains(&text), "{text}\n{out}");
        let unknown = "correo,baja,permiso\nana@example.com,,si\n";
        let out = report(&[eva, unknown, unknown, unknown, unknown], false).unwrap();
        assert!(out.contains("Esta fila no indica si hay baja."), "{out}");
        let row = CombinedRow {
            origin: ListOrigin { list: 1, row: 2 },
            contact: Some(1),
            class: ContactClass::Unique,
            eligible: false,
            exclusion_cause: Some(ExclusionCause::PermissionDenied),
            cause_origin: Some(CauseOrigin::OtherList),
            cause_rows: (2..=5).map(|list| ListOrigin { list, row: 2 }).collect(),
            position: None,
            stable_id: None,
        };
        assert_eq!(
            reason(&row),
            "Otras listas indican que no hay permiso (lista 2, fila 2; lista 3, fila 2; lista 4, fila 2 y 1 más)."
        );
    }

    #[test]
    fn flags_possible_same_person_across_lists() {
        let first = format!(
            "{HEADER}ana@example.com,Anabel,Árbol,no,si\nleo@example.com,Leocadio,Oesteña,no,si\n"
        );
        // Mismo nombre y empresa vacía (lista 2, fila 2) o igual (lista 2, fila 3); el
        // homónimo de otra empresa (lista 2, fila 4) no se marca.
        let second = format!(
            "{HEADER}anabel@example.com,ANABEL,,no,si\nleo2@example.com,Leocadio,oesteña,no,si\n\
             leo3@example.com,Leocadio,Céntrica,no,si\n"
        );
        let out = report(&[&first, &second], false).unwrap();
        for line in [
            "- posible misma persona: lista 1 fila 2 y lista 2 fila 2",
            "- posible misma persona: lista 1 fila 3 y lista 2 fila 3",
            "- Parejas con posible misma persona: 2 (aviso, no cambia los recuentos)",
            "- Contactos únicos (correos válidos distintos entre todas las listas): 5",
            "- Contactos que aparecen en más de una lista: 0",
        ] {
            has_line(&out, line);
        }
        assert!(!out.contains("lista 2 fila 4"), "{out}");
        assert_private(&out);

        let out = report(&[&first, &second], true).unwrap();
        assert_private(&out);
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let texts: Vec<_> = json["possible_same_person"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            texts,
            [
                "posible misma persona: lista 1 fila 2 y lista 2 fila 2",
                "posible misma persona: lista 1 fila 3 y lista 2 fila 3",
            ]
        );
        assert_eq!(json["possible_same_person"][1]["second"]["list"], 2);
        assert_eq!(json["summary"]["unique_contacts"], 5);
        assert_eq!(json["summary"]["eligible_contacts"], 5);
    }

    #[test]
    fn errors_name_the_list_but_not_the_file() {
        let eight = format!("{HEADER}{EIGHT}");
        let broken = format!("{HEADER}ana@example.com,Anabel\n");
        for (csvs, expected) in [
            (
                vec![eight.as_str(), broken.as_str()],
                "lista 2: no se pudo interpretar el archivo: Fila 2: número de columnas incorrecto",
            ),
            (
                vec![eight.as_str(), HEADER],
                "lista 2: el archivo no tiene filas de datos",
            ),
            (
                vec!["", eight.as_str()],
                "lista 1: no se pudo interpretar el archivo: CSV vacío",
            ),
            (
                vec![eight.as_str(), EIGHT],
                "lista 2: no se pudo interpretar el archivo: Falta la columna correo",
            ),
        ] {
            for json in [false, true] {
                let error = report(&csvs, json).unwrap_err();
                assert_eq!(error, expected);
                assert_private(&error);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("clientes-Anabel.csv");
        let present = dir.path().join("lista.csv");
        fs::write(&present, &eight).unwrap();
        let error = build(&[&present, &missing], false).unwrap_err();
        assert_eq!(error, "lista 2: no existe el archivo indicado");
    }

    #[test]
    fn long_combined_lists_show_only_rows_to_check() {
        let rows: String = (0..150)
            .map(|i| format!("contacto{i}@example.com,Anabel,Árbol,no,si\n"))
            .collect();
        let list = format!("{HEADER}{rows}");
        let out = report(&[&list, &list], false).unwrap();
        assert!(out.contains("Filas omitidas: 300."), "{out}");
        assert!(out.contains("No hay filas excluidas ni dudosas."), "{out}");
        has_line(
            &out,
            "- Contactos únicos (correos válidos distintos entre todas las listas): 150",
        );
        let json: serde_json::Value =
            serde_json::from_str(&report(&[&list, &list], true).unwrap()).unwrap();
        assert_eq!(json["rows"].as_array().unwrap().len(), 300);
        assert_eq!(json["rows"][150]["contact"], 1);
        assert_eq!(
            json["rows"][150]["reason"],
            "Todas las filas con este correo indican permiso y ninguna indica baja. Repite una fila anterior: es el mismo contacto."
        );
    }
}
