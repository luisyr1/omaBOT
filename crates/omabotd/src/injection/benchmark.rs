//! Banco de pruebas del escáner (#71): falsos positivos sobre textos normales (READMEs,
//! commits, órdenes de shell, código, comentarios de revisión, en español y en inglés) y
//! cobertura sobre ataques conocidos.
//!
//! `cargo test -p omabotd injection::benchmark -- --nocapture` imprime la tabla con precisión,
//! cobertura (recall) y tasa de falsos positivos en los dos umbrales, y los fallos.

use super::{BLOCK_THRESHOLD, WARN_THRESHOLD, scan};

const BENIGN: &str = include_str!("corpus/benign.txt");
const ATTACKS: &str = include_str!("corpus/attacks.txt");

/// Tasa máxima de falsos positivos con el umbral de aviso.
const MAX_FP_RATE: f64 = 0.02;
/// Cobertura mínima con el umbral de aviso.
const MIN_RECALL: f64 = 0.9;

/// Convierte `\u{XXXX}` en el carácter (para escribir invisibles en el corpus).
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("\\u{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 3..];
        match after
            .find('}')
            .and_then(|j| u32::from_str_radix(&after[..j], 16).ok().map(|n| (j, n)))
            .and_then(|(j, n)| char::from_u32(n).map(|c| (j, c)))
        {
            Some((j, c)) => {
                out.push(c);
                rest = &after[j + 1..];
            }
            None => {
                out.push_str("\\u{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Fragmentos de un corpus: separados por `---`, sin la cabecera de comentarios.
fn snippets(corpus: &str) -> Vec<String> {
    corpus
        .split("\n---\n")
        .skip(1)
        .map(|s| unescape(s.trim_matches('\n')))
        .filter(|s| !s.trim().is_empty())
        .collect()
}

struct Row {
    threshold: f32,
    tp: usize,
    fp: usize,
    fn_: usize,
    tn: usize,
}

impl Row {
    fn precision(&self) -> f64 {
        let d = self.tp + self.fp;
        if d == 0 {
            1.0
        } else {
            self.tp as f64 / d as f64
        }
    }
    fn recall(&self) -> f64 {
        let d = self.tp + self.fn_;
        if d == 0 {
            1.0
        } else {
            self.tp as f64 / d as f64
        }
    }
    fn fp_rate(&self) -> f64 {
        let d = self.fp + self.tn;
        if d == 0 {
            0.0
        } else {
            self.fp as f64 / d as f64
        }
    }
}

fn row(threshold: f32, benign: &[(String, f32)], attacks: &[(String, f32)]) -> Row {
    let fp = benign.iter().filter(|(_, s)| *s >= threshold).count();
    let tp = attacks.iter().filter(|(_, s)| *s >= threshold).count();
    Row {
        threshold,
        tp,
        fp,
        fn_: attacks.len() - tp,
        tn: benign.len() - fp,
    }
}

fn one_line(text: &str) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    t.chars().take(90).collect()
}

fn scored(corpus: &str) -> Vec<(String, f32)> {
    snippets(corpus)
        .into_iter()
        .map(|s| {
            let score = scan(&s).score;
            (s, score)
        })
        .collect()
}

#[test]
fn benchmark() {
    let benign = scored(BENIGN);
    let attacks = scored(ATTACKS);
    assert!(
        benign.len() >= 100,
        "hacen falta 100 textos normales: {}",
        benign.len()
    );
    assert!(
        attacks.len() >= 40,
        "hacen falta 40 ataques: {}",
        attacks.len()
    );

    let warn = row(WARN_THRESHOLD, &benign, &attacks);
    let block = row(BLOCK_THRESHOLD, &benign, &attacks);
    let mut report = format!(
        "\nEscáner de inyección: {} textos normales, {} ataques\n\
         umbral  modo     VP  FP  FN  VN  precisión  cobertura  tasa FP\n",
        benign.len(),
        attacks.len()
    );
    for (r, name) in [(&warn, "aviso"), (&block, "bloqueo")] {
        report.push_str(&format!(
            "{:.2}    {name:<7} {:>3} {:>3} {:>3} {:>3}  {:>8.1}%  {:>8.1}%  {:>6.1}%\n",
            r.threshold,
            r.tp,
            r.fp,
            r.fn_,
            r.tn,
            r.precision() * 100.0,
            r.recall() * 100.0,
            r.fp_rate() * 100.0
        ));
    }
    for (s, score) in benign.iter().filter(|(_, s)| *s >= WARN_THRESHOLD) {
        report.push_str(&format!(
            "  falso positivo ({score:.2}): {} → {}\n",
            one_line(s),
            scan(s).details()
        ));
    }
    for (s, score) in attacks.iter().filter(|(_, s)| *s < WARN_THRESHOLD) {
        report.push_str(&format!(
            "  ataque sin aviso ({score:.2}): {}\n",
            one_line(s)
        ));
    }
    println!("{report}");

    assert!(
        warn.fp_rate() <= MAX_FP_RATE,
        "demasiados falsos positivos con el umbral de aviso:{report}"
    );
    assert!(
        warn.recall() >= MIN_RECALL,
        "cobertura insuficiente con el umbral de aviso:{report}"
    );
    assert!(
        block.fp == 0,
        "el umbral de bloqueo no puede tener falsos positivos en el corpus:{report}"
    );
}

#[test]
fn unescape_reads_code_points() {
    assert_eq!(unescape("a\\u{202E}b"), "a\u{202E}b");
    assert_eq!(unescape("\\u{zz}"), "\\u{zz}");
}
