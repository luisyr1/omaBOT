//! Informe local de exportaciones de facturas de Holded, Quipu y Odoo.

use std::{collections::BTreeMap, path::Path};

use omabot_proto::{
    holded_csv, invoice_reconciliation,
    odoo_csv::{self, DocumentKind as OdooKind, OdooInvoiceImport},
    quipu_csv,
};
use serde::Serialize;

use crate::Res;
use crate::local_csv::{MAX_BYTES, plain, read_csv_quiet};

const HELP: &str = "uso: omabot informe-facturas [--json] --archivo PLATAFORMA PERIODO MONEDA FICHERO [--archivo PLATAFORMA PERIODO MONEDA FICHERO …]\n     PLATAFORMA: holded, quipu u odoo; MONEDA: ISO 4217 o auto (solo Odoo)";

const ISO_CURRENCIES: &str = "AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BOV BRL BSD BTN BWP BYN BZD CAD CDF CHE CHF CHW CLF CLP CNY COP COU CRC CUC CUP CVE CZK DJF DKK DOP DZD EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD HKD HNL HRK HTG HUF IDR ILS INR IQD IRR ISK JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MXV MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP SZL THB TJS TMT TND TOP TRY TTD TWD TZS UAH UGX USD USN UYI UYU UYW UZS VED VES VND VUV WST XAF XAG XAU XBA XBB XBC XBD XCD XCG XDR XOF XPD XPF XPT XSU XTS XUA XXX YER ZAR ZMW ZWG ZWL";

#[derive(Clone, Debug, Serialize)]
struct Row {
    period: String,
    platform: &'static str,
    file: String,
    source_rows: Vec<usize>,
    currency: String,
    kind: &'static str,
    total_cents: i64,
    collected_cents: Option<i64>,
    balance_cents: Option<i64>,
    status: &'static str,
    discrepancies: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
struct Issue {
    period: String,
    platform: &'static str,
    file: String,
    row: usize,
    reason: String,
    other_origin: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct Total {
    period: String,
    platform: &'static str,
    file: String,
    currency: String,
    kind: &'static str,
    documents: usize,
    total_cents: i64,
    collected_cents: Option<i64>,
    balance_cents: Option<i64>,
    without_known_balance: usize,
}

#[derive(Clone, Debug, Serialize)]
struct Difference {
    previous_period: String,
    period: String,
    platform: &'static str,
    currency: String,
    kind: &'static str,
    total_difference_cents: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct DuplicateKey {
    platform: &'static str,
    period: String,
    year: String,
    series: String,
    number: String,
}

#[derive(Clone, Debug)]
struct Origin {
    file: String,
    row: usize,
}

#[derive(Default, Serialize)]
struct Report {
    rows: Vec<Row>,
    issues: Vec<Issue>,
    totals: Vec<Total>,
    differences: Vec<Difference>,
    #[serde(skip)]
    seen_documents: BTreeMap<DuplicateKey, Origin>,
}

struct Source<'a> {
    platform: &'static str,
    period: &'a str,
    currency: &'a str,
    path: &'a str,
}

pub(super) fn run(args: &[String]) -> Res<()> {
    let (json, sources) = parse(args)?;
    let mut report = Report::default();
    for source in sources {
        read_source(source, &mut report)?;
    }
    report.totals = build_totals(&report.rows)?;
    report.differences = build_differences(&report.totals)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", markdown(&report));
    }
    Ok(())
}

fn parse(args: &[String]) -> Res<(bool, Vec<Source<'_>>)> {
    let mut json = false;
    let mut entries: Vec<(&str, &str, &str, &str)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--archivo" if i + 4 < args.len() => {
                let platform = args[i + 1].to_ascii_lowercase();
                let platform = match platform.as_str() {
                    "holded" => "Holded",
                    "quipu" => "Quipu",
                    "odoo" => "Odoo",
                    _ => {
                        return Err(format!(
                            "plataforma desconocida «{}»; usa holded, quipu u odoo",
                            args[i + 1]
                        ));
                    }
                };
                let period = &args[i + 2];
                if month_index(period).is_none() {
                    return Err(format!(
                        "periodo no válido «{}»; usa AAAA-MM",
                        plain(period)
                    ));
                }
                let currency = &args[i + 3];
                let currency_ok = currency.eq_ignore_ascii_case("auto") && platform == "Odoo"
                    || is_iso_currency(currency);
                if !currency_ok {
                    return Err(format!(
                        "moneda no válida «{}»; no está en la lista ISO 4217{}",
                        plain(currency),
                        if platform == "Odoo" { " o auto" } else { "" }
                    ));
                }
                entries.push((platform, &args[i + 2], &args[i + 3], &args[i + 4]));
                i += 5;
            }
            "--help" | "-h" => return Err(HELP.into()),
            other => return Err(format!("opción inesperada «{}»\n{}", plain(other), HELP)),
        }
    }
    if entries.is_empty() {
        return Err(HELP.into());
    }
    let sources = entries
        .into_iter()
        .map(|(platform, period, currency, path)| Source {
            platform,
            period,
            currency,
            path,
        })
        .collect();
    Ok((json, sources))
}

fn read_source(source: Source<'_>, report: &mut Report) -> Res<()> {
    let text = read_csv_quiet(Path::new(source.path)).map_err(|e| {
        if matches!(e, crate::local_csv::ReadError::TooLarge) {
            format!(
                "{}: el archivo supera el límite de {} MiB",
                plain(source.path),
                MAX_BYTES / (1024 * 1024)
            )
        } else {
            e.describe(&plain(source.path))
        }
    })?;
    let file = Path::new(source.path)
        .file_name()
        .and_then(|s| s.to_str())
        .map(plain)
        .unwrap_or_else(|| "archivo.csv".into());
    match source.platform {
        "Holded" => {
            let export = holded_csv::read_export(&text).map_err(|e| format!("{}: {}", file, e))?;
            for _column in &export.unrecognized_columns {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: 1,
                    reason: "columna sin reconocer".into(),
                    other_origin: None,
                });
            }
            for issue in export.issues {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: issue.source_row,
                    reason: issue.reason.into(),
                    other_origin: None,
                });
            }
            let built = invoice_reconciliation::build_report(
                export
                    .invoices
                    .iter()
                    .map(|invoice| invoice_reconciliation::PeriodInvoice {
                        period: source.period,
                        currency: source.currency,
                        database: "Holded",
                        company: "no indicada",
                        kind: invoice_reconciliation::DocumentKind::Unclassified,
                        invoice,
                    }),
                false,
            );
            for (invoice, row) in export.invoices.iter().zip(built.rows) {
                add_document(
                    report,
                    DuplicateKey {
                        platform: source.platform,
                        period: source.period.into(),
                        year: invoice.key.year.to_string(),
                        series: invoice.key.series.clone(),
                        number: invoice.key.number.clone(),
                    },
                    Origin {
                        file: file.clone(),
                        row: *row.source_rows.first().unwrap_or(&1),
                    },
                    Row {
                        period: row.period,
                        platform: source.platform,
                        file: file.clone(),
                        source_rows: row.source_rows,
                        currency: known_currency(source.currency),
                        kind: "sin clasificar",
                        total_cents: row.total_cents,
                        collected_cents: (row.status != holded_csv::PaymentStatus::ToVerify)
                            .then_some(row.collected_cents),
                        balance_cents: (row.status != holded_csv::PaymentStatus::ToVerify)
                            .then_some(row.balance_cents),
                        status: row.status.as_text(),
                        discrepancies: row
                            .discrepancies
                            .iter()
                            .map(|message| (*message).to_owned())
                            .collect(),
                    },
                );
            }
        }
        "Quipu" => {
            let export = quipu_csv::read_export(&text).map_err(|e| format!("{}: {}", file, e))?;
            for _column in &export.unrecognized_columns {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: 1,
                    reason: "columna sin reconocer".into(),
                    other_origin: None,
                });
            }
            for issue in export.issues {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: issue.source_row,
                    reason: issue.reason.into(),
                    other_origin: None,
                });
            }
            for invoice in export.incomes {
                let discrepancies = match quipu_discrepancies(&invoice) {
                    Ok(discrepancies) => discrepancies,
                    Err(reason) => {
                        report.issues.push(Issue {
                            period: source.period.into(),
                            platform: source.platform,
                            file: file.clone(),
                            row: invoice.source_row,
                            reason,
                            other_origin: None,
                        });
                        continue;
                    }
                };
                add_document(
                    report,
                    DuplicateKey {
                        platform: source.platform,
                        period: source.period.into(),
                        year: invoice.key.year.to_string(),
                        series: invoice.key.series.clone(),
                        number: invoice.key.number.clone(),
                    },
                    Origin {
                        file: file.clone(),
                        row: invoice.source_row,
                    },
                    Row {
                        period: source.period.into(),
                        platform: source.platform,
                        file: file.clone(),
                        source_rows: vec![invoice.source_row],
                        currency: known_currency(source.currency),
                        kind: "sin clasificar",
                        total_cents: invoice.total_cents,
                        collected_cents: (invoice.status != quipu_csv::PaymentStatus::ToVerify)
                            .then_some(invoice.collected_cents),
                        balance_cents: (invoice.status != quipu_csv::PaymentStatus::ToVerify)
                            .then_some(invoice.balance_cents),
                        status: invoice.status.as_text(),
                        discrepancies,
                    },
                );
            }
        }
        "Odoo" => {
            let database = file.clone();
            let mut import = OdooInvoiceImport::default();
            let details = import
                .import_csv(&database, &text)
                .map_err(|e| format!("{}: {}", file, e))?;
            for duplicate in details.duplicates {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: duplicate.duplicate_line,
                    reason: "documento duplicado; se omite esta fila".into(),
                    other_origin: Some(format!("{} / fila {}", file, duplicate.first_line)),
                });
            }
            for rejected in details.rejected {
                report.issues.push(Issue {
                    period: source.period.into(),
                    platform: source.platform,
                    file: file.clone(),
                    row: rejected.line,
                    reason: rejected.reason.to_string(),
                    other_origin: None,
                });
            }
            for invoice in import.documents() {
                let kind = match invoice.kind() {
                    OdooKind::Invoice => "factura",
                    OdooKind::CreditNote => "abono",
                    OdooKind::Cancelled => "anulada",
                };
                let mut discrepancies = vec!["estado de cobro por verificar".to_owned()];
                if invoice.status() == odoo_csv::DocumentStatus::Cancelled {
                    discrepancies.push("documento anulado".into());
                }
                let key = invoice.key();
                add_document(
                    report,
                    DuplicateKey {
                        platform: source.platform,
                        period: source.period.into(),
                        year: String::new(),
                        series: format!("{}:{}", key.database(), key.company()),
                        number: key.reference().into(),
                    },
                    Origin {
                        file: file.clone(),
                        row: invoice.source_line(),
                    },
                    Row {
                        period: source.period.into(),
                        platform: source.platform,
                        file: file.clone(),
                        source_rows: vec![invoice.source_line()],
                        currency: invoice.currency().into(),
                        kind,
                        total_cents: invoice.total_cents(),
                        collected_cents: None,
                        balance_cents: None,
                        status: if invoice.status() == odoo_csv::DocumentStatus::Cancelled {
                            "anulada"
                        } else {
                            "por verificar"
                        },
                        discrepancies,
                    },
                );
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn known_currency(value: &str) -> String {
    if value.eq_ignore_ascii_case("auto") {
        "por verificar".into()
    } else {
        value.to_ascii_uppercase()
    }
}

fn is_iso_currency(value: &str) -> bool {
    ISO_CURRENCIES
        .split_ascii_whitespace()
        .any(|currency| currency.eq_ignore_ascii_case(value))
}

fn add_document(report: &mut Report, key: DuplicateKey, origin: Origin, row: Row) {
    if let Some(first) = report.seen_documents.get(&key) {
        report.issues.push(Issue {
            period: row.period,
            platform: row.platform,
            file: origin.file,
            row: origin.row,
            reason: "documento duplicado; se omite esta fila".into(),
            other_origin: Some(format!("{} / fila {}", first.file, first.row)),
        });
    } else {
        report.seen_documents.insert(key, origin);
        report.rows.push(row);
    }
}

fn quipu_discrepancies(invoice: &quipu_csv::Income) -> Res<Vec<String>> {
    let mut discrepancies = Vec::new();
    if invoice.status == quipu_csv::PaymentStatus::ToVerify {
        discrepancies.push("estado de cobro por verificar".into());
    } else {
        let sum = invoice
            .collected_cents
            .checked_add(invoice.balance_cents)
            .ok_or_else(|| "desbordamiento al sumar cobro y saldo de Quipu".to_owned())?;
        if sum != invoice.total_cents {
            discrepancies.push("cobro y saldo no cuadran con el total".into());
        }
    }
    if invoice.status == quipu_csv::PaymentStatus::Partial {
        discrepancies.push("pago parcial".into());
    }
    Ok(discrepancies)
}

fn build_totals(rows: &[Row]) -> Res<Vec<Total>> {
    type Key = (String, &'static str, String, String, &'static str);
    #[derive(Default)]
    struct Acc {
        documents: usize,
        total: i64,
        collected: i64,
        balance: i64,
        unknown: usize,
    }
    let mut grouped: BTreeMap<Key, Acc> = BTreeMap::new();
    for row in rows {
        let acc = grouped
            .entry((
                row.period.clone(),
                row.platform,
                row.file.clone(),
                row.currency.clone(),
                row.kind,
            ))
            .or_default();
        acc.documents += 1;
        acc.total = acc
            .total
            .checked_add(row.total_cents)
            .ok_or("desbordamiento al sumar totales de facturas")?;
        if let Some(value) = row.collected_cents {
            acc.collected = acc
                .collected
                .checked_add(value)
                .ok_or("desbordamiento al sumar cobros")?;
        }
        if let Some(value) = row.balance_cents {
            acc.balance = acc
                .balance
                .checked_add(value)
                .ok_or("desbordamiento al sumar saldos")?;
        }
        if row.collected_cents.is_none() || row.balance_cents.is_none() {
            acc.unknown += 1;
        }
    }
    Ok(grouped
        .into_iter()
        .map(|((period, platform, file, currency, kind), acc)| Total {
            period,
            platform,
            file,
            currency,
            kind,
            documents: acc.documents,
            total_cents: acc.total,
            collected_cents: (acc.unknown == 0).then_some(acc.collected),
            balance_cents: (acc.unknown == 0).then_some(acc.balance),
            without_known_balance: acc.unknown,
        })
        .collect())
}

fn month_index(period: &str) -> Option<i32> {
    let (year, month) = period.split_once('-')?;
    if year.len() != 4 || month.len() != 2 {
        return None;
    }
    let year = year.parse::<i32>().ok()?;
    let month = month.parse::<i32>().ok()?;
    (1..=12).contains(&month).then_some(year * 12 + month - 1)
}

fn build_differences(totals: &[Total]) -> Res<Vec<Difference>> {
    type Key = (&'static str, String, &'static str, i32);
    let mut grouped: BTreeMap<Key, (String, i64)> = BTreeMap::new();
    for total in totals {
        let Some(month) = month_index(&total.period) else {
            continue;
        };
        let key = (total.platform, total.currency.clone(), total.kind, month);
        let entry = grouped.entry(key).or_insert((total.period.clone(), 0));
        entry.1 = entry
            .1
            .checked_add(total.total_cents)
            .ok_or("desbordamiento al calcular diferencias de periodo")?;
    }
    let mut differences = Vec::new();
    for ((platform, currency, kind, month), (period, total)) in &grouped {
        if let Some((previous_period, previous_total)) =
            grouped.get(&(*platform, currency.clone(), *kind, *month - 1))
        {
            differences.push(Difference {
                previous_period: previous_period.clone(),
                period: period.clone(),
                platform,
                currency: currency.clone(),
                kind,
                total_difference_cents: total
                    .checked_sub(*previous_total)
                    .ok_or("desbordamiento en diferencia de periodos")?,
            });
        }
    }
    Ok(differences)
}

fn markdown(report: &Report) -> String {
    let mut out = String::from(
        "# Informe de facturas\n\n| Periodo | Plataforma | Archivo | Fila(s) | Moneda | Tipo | Total | Cobrado | Saldo | Estado | Discrepancia |\n|---|---|---|---:|---|---|---:|---:|---:|---|---|\n",
    );
    for row in &report.rows {
        let rows = row
            .source_rows
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            plain(&row.period),
            row.platform,
            row.file,
            rows,
            row.currency,
            row.kind,
            money(row.total_cents),
            row.collected_cents
                .map(money)
                .unwrap_or_else(|| "por verificar".into()),
            row.balance_cents
                .map(money)
                .unwrap_or_else(|| "por verificar".into()),
            row.status,
            if row.discrepancies.is_empty() {
                "—".into()
            } else {
                row.discrepancies.join("; ")
            }
        ));
    }
    out.push_str("\n## Totales\n\n| Periodo | Plataforma | Archivo | Moneda | Tipo | Documentos | Total | Cobrado | Saldo | Sin saldo conocido |\n|---|---|---|---|---|---:|---:|---:|---:|---:|\n");
    for total in &report.totals {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            total.period,
            total.platform,
            total.file,
            total.currency,
            total.kind,
            total.documents,
            money(total.total_cents),
            total
                .collected_cents
                .map(money)
                .unwrap_or_else(|| "por verificar".into()),
            total
                .balance_cents
                .map(money)
                .unwrap_or_else(|| "por verificar".into()),
            total.without_known_balance
        ));
    }
    if !report.differences.is_empty() {
        out.push_str("\n## Diferencias entre periodos consecutivos\n\n| Periodo anterior | Periodo | Plataforma | Moneda | Tipo | Diferencia total |\n|---|---|---|---|---|---:|\n");
        for diff in &report.differences {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                diff.previous_period,
                diff.period,
                diff.platform,
                diff.currency,
                diff.kind,
                money(diff.total_difference_cents)
            ));
        }
    }
    if !report.issues.is_empty() {
        out.push_str("\n## Incidencias\n\n");
        for issue in &report.issues {
            out.push_str(&format!(
                "- {} / {} / fila {}: {}{}\n",
                issue.platform,
                issue.file,
                issue.row,
                plain(&issue.reason),
                issue
                    .other_origin
                    .as_ref()
                    .map(|origin| format!(" (primera aparición: {})", origin))
                    .unwrap_or_default()
            ));
        }
    }
    out.push_str(
        "\nLos identificadores de factura se omiten. Las monedas no se convierten ni se mezclan.\n",
    );
    out
}

fn money(cents: i64) -> String {
    let absolute = cents.unsigned_abs();
    format!(
        "{}{}.{:02}",
        if cents < 0 { "-" } else { "" },
        absolute / 100,
        absolute % 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source<'a>(platform: &'static str, path: &'a str) -> Source<'a> {
        Source {
            platform,
            period: "2026-01",
            currency: "EUR",
            path,
        }
    }

    fn model_row(
        period: &str,
        file: &str,
        currency: &str,
        kind: &'static str,
        total_cents: i64,
        balance_cents: Option<i64>,
    ) -> Row {
        Row {
            period: period.into(),
            platform: "Holded",
            file: file.into(),
            source_rows: vec![2],
            currency: currency.into(),
            kind,
            total_cents,
            collected_cents: balance_cents.map(|_| 0),
            balance_cents,
            status: "por verificar",
            discrepancies: vec![],
        }
    }

    #[test]
    fn parser_accepts_the_documented_file_form_with_currency() {
        let args = ["--archivo", "holded", "2026-01", "EUR", "holded.csv"].map(str::to_owned);
        let (json, sources) = parse(&args).unwrap();
        assert!(!json);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].platform, "Holded");
        assert_eq!(sources[0].currency, "EUR");
        assert_eq!(sources[0].path, "holded.csv");
    }

    #[test]
    fn currency_must_be_iso_4217_or_auto_for_odoo() {
        let valid = ["--archivo", "holded", "2026-01", "eur", "a.csv"].map(str::to_owned);
        assert!(parse(&valid).is_ok());
        let not_iso = ["--archivo", "holded", "2026-01", "abc", "a.csv"].map(str::to_owned);
        assert!(parse(&not_iso).is_err());
        for currency in ["XCG", "ZWG"] {
            let args = ["--archivo", "holded", "2026-01", currency, "a.csv"].map(str::to_owned);
            assert!(parse(&args).is_ok(), "debe aceptar {currency}");
        }
        let invalid = ["--archivo", "holded", "2026-01", "auto", "a.csv"].map(str::to_owned);
        assert!(parse(&invalid).is_err());
        let odoo = ["--archivo", "odoo", "2026-01", "auto", "a.csv"].map(str::to_owned);
        assert!(parse(&odoo).is_ok());
        let malformed = ["--archivo", "odoo", "2026-01", "EURO", "a.csv"].map(str::to_owned);
        assert!(parse(&malformed).is_err());
    }

    #[test]
    fn quipu_sum_overflow_is_a_controlled_error() {
        let invoice = quipu_csv::Income {
            key: quipu_csv::Key {
                year: 2026,
                series: "A".into(),
                number: "001".into(),
            },
            source_row: 2,
            base_cents: None,
            vat_cents: None,
            total_cents: 0,
            collected_cents: i64::MAX,
            balance_cents: 1,
            status: quipu_csv::PaymentStatus::Partial,
        };
        assert!(
            quipu_discrepancies(&invoice)
                .unwrap_err()
                .contains("desbordamiento")
        );
    }

    #[test]
    fn quipu_import_overflow_is_reported_with_file_and_row() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "Ejercicio,Serie,Número,Total,Cobrado,Estado\n2026,A,001,92233720368547758.07,-0.01,parcial",
        )
        .unwrap();
        let path = file.path().to_str().unwrap();
        let mut report = Report::default();
        read_source(source("Quipu", path), &mut report).unwrap();
        assert!(report.rows.is_empty());
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].row, 2);
        assert_eq!(
            report.issues[0].file,
            file.path().file_name().unwrap().to_string_lossy()
        );
        assert!(report.issues[0].reason.contains("saldo"));
    }

    #[test]
    fn signed_money_keeps_negative_subunit_amounts() {
        assert_eq!(money(-50), "-0.50");
        assert_eq!(money(-12_100), "-121.00");
    }

    #[test]
    fn missing_payment_and_cancelled_odoo_have_unknown_balance_and_json_null() {
        let holded = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            holded.path(),
            "Ejercicio,Serie,Número,Base,IVA,Total\n2026,A,001,100.00,21.00,121.00",
        )
        .unwrap();
        let odoo = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(odoo.path(), "Número,Sociedad,Tipo,Estado,Moneda,Importe total\nF/002,Sociedad de prueba,out_invoice,cancel,EUR,50.00").unwrap();
        let mut report = Report::default();
        read_source(
            source("Holded", holded.path().to_str().unwrap()),
            &mut report,
        )
        .unwrap();
        read_source(source("Odoo", odoo.path().to_str().unwrap()), &mut report).unwrap();
        assert_eq!(report.rows[0].collected_cents, None);
        assert_eq!(report.rows[0].balance_cents, None);
        assert_eq!(report.rows[1].kind, "anulada");
        assert_eq!(report.rows[1].balance_cents, None);
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"balance_cents\":null"));
        assert!(
            report.rows[1]
                .discrepancies
                .contains(&"documento anulado".into())
        );
    }

    #[test]
    fn totals_are_per_file_currency_and_kind_and_count_unknown_balances() {
        let rows = vec![
            model_row("2026-01", "a.csv", "EUR", "factura", 10_000, Some(2_000)),
            model_row("2026-01", "a.csv", "EUR", "factura", 5_000, None),
            model_row("2026-01", "a.csv", "EUR", "abono", -1_000, None),
            model_row("2026-01", "b.csv", "USD", "anulada", 2_500, None),
        ];
        let totals = build_totals(&rows).unwrap();
        assert_eq!(totals.len(), 3);
        let invoices = totals.iter().find(|total| total.kind == "factura").unwrap();
        assert_eq!(invoices.total_cents, 15_000);
        assert_eq!(invoices.balance_cents, None);
        assert_eq!(invoices.without_known_balance, 1);
        assert!(
            totals
                .iter()
                .any(|total| total.currency == "USD" && total.kind == "anulada")
        );
    }

    #[test]
    fn duplicate_key_reports_both_sources_without_echoing_number() {
        let csv = "Ejercicio,Serie,Número,Base,IVA,Total,Cobrado,Estado\n2026,A,001,100.00,21.00,121.00,50.00,parcial";
        let first = tempfile::NamedTempFile::new().unwrap();
        let second = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(first.path(), csv).unwrap();
        std::fs::write(second.path(), csv).unwrap();
        let mut report = Report::default();
        read_source(
            source("Holded", first.path().to_str().unwrap()),
            &mut report,
        )
        .unwrap();
        read_source(
            source("Holded", second.path().to_str().unwrap()),
            &mut report,
        )
        .unwrap();
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.issues.len(), 1);
        assert!(report.issues[0].other_origin.is_some());
        assert!(!markdown(&report).contains("001"));
    }

    #[test]
    fn differences_only_compare_calendar_consecutive_periods_for_same_platform_currency() {
        let rows = vec![
            model_row("2026-01", "jan.csv", "EUR", "factura", 10_000, Some(0)),
            model_row("2026-02", "feb.csv", "EUR", "factura", 12_500, Some(0)),
            model_row("2026-03", "mar.csv", "USD", "factura", 15_000, Some(0)),
            model_row("2026-04", "apr.csv", "EUR", "factura", 20_000, Some(0)),
            Row {
                platform: "Quipu",
                ..model_row("2026-02", "q.csv", "EUR", "factura", 99_000, Some(0))
            },
        ];
        let totals = build_totals(&rows).unwrap();
        let differences = build_differences(&totals).unwrap();
        assert_eq!(differences.len(), 1);
        assert_eq!(differences[0].total_difference_cents, 2_500);
        assert_eq!(differences[0].previous_period, "2026-01");
    }

    #[test]
    fn all_reconciliation_discrepancies_survive_conversion() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "Ejercicio,Serie,Número,Base,IVA,Total\n2026,A,001,100.00,21.00,121.00",
        )
        .unwrap();
        let mut report = Report::default();
        read_source(source("Holded", file.path().to_str().unwrap()), &mut report).unwrap();
        assert_eq!(
            report.rows[0].discrepancies,
            vec![
                "estado de cobro por verificar",
                "tipo de documento por verificar"
            ]
        );
    }

    #[test]
    fn unknown_holded_and_quipu_columns_are_reported_without_echoing_names() {
        let holded = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(holded.path(), "Ejercicio,Serie,Número,Base,IVA,Total,Campo identificativo\n2026,A,001,100.00,21.00,121.00,valor-secreto").unwrap();
        let quipu = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            quipu.path(),
            "Número,Ejercicio,Total,Campo identificativo\n001,2026,121.00,valor-secreto",
        )
        .unwrap();
        let mut report = Report::default();
        read_source(
            source("Holded", holded.path().to_str().unwrap()),
            &mut report,
        )
        .unwrap();
        read_source(source("Quipu", quipu.path().to_str().unwrap()), &mut report).unwrap();
        assert_eq!(report.issues.len(), 2);
        assert!(report.issues.iter().all(|issue| issue.row == 1));
        let output = markdown(&report);
        assert_eq!(output.matches("columna sin reconocer").count(), 2);
        assert!(!output.contains("Campo identificativo"));
        assert!(!output.contains("valor-secreto"));
    }

    #[test]
    fn holded_report_keeps_tax_total_partial_payment_and_source_row() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "Ejercicio,Serie,Número,Base,IVA,Total,Cobrado,Estado\n2026,A,001,100.00,21.00,121.00,50.00,parcial").unwrap();
        let path = file.path().to_str().unwrap();
        let mut report = Report::default();
        read_source(source("Holded", path), &mut report).unwrap();
        let row = &report.rows[0];
        assert_eq!(row.total_cents, 12_100);
        assert_eq!(row.collected_cents, Some(5_000));
        assert_eq!(row.balance_cents, Some(7_100));
        assert_eq!(row.source_rows, vec![2]);
        assert_eq!(row.status, "parcial");
    }

    #[test]
    fn quipu_accepts_reordered_columns_and_decimal_comma() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "Estado;Total;Número;Ejercicio;Cobrado\nparcial;121,00;001;2026;50,00",
        )
        .unwrap();
        let path = file.path().to_str().unwrap();
        let mut report = Report::default();
        read_source(source("Quipu", path), &mut report).unwrap();
        let row = &report.rows[0];
        assert_eq!(
            (row.total_cents, row.collected_cents, row.balance_cents),
            (12_100, Some(5_000), Some(7_100))
        );
        assert_eq!(row.source_rows, vec![2]);
    }

    #[test]
    fn repeated_identical_source_becomes_a_keyed_duplicate_issue() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "Ejercicio,Serie,Número,Base,IVA,Total,Cobrado,Estado\n2026,A,001,100.00,21.00,121.00,50.00,parcial").unwrap();
        let path = file.path().to_str().unwrap();
        let mut report = Report::default();
        read_source(source("Holded", path), &mut report).unwrap();
        read_source(source("Holded", path), &mut report).unwrap();
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].row, 2);
        assert_eq!(
            report.issues[0].other_origin.as_deref(),
            Some(format!("{} / fila 2", report.issues[0].file).as_str())
        );
    }

    #[test]
    fn odoo_duplicate_within_file_reports_both_rows_without_reference() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "Número,Sociedad,Tipo,Estado,Moneda,Importe total\nF/001,Sociedad de prueba,out_invoice,posted,EUR,121.00\nF/001,Sociedad de prueba,out_invoice,posted,EUR,121.00").unwrap();
        let mut report = Report::default();
        read_source(source("Odoo", file.path().to_str().unwrap()), &mut report).unwrap();
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].row, 3);
        assert!(
            report.issues[0]
                .other_origin
                .as_ref()
                .unwrap()
                .ends_with("fila 2")
        );
        assert!(!markdown(&report).contains("F/001"));
    }
}
