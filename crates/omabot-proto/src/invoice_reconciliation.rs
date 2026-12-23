//! Informe de conciliación sobre facturas Holded ya normalizadas.
//!
//! Este corte no importa archivos ni escribe contabilidad. Quien construye el informe
//! aporta el periodo de cada snapshot; el formato Holded disponible no contiene una fecha
//! fiable para inferirlo. Se conservan céntimos enteros y filas de origen, y se omiten las
//! claves de factura salvo que se soliciten expresamente.

use std::collections::BTreeMap;

use crate::holded_csv::{Invoice, Key, PaymentStatus};

/// Clasificación explícita de la fuente; el importador Holded actual no la proporciona.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocumentKind {
    Invoice,
    CreditNote,
    Cancelled,
    /// La fuente no permite distinguir el tipo con seguridad.
    Unclassified,
}

/// Documento normalizado junto al periodo que le asignó quien prepara el informe.
#[derive(Clone, Debug)]
pub struct PeriodInvoice<'a> {
    pub period: &'a str,
    /// Moneda declarada por la fuente; el importador Holded actual no la expone.
    pub currency: &'a str,
    /// Contexto de origen para impedir mezclar bases y sociedades distintas.
    pub database: &'a str,
    pub company: &'a str,
    /// Debe asignarse desde una fuente verificada; usa `Unclassified` si se desconoce.
    pub kind: DocumentKind,
    pub invoice: &'a Invoice,
}

/// Fila sintética del informe, apta para revisión sin exponer claves por defecto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportRow {
    pub period: String,
    pub currency: String,
    pub database: String,
    pub company: String,
    pub kind: DocumentKind,
    pub total_cents: i64,
    pub collected_cents: i64,
    pub balance_cents: i64,
    pub status: PaymentStatus,
    pub source_rows: Vec<usize>,
    pub identifier: Option<String>,
    pub discrepancies: Vec<&'static str>,
}

/// Totales separados por periodo, origen, sociedad, moneda y tipo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeriodTotal {
    pub total_cents: i64,
    pub collected_cents: i64,
    pub balance_cents: i64,
    pub documents: usize,
}

/// Informe en memoria derivado de entradas Holded normalizadas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconciliationReport {
    pub rows: Vec<ReportRow>,
    pub totals: BTreeMap<(String, String, String, String, DocumentKind), PeriodTotal>,
}

/// Construye un informe de revisión sin modificar las entradas ni la contabilidad.
pub fn build_report<'a>(
    invoices: impl IntoIterator<Item = PeriodInvoice<'a>>,
    include_identifiers: bool,
) -> ReconciliationReport {
    let mut report = ReconciliationReport::default();
    for item in invoices {
        let invoice = item.invoice;
        let currency = item.currency.to_ascii_uppercase();
        let database = item.database.to_owned();
        let company = item.company.to_owned();
        let total = report
            .totals
            .entry((
                item.period.to_owned(),
                database.clone(),
                company.clone(),
                currency.clone(),
                item.kind,
            ))
            .or_default();
        total.total_cents += invoice.total_cents;
        total.collected_cents += invoice.collected_cents;
        total.balance_cents += invoice.balance_cents;
        total.documents += 1;

        report.rows.push(ReportRow {
            period: item.period.to_owned(),
            currency,
            database,
            company,
            kind: item.kind,
            total_cents: invoice.total_cents,
            collected_cents: invoice.collected_cents,
            balance_cents: invoice.balance_cents,
            status: invoice.status,
            source_rows: invoice.source_rows.clone(),
            identifier: include_identifiers.then(|| format_key(&invoice.key)),
            discrepancies: discrepancy(invoice)
                .into_iter()
                .chain(document_discrepancy(item.kind))
                .collect(),
        });
    }
    report
}

fn discrepancy(invoice: &Invoice) -> Option<&'static str> {
    if invoice.status == PaymentStatus::ToVerify {
        Some("estado de cobro por verificar")
    } else if let Some(sum) = invoice.collected_cents.checked_add(invoice.balance_cents) {
        if sum != invoice.total_cents {
            Some("cobro y saldo no cuadran con el total")
        } else if invoice.status == PaymentStatus::Partial {
            Some("pago parcial")
        } else {
            None
        }
    } else {
        Some("cobro y saldo desbordan el rango de céntimos")
    }
}

fn document_discrepancy(kind: DocumentKind) -> Option<&'static str> {
    (kind == DocumentKind::Unclassified).then_some("tipo de documento por verificar")
}

fn format_key(key: &Key) -> String {
    format!("{}-{}-{}", key.year, key.series, key.number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holded_csv::read_export;

    #[test]
    fn reports_partial_payment_and_reviewable_source_without_identifier_by_default() {
        let export = read_export(
            "Ejercicio,Serie,Número,Base,IVA,Total,Cobrado,Estado\n2026,A,001,100.00,21.00,121.00,50.00,parcial",
        )
        .unwrap();
        let invoice = export.invoices.first().unwrap();
        let report = build_report(
            [PeriodInvoice {
                period: "2026-01",
                currency: "EUR",
                database: "demo",
                company: "sociedad-a",
                kind: DocumentKind::Invoice,
                invoice,
            }],
            false,
        );

        assert_eq!(report.rows[0].balance_cents, 7_100);
        assert_eq!(report.rows[0].collected_cents, 5_000);
        assert_eq!(report.rows[0].discrepancies, vec!["pago parcial"]);
        assert_eq!(report.rows[0].source_rows, vec![2]);
        assert_eq!(report.rows[0].identifier, None);
        assert_eq!(
            report.totals[&(
                "2026-01".into(),
                "demo".into(),
                "sociedad-a".into(),
                "EUR".into(),
                DocumentKind::Invoice,
            )]
                .balance_cents,
            7_100
        );
    }

    #[test]
    fn identifiers_are_opt_in_and_missing_payment_status_is_flagged() {
        let export =
            read_export("Ejercicio,Serie,Número,Base,IVA,Total\n2026,A,001,100.00,21.00,121.00")
                .unwrap();
        let invoice = export.invoices.first().unwrap();
        let report = build_report(
            [PeriodInvoice {
                period: "2026-02",
                currency: "EUR",
                database: "demo",
                company: "sociedad-a",
                kind: DocumentKind::Unclassified,
                invoice,
            }],
            true,
        );

        assert_eq!(report.rows[0].identifier.as_deref(), Some("2026-A-001"));
        assert_eq!(
            report.rows[0].discrepancies,
            vec![
                "estado de cobro por verificar",
                "tipo de documento por verificar",
            ]
        );
    }

    #[test]
    fn separates_company_and_document_kind_in_totals() {
        let export = read_export(
            "Ejercicio,Serie,Número,Base,IVA,Total,Cobrado,Estado\n2026,A,001,100.00,21.00,121.00,0.00,pendiente",
        )
        .unwrap();
        let invoice = export.invoices.first().unwrap();
        let report = build_report(
            [
                PeriodInvoice {
                    period: "2026-01",
                    currency: "EUR",
                    database: "demo",
                    company: "a",
                    kind: DocumentKind::Invoice,
                    invoice,
                },
                PeriodInvoice {
                    period: "2026-01",
                    currency: "EUR",
                    database: "demo",
                    company: "b",
                    kind: DocumentKind::Invoice,
                    invoice,
                },
                PeriodInvoice {
                    period: "2026-01",
                    currency: "EUR",
                    database: "demo",
                    company: "a",
                    kind: DocumentKind::CreditNote,
                    invoice,
                },
                PeriodInvoice {
                    period: "2026-01",
                    currency: "EUR",
                    database: "demo",
                    company: "a",
                    kind: DocumentKind::Cancelled,
                    invoice,
                },
            ],
            false,
        );

        assert_eq!(report.totals.len(), 4);
        assert_eq!(
            report.rows.iter().map(|row| row.total_cents).sum::<i64>(),
            48_400
        );
        assert_eq!(report.rows[0].kind, DocumentKind::Invoice);
    }

    #[test]
    fn overflow_in_payment_sum_is_reported_without_panicking() {
        let invoice = Invoice {
            key: Key {
                year: 2026,
                series: "A".into(),
                number: "001".into(),
            },
            line_count: 1,
            source_rows: vec![2],
            base_cents: None,
            vat_cents: None,
            total_cents: 0,
            collected_cents: i64::MAX,
            balance_cents: 1,
            status: PaymentStatus::Partial,
        };
        assert_eq!(
            discrepancy(&invoice),
            Some("cobro y saldo desbordan el rango de céntimos")
        );
    }
}
