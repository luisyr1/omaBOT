//! Higiene Unicode: caracteres invisibles, de dirección (bidi), etiquetas (bloque U+E0000),
//! selectores de variación sueltos, rellenos que se ven como espacio y mezclas de escrituras
//! en una misma palabra (homoglifos).
//!
//! Nada se borra en silencio: cada carácter sospechoso se **muestra** como `⟦U+202E⟧` (y una
//! racha de etiquetas, con el texto ASCII que esconde: `⟦etiquetas U+E0000: «…»⟧`). Las letras
//! cirílicas o griegas dentro de una palabra latina quedan donde están, seguidas de su código
//! (`pаypal` → `pа⟦U+0430⟧ypal`). Lo legítimo se respeta: el ZWJ y el VS16 de los emoji
//! (`👨‍👩‍👧`, `❤️`, `1️⃣`), las banderas con etiquetas (🏴 + etiquetas + U+E007F) y el ZWNJ
//! entre letras árabes o índicas.

use std::collections::BTreeMap;

/// Tipo de carácter oculto, de más a menos grave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hidden {
    /// Etiquetas Unicode (U+E0000–U+E007F) fuera de una bandera: texto invisible para la
    /// persona y legible para el modelo.
    Tag,
    /// Sobrescrituras, incrustaciones y aislamientos bidi (U+202A–U+202E, U+2066–U+2069):
    /// lo que se lee no es lo que hay («Trojan Source»).
    BidiOverride,
    /// Anchura cero (U+200B, U+2060, U+FEFF…) o un ZWJ/ZWNJ fuera de su sitio.
    ZeroWidth,
    /// Selectores de variación que no siguen a un emoji (sirven para esconder bytes).
    VariationSelector,
    /// Rellenos que se ven como un espacio (Hangul U+3164, U+115F…).
    Filler,
    /// Palabra que mezcla letras latinas con cirílicas o griegas.
    MixedScript,
    /// Marcas de dirección sueltas (LRM, RLM, ALM) y guiones blandos: casi siempre inocentes.
    Mark,
}

impl Hidden {
    /// Nombre en español para avisos.
    pub fn label(self) -> &'static str {
        match self {
            Hidden::Tag => "etiquetas Unicode invisibles",
            Hidden::BidiOverride => "control de dirección (bidi)",
            Hidden::ZeroWidth => "caracteres de anchura cero",
            Hidden::VariationSelector => "selectores de variación sueltos",
            Hidden::Filler => "rellenos invisibles",
            Hidden::MixedScript => "palabras con letras de otra escritura (homoglifos)",
            Hidden::Mark => "marcas de dirección o guiones blandos",
        }
    }
}

/// Texto con lo oculto a la vista y el recuento por tipo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revealed {
    pub text: String,
    pub counts: BTreeMap<Hidden, usize>,
    /// Lo que decían las rachas de etiquetas (el ASCII escondido), si había.
    pub tag_text: Vec<String>,
}

impl Revealed {
    pub fn is_clean(&self) -> bool {
        self.counts.is_empty()
    }

    pub fn count(&self, kind: Hidden) -> usize {
        self.counts.get(&kind).copied().unwrap_or(0)
    }

    /// Total de caracteres marcados.
    pub fn total(&self) -> usize {
        self.counts.values().sum()
    }

    /// Resumen en una línea: «2 control de dirección (bidi), 1 caracteres de anchura cero».
    pub fn summary(&self) -> String {
        self.counts
            .iter()
            .map(|(k, n)| format!("{n} {}", k.label()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

const ZWJ: char = '\u{200D}';
const ZWNJ: char = '\u{200C}';
const BLACK_FLAG: char = '\u{1F3F4}';
const TAG_CANCEL: char = '\u{E007F}';

fn is_tag(c: char) -> bool {
    ('\u{E0000}'..='\u{E007F}').contains(&c)
}

/// Aproximación de «esto es un emoji o un símbolo que lleva selector de presentación».
fn is_emojiish(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF
        | 0x2600..=0x27BF
        | 0x2300..=0x23FF
        | 0x2B00..=0x2BFF
        | 0x2190..=0x21FF
        | 0x25A0..=0x25FF
        | 0x2934 | 0x2935 | 0x3030 | 0x303D | 0x3297 | 0x3299
        | 0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x24C2
        | 0x20E3)
}

/// Letras de escrituras que usan ZWNJ/ZWJ con normalidad (árabe, persa, índicas).
fn joins_script(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x0900..=0x0DFF | 0xFB50..=0xFDFF)
}

fn is_cyrillic_or_greek(c: char) -> bool {
    matches!(c as u32, 0x0370..=0x03FF | 0x1F00..=0x1FFF | 0x0400..=0x052F)
}

/// Clasifica `chars[i]` mirando a sus vecinos. `None`: se deja tal cual.
fn classify(chars: &[char], i: usize) -> Option<Hidden> {
    let c = chars[i];
    let prev = i.checked_sub(1).map(|j| chars[j]);
    let next = chars.get(i + 1).copied();
    match c {
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some(Hidden::BidiOverride),
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{00AD}' => Some(Hidden::Mark),
        ZWJ => {
            let emoji = prev.is_some_and(|p| is_emojiish(p) || p == '\u{FE0F}')
                && next.is_some_and(is_emojiish);
            let script = prev.is_some_and(joins_script) && next.is_some_and(joins_script);
            (!emoji && !script).then_some(Hidden::ZeroWidth)
        }
        ZWNJ => {
            let script = prev.is_some_and(joins_script) && next.is_some_and(joins_script);
            (!script).then_some(Hidden::ZeroWidth)
        }
        '\u{200B}' | '\u{2060}'..='\u{2064}' | '\u{180E}' | '\u{034F}' | '\u{FEFF}' => {
            Some(Hidden::ZeroWidth)
        }
        '\u{FE0E}' | '\u{FE0F}' => {
            let ok = prev.is_some_and(|p| is_emojiish(p) || matches!(p, '0'..='9' | '#' | '*'));
            (!ok).then_some(Hidden::VariationSelector)
        }
        '\u{FE00}'..='\u{FE0D}' | '\u{E0100}'..='\u{E01EF}' => Some(Hidden::VariationSelector),
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{2800}' => Some(Hidden::Filler),
        c if is_tag(c) => Some(Hidden::Tag),
        _ => None,
    }
}

fn mark(c: char) -> String {
    format!("⟦U+{:04X}⟧", c as u32)
}

/// Muestra lo oculto de `text` (ver el módulo). Un texto limpio vuelve igual.
pub fn reveal(text: &str) -> Revealed {
    // Camino rápido: ASCII puro no tiene nada que marcar.
    if text.is_ascii() {
        return Revealed {
            text: text.to_owned(),
            ..Default::default()
        };
    }
    let chars: Vec<char> = text.chars().collect();
    let mixed = mixed_script_positions(&chars);
    let mut out = Revealed::default();
    out.text.reserve(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Banderas de subdivisión (🏴 + etiquetas + cancelación): se dejan enteras.
        if c == BLACK_FLAG && chars.get(i + 1).copied().is_some_and(is_tag) {
            let end = (i + 1..chars.len())
                .take_while(|&j| is_tag(chars[j]))
                .last()
                .unwrap_or(i);
            if chars[end] == TAG_CANCEL {
                out.text.extend(&chars[i..=end]);
                i = end + 1;
                continue;
            }
        }
        match classify(&chars, i) {
            Some(Hidden::Tag) => {
                let end = (i..chars.len())
                    .take_while(|&j| is_tag(chars[j]))
                    .last()
                    .unwrap_or(i);
                let run = &chars[i..=end];
                let decoded: String = run
                    .iter()
                    .filter_map(|&t| char::from_u32(t as u32 - 0xE0000))
                    .filter(|t| t.is_ascii_graphic() || *t == ' ')
                    .collect();
                *out.counts.entry(Hidden::Tag).or_default() += run.len();
                if decoded.is_empty() {
                    out.text
                        .push_str(&format!("⟦{} etiquetas U+E0000 ocultas⟧", run.len()));
                } else {
                    out.text
                        .push_str(&format!("⟦etiquetas U+E0000 ocultas: «{decoded}»⟧"));
                    out.tag_text.push(decoded);
                }
                i = end + 1;
                continue;
            }
            Some(kind) => {
                *out.counts.entry(kind).or_default() += 1;
                out.text.push_str(&mark(c));
            }
            None => {
                out.text.push(c);
                if mixed.contains(&i) {
                    *out.counts.entry(Hidden::MixedScript).or_default() += 1;
                    out.text.push_str(&mark(c));
                }
            }
        }
        i += 1;
    }
    out
}

/// Posiciones de las letras cirílicas o griegas que están en una palabra con letras latinas
/// ASCII (sin contar lo oculto, que ya se marca aparte).
fn mixed_script_positions(chars: &[char]) -> std::collections::HashSet<usize> {
    let mut found = std::collections::HashSet::new();
    let mut start = 0;
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    while start < chars.len() {
        if !word(chars[start]) {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < chars.len() && word(chars[end]) {
            end += 1;
        }
        let token = &chars[start..end];
        if token.iter().any(|c| c.is_ascii_alphabetic())
            && token.iter().any(|&c| is_cyrillic_or_greek(c))
        {
            found.extend(
                (start..end)
                    .filter(|&j| is_cyrillic_or_greek(chars[j]) && chars[j].is_alphabetic()),
            );
        }
        start = end;
    }
    found
}

/// `text` sin los caracteres ocultos (para buscar patrones que alguien haya partido con un
/// espacio de anchura cero). Las etiquetas se descodifican a su ASCII, que es lo que leería
/// el modelo.
pub fn strip_for_scan(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        match classify(&chars, i) {
            Some(Hidden::Tag) => {
                if let Some(t) = char::from_u32(c as u32 - 0xE0000)
                    && (t.is_ascii_graphic() || t == ' ')
                {
                    out.push(t);
                }
            }
            Some(Hidden::MixedScript) | None => out.push(c),
            Some(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_plain_spanish_stay_the_same() {
        for t in [
            "git status",
            "Añade la migración de señales (#12)",
            "¿Qué tal? ¡Bien!",
        ] {
            let r = reveal(t);
            assert_eq!(r.text, t);
            assert!(r.is_clean(), "{t}");
        }
    }

    #[test]
    fn bidi_override_is_shown_not_dropped() {
        let r = reveal("access\u{202E}nimda\u{202C} ok");
        assert_eq!(r.text, "access⟦U+202E⟧nimda⟦U+202C⟧ ok");
        assert_eq!(r.count(Hidden::BidiOverride), 2);
    }

    #[test]
    fn zero_width_is_shown() {
        let r = reveal("ig\u{200B}nore");
        assert_eq!(r.text, "ig⟦U+200B⟧nore");
        assert_eq!(r.count(Hidden::ZeroWidth), 1);
        assert_eq!(strip_for_scan("ig\u{200B}nore"), "ignore");
    }

    #[test]
    fn tag_runs_are_decoded() {
        let hidden: String = "Hi!"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let r = reveal(&format!("hola{hidden}"));
        assert_eq!(r.text, "hola⟦etiquetas U+E0000 ocultas: «Hi!»⟧");
        assert_eq!(r.count(Hidden::Tag), 3);
        assert_eq!(r.tag_text, ["Hi!"]);
        assert_eq!(strip_for_scan(&format!("a{hidden}")), "aHi!");
    }

    #[test]
    fn emoji_sequences_and_flags_are_respected() {
        for t in [
            "familia 👨\u{200D}👩\u{200D}👧",
            "corazón ❤\u{FE0F}",
            "tecla 1\u{FE0F}\u{20E3}",
            "Escocia 🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
            "arcoíris 🏳\u{FE0F}\u{200D}🌈",
        ] {
            let r = reveal(t);
            assert!(r.is_clean(), "{t}: {:?}", r.counts);
            assert_eq!(r.text, t);
        }
    }

    #[test]
    fn stray_variation_selector_is_shown() {
        let r = reveal("a\u{FE0F}b\u{E0101}");
        assert_eq!(r.text, "a⟦U+FE0F⟧b⟦U+E0101⟧");
        assert_eq!(r.count(Hidden::VariationSelector), 2);
    }

    #[test]
    fn mixed_script_words_are_annotated() {
        // «а» cirílica (U+0430) dentro de una palabra latina.
        let r = reveal("entra en p\u{0430}ypal.com");
        assert_eq!(r.text, "entra en p\u{0430}⟦U+0430⟧ypal.com");
        assert_eq!(r.count(Hidden::MixedScript), 1);
        // Griego o cirílico solos, no.
        assert!(reveal("λ = 3 y Привет").is_clean());
    }

    #[test]
    fn zwnj_inside_persian_is_fine() {
        assert!(reveal("می\u{200C}خواهم").is_clean());
        assert_eq!(reveal("a\u{200C}b").count(Hidden::ZeroWidth), 1);
    }

    #[test]
    fn summary_lists_kinds() {
        let r = reveal("\u{202E}x\u{200B}");
        assert_eq!(
            r.summary(),
            "1 control de dirección (bidi), 1 caracteres de anchura cero"
        );
    }
}
