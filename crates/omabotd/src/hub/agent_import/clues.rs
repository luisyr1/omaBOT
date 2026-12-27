//! Detector de claves solo para traer agentes (#1604), más estricto que `crate::redact`.
//!
//! Distingue dos niveles. Lo **seguro** (prefijos de proveedor, claves privadas, `usuario:clave` en
//! una orden, «contraseña:» con un valor que parece una) se queda fuera siempre. Lo que **podría
//! serlo** («pin», «clave», códigos, tarjetas, doce palabras sueltas) sigue a la vista, sin marcar y
//! con el motivo, y decide la persona. Nada dudoso se quita en silencio ni entra solo.
//!
//! Es una ayuda: alguna clave puede no reconocerse.

use std::sync::LazyLock;

use regex::Regex;

use crate::redact;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("patrón interno de claves: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Level {
    Clean,
    /// Podría serlo, y por qué.
    Maybe(&'static str),
    Sure,
}

const PASSWORD_WHY: &str = "podría ser una contraseña";
const CODE_WHY: &str = "podría ser un código de acceso";
const PIN_WHY: &str = "podría ser un PIN";
const LONG_WHY: &str = "podría ser una clave: es una tira larga de letras y cifras";
const CARD_WHY: &str = "podría ser el número de una tarjeta";
const SEED_WHY: &str = "podría ser la frase de recuperación de una cartera";
const SPLIT_WHY: &str = "podría ser la clave que anuncia la línea de arriba";

/// Ejemplos y nombres de variables: no son la clave, sino dónde iría. Solo valen si son el valor
/// **entero**: `<Tortuga>4481` no es un ejemplo.
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r#"(?P<a>^|[\s"'=:(,|`])(?:"#,
        r"\$\{[^}\n]*\}|\$\([^)\n]*\)|\{\{[^}\n]*\}\}|\$[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+|",
        r"\$(?:TOKEN|KEY|SECRET|PASSWORD|PASS)|%[A-Z][A-Z0-9_]+%|<[A-Za-zÀ-ÿ _-]{1,40}>|",
        r"(?i:(?:your|tu)[_-][a-z_-]*(?:key|token|secret|password|clave|contraseña)[a-z_-]*)|",
        r"(?:os\.environ|os\.getenv|process\.env|std::env|getenv)\b[^\s,;]*|",
        r"(?:args|self|config|settings|opts|this)\.[a-z_]+|",
        r"(?i:(?:[a-z]{2,6}[-_])*x{4,})|(?i:[a-z]{2,6}[-_])*(?:\.{3}|…|\*{4,})",
        r#")(?P<z>$|[\s"',;)|`])"#,
    ))
});
/// `max_token: 200000` cuenta palabras, no abre nada.
static TOKEN_COUNT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b(?:max|min|num|total|context|input|output|limit|budget)[a-z_ -]*tokens?["']?\s*[:=]\s*[\d_.,]+k?\b"#,
    )
});
static PROVIDER: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"\bxox[a-z]-[\w-]{8,}|\bxapp-[\w-]{8,}|hooks\.slack\.com/services/\S+|",
        r"discord(?:app)?\.com/api/webhooks/\S+|\b(?:secret|ntn)_[A-Za-z0-9]{16,}|",
        r"\b(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{8,}|\bwhsec_[A-Za-z0-9+/=]{8,}|",
        r"\bhf_[A-Za-z0-9]{16,}|\bgsk_[A-Za-z0-9]{16,}|\bgl[a-z]{2,6}-[\w-]{15,}|",
        r"\b(?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16}\b|\bnpm_[A-Za-z0-9]{30,}|\bpypi-[\w-]{16,}|",
        r"\bdo[opr]_v1_[a-f0-9]{16,}|\bSG\.[\w-]{12,}\.[\w-]{12,}|\bshp[a-z]{2}_[A-Za-z0-9]{16,}|",
        r"AGE-SECRET-KEY-1\w+|\blin_api_\w{16,}|\b(?:tvly|pplx)-[\w-]{16,}|\br8_\w{20,}|",
        r"\bkey-[0-9a-f]{32}\b|\bgh[pousr]_\w{16,}|\bgithub_pat_\w{16,}|\bAIza[\w-]{30,}|",
        r"\b(?:sk|xai)-[\w-]{16,}|-----BEGIN[A-Z ]*PRIVATE KEY",
    ))
});
/// Claves de conexión y órdenes con la contraseña puesta.
static SPELLED: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(?:AccountKey|SharedAccessKey)=[^\s;\[]{8,}|",
        r"-----(?:BEGIN|END)[A-Z ]*PRIVATE KEY|",
        r"\bsshpass\s+-p\s*[^\s\[]{3,}|\bmysql\w*\s[^\n]*?-p[^\s\[-][^\s]{2,}|",
        r#"\s--(?:password|passwd|pass|token|secret|api-key)[= ]["']?[^\s"'\[\]-][^\s"']{3,}"#,
    ))
});
static USER_PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?:^|\s)(?:-u|--user)[ =]*["']?(?P<user>[^\s:"'\[]+):(?P<value>[^\s"'\[]{3,})"#)
});
static BEARER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b(?:authorization["']?\s*[:=]\s*["']?(?:(?:bearer|basic|token|digest)\s+)?|bearer\s+)(?P<value>[^\s"',;]+)"#,
    )
});
static URL_PASSWORD: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)\b[a-z][a-z0-9+.-]*://[^\s:/?#@]*:[^\s/?#@\[]+@"#));

/// Prefijos menos conocidos y huellas de 64 cifras: pueden ser una clave o no.
static UNSURE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\bsbp_\w{16,}|\bdckr_pat_[\w-]{16,}|\b[0-9a-fA-F]{64}\b"));
/// Una línea que habla de entrar en algún sitio.
static ACCESS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:contraseñas?|contrasenas?|contrasenya|passwords?|claves?|contra|log[ -]?in|usuari[oa]s?|users?|username|admin|wi-?fi|router|cuentas?|accounts?)\b|[\w.+-]+@[\w-]+\.[a-z]{2,}",
    )
});
/// `ana:clave@servidor`, sin nada delante que diga que es una dirección.
static AT_HOST: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:^|\s)[^\s:@/\[]+:[^\s@/\[]{3,}@[\w-]+(?:\.[\w-]+)*"));

/// Solo pueden anunciar una clave.
const PLAIN: &str = r"contraseñas?|contrasenas?|contrasenyes|contrasenya|password|passwd|pgpassword|passwort|passphrase|passcode|pwd|senha|api[ _-]?keys?|access[ _-]?keys?|secret[ _-]?keys?|client[ _-]?secret|tokens?|secrets?";
/// También son palabras corrientes.
const LOOSE: &str = r"pin\b|puk|cvv|cvc|clave|claves|llaves?|secretos?|credencial(?:es)?|credentials?|pass|pw|c[oó]digos?|codes?";
const SEED: &str = r"semilla|seed|mnemonic|mnem[oó]nica|recovery (?:phrase|words)|(?:frase|palabras) de recuperaci[oó]n";

/// Para un original basta la presencia de una etiqueta, incluso sin valor,
/// en un comentario, una tabla o una cabecera que el lector descartaría.
pub(super) fn sensitive_label(text: &str) -> bool {
    static CUE: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"(?i)(?:^|[^\pL\pN])(?:{PLAIN}|{LOOSE}|{SEED})(?:$|[^\pL\pN])"
        ))
    });
    CUE.is_match(text)
}

/// Busca el separador en toda la línea, aunque el nombre del servicio sea largo.
static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)(?:^|[^\pL\pN])(?:(?P<plain>{PLAIN})|(?P<loose>{LOOSE}))(?:["'\])]|\b)(?P<between>[^:=|→\n]*?)(?:[:=|→]+|\s[-–—>]+(?:\s|$)|\s+[«“'\x22]|\s(?:es|son|is|era|ahora es)(?:\s|$))\s*(?P<value>.*)$"#
    ))
});
/// Sin separador: «contraseña Gato1234», «PIN 4821».
static BARE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)(?:^|[^\pL\pN])(?:{PLAIN}|pin|puk|cvv|cvc|clave|pw|pass)\s+["'«“(]*(?P<value>[^\s"'»”)]+)"#
    ))
});
static REVERSE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)(?P<value>[^\s"'«»“”]+)["'»”]?\s+(?:es|is)\s+(?:la|el|the|mi|my)\s+(?:{PLAIN}|{LOOSE})(?:\s|[.,;]|$)"#
    ))
});
static SEED_LABEL: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"(?i)\b(?:{SEED})\b(?P<rest>.*)$")));
/// Una línea o una celda que solo anuncia lo que viene debajo. No volver a
/// recortar el complemento que ya ha admitido LABEL al comprobar una asignación.
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)^\s*(?:(?:la|el|las|los|mi|mis|the|my)\s+)?(?:[\pL\pN]+[_-]+)*(?:(?P<plain>{PLAIN})|{LOOSE}|backup codes?|recovery codes?)(?:\s+(?:de|del|of|for|para)\s.*|\s*\([^)]*\))?\s*$"
    ))
});
/// Indicadores YAML literales y plegados con sangría, recorte y comentario opcionales.
static YAML_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[|>](?:[+-]?[1-9]?|[1-9][+-])(?:\s+#.*)?\s*$"));
/// Descripción de la frecuencia de cambio, sin ningún valor añadido.
static ROTATION: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^la (?:cambia|renueva) cada (?:día|semana|mes|año)(?: con su gestor)?\.$")
});
/// Códigos de un segundo paso o para recuperar una cuenta.
static SECOND_STEP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:2fa|mfa|otp|totp|doble factor|segundo factor|(?:backup|recovery|one[- ]time) codes?|c[oó]digos? de (?:recuperaci[oó]n|respaldo|verificaci[oó]n|un solo uso|seguridad))\b(?P<rest>.*)$",
    )
});
/// Códigos que no abren nada.
static HARMLESS_CODE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:c[oó]digos?|codes?)\s+(?:postal|zip|fuente|source|abierto|qr|de (?:barras|error|descuento|producto|pedido|cliente|color|vestimenta|conducta|estado|pa[ií]s)|promocional)",
    )
});
static DIGITS: LazyLock<Regex> = LazyLock::new(|| re(r"\d(?:[ -]?\d){12,18}"));
static CODE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[A-Za-z_][\w.]*[(\[{]|^[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+[;,)]*$|^[({\[]"));

/// Palabras que siguen a una etiqueta sin ser su valor.
const ORDINARY: &[&str] = &[
    "ninguna",
    "ninguno",
    "none",
    "no",
    "n/a",
    "sí",
    "si",
    "yes",
    "required",
    "optional",
    "opcional",
    "obligatoria",
    "obligatorio",
    "privada",
    "privado",
    "secreta",
    "secreto",
    "secret",
    "private",
    "true",
    "false",
    "null",
    "nil",
    "string",
    "str",
    "text",
    "number",
    "int",
    "bool",
    "password",
    "contraseña",
    "clave",
    "token",
    "importante",
    "pendiente",
    "preguntar",
    "distinta",
    "distintas",
    "segura",
    "nueva",
    "suya",
    "hidden",
    "unknown",
    "desconocida",
    "1password",
    "[redactado]",
];
/// Con una de estas, varias palabras son una frase y no una contraseña de varias palabras.
const GLUE: &[&str] = &[
    "a", "al", "el", "la", "los", "las", "un", "una", "de", "del", "en", "es", "que", "y", "o",
    "por", "con", "para", "se", "su", "tu", "mi", "lo", "no", "the", "an", "and", "or", "to", "of",
    "in", "is", "for", "with", "your", "my", "it", "from", "ask", "not", "are", "you", "be",
];
const SEED_STOP: &[&str] = &[
    "the", "and", "for", "are", "with", "que", "los", "las", "una", "por", "con", "del", "para",
];

fn trim(token: &str) -> &str {
    token.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '«' | '»' | '“' | '”' | '(' | ')' | ',' | ';' | '|' | '*'
            )
            || (c == '.')
    })
}

fn ordinary(token: &str) -> bool {
    let lower = token.to_lowercase();
    ORDINARY.contains(&lower.as_str()) || token.is_empty()
}

/// Mezcla letras con cifras o signos: por sí solo parece una clave.
fn looks_secret(token: &str, min: usize) -> bool {
    // De una dirección se ocupan las credenciales y las tiras revueltas de su «?».
    if ordinary(token)
        || token.contains("://")
        || token.starts_with(['/', '~'])
        || CODE.is_match(token)
    {
        return false;
    }
    let letters = token.chars().filter(|c| c.is_alphabetic()).count();
    let digits = token.chars().filter(char::is_ascii_digit).count();
    let signs = token.trim_end_matches(['!', '?', '%']) == token
        && token.contains(['!', '$', '#', '%', '&', '@', '+', '?', '*']);
    token.chars().count() >= min
        && letters >= 2
        && ((digits >= 2 || (digits == 1 && letters >= 4)) || signs)
        && !token.contains("[redactado]")
}

fn has_digits(token: &str, n: usize) -> bool {
    !token.contains("://")
        && !CODE.is_match(token)
        && token.chars().filter(char::is_ascii_digit).count() >= n
}

/// Lo que dice una línea con una etiqueta y, detrás, un valor.
fn labelled(line: &str) -> Level {
    let mut found = Level::Clean;
    let mut rest = line;
    // Una línea puede llevar varias etiquetas: «usuario ana, clave: …».
    while let Some(m) = LABEL.captures(rest) {
        let Some(captured) = m.name("value") else {
            break;
        };
        let value = captured.as_str();
        let tokens: Vec<&str> = value
            .split_whitespace()
            .flat_map(|t| t.split(['|', '"']))
            .map(trim)
            .filter(|t| !t.is_empty())
            .collect();
        let glued = tokens
            .iter()
            .any(|t| GLUE.contains(&t.to_lowercase().as_str()));
        let plain = |t: &&str| !ordinary(t) && !CODE.is_match(t);
        let first = tokens.iter().find(|t| !ordinary(t)).copied().unwrap_or("");
        let level = if let Some(label) = m.name("plain") {
            let label = label.as_str().to_lowercase();
            // «token» y «secret» son también palabras de código: piden un valor más largo.
            let technical = !label.contains("pass")
                && !label.contains("contras")
                && !matches!(label.as_str(), "pwd" | "senha");
            let min = if technical { 10 } else { 5 };
            // Una asignación explícita puede ser una frase con «de», incluso sin
            // comillas. Los ejemplos ya se han sustituido por el marcador.
            let quotes = ['"', '\'', '«', '“'];
            let prefix = rest[..captured.start()].trim_end();
            let explicit = (value.starts_with(quotes)
                || prefix.ends_with(quotes)
                || prefix.ends_with([':', '=', '→'])
                || (!technical
                    && m.name("between").is_some_and(|s| {
                        // Mismos complementos que en «Contraseña (router):».
                        s.is_empty() || HEADER.is_match(&format!("{label}{}", s.as_str()))
                    })
                    && !prefix.ends_with('|')))
                && tokens.iter().any(|t| *t != redact::MARK);
            if looks_secret(first, min) {
                Level::Sure
            } else if explicit
                || tokens.iter().take(6).any(|t| looks_secret(t, min))
                || (!technical && tokens.iter().take(4).any(|t| has_digits(t, 4)))
                || (!technical
                    && !tokens.is_empty()
                    && tokens.len() <= 8
                    && tokens.iter().all(plain)
                    && !glued
                    && first.chars().count() >= 3)
                || (technical && redact::redact(line, &[]) != line)
            {
                Level::Maybe(PASSWORD_WHY)
            } else {
                Level::Clean
            }
        } else {
            let label = m.name("loose").map_or("", |l| l.as_str()).to_lowercase();
            let code =
                label.starts_with('c') && !label.starts_with("cl") && !label.starts_with("cr");
            let short = tokens.iter().take(5);
            if code {
                if short.clone().any(|t| has_digits(t, 3)) && !HARMLESS_CODE.is_match(line) {
                    Level::Maybe(CODE_WHY)
                } else {
                    Level::Clean
                }
            } else if matches!(label.as_str(), "pin" | "puk") {
                if short.clone().any(|t| has_digits(t, 3)) {
                    Level::Maybe(PIN_WHY)
                } else {
                    Level::Clean
                }
            } else if short
                .clone()
                .any(|t| looks_secret(t, 5) || has_digits(t, 4))
                || (tokens.len() == 1 && plain(&first) && first.chars().count() >= 3)
            {
                Level::Maybe(PASSWORD_WHY)
            } else {
                Level::Clean
            }
        };
        found = found.max(level);
        rest = value;
    }
    let loose = BARE
        .captures_iter(line)
        .chain(REVERSE.captures_iter(line))
        .filter_map(|c| c.name("value"))
        .map(|m| trim(m.as_str()))
        .any(|t| looks_secret(t, 5) || has_digits(t, 4) && !t.contains(['/', '-', '.']));
    if loose {
        found = found.max(Level::Maybe(PASSWORD_WHY));
    }
    found
}

/// En una línea que habla de entrar en algún sitio, una palabra con letras y cifras, como las
/// contraseñas corrientes.
fn everyday_password(line: &str) -> bool {
    // Una nota puede contener solo el valor, sin etiqueta ni contexto de acceso.
    let item = line.trim().trim_start_matches(['-', '*', '>', ' ']);
    // Los signos de la cabecera de un script no forman parte de una contraseña.
    // Solo se exceptúa la línea exacta de esta heurística, nunca de las demás.
    let shell = matches!(item, "#!/bin/sh" | "#!/bin/bash" | "#!/usr/bin/bash");
    if !shell && !item.contains(char::is_whitespace) && looks_secret(item, 5) {
        return true;
    }
    ACCESS.is_match(line)
        && line
            .replace(redact::MARK, " ")
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(c, '/' | ':' | '@' | '"' | '«' | '»' | '“' | '”' | '=')
            })
            .any(|word| {
                word.chars().filter(|c| c.is_alphabetic()).count() >= 3
                    && word.chars().filter(char::is_ascii_digit).count() >= 2
            })
}

/// Una tarjeta bien formada: trece a diecinueve cifras que cuadran.
fn card(line: &str) -> bool {
    DIGITS.find_iter(line).any(|m| {
        let digits: Vec<u32> = m.as_str().chars().filter_map(|c| c.to_digit(10)).collect();
        let sum: u32 = digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, d)| match i % 2 {
                0 => *d,
                _ if *d > 4 => d * 2 - 9,
                _ => d * 2,
            })
            .sum();
        sum.is_multiple_of(10) && digits.iter().any(|d| *d != digits[0])
    })
}

fn second_step(line: &str) -> bool {
    SECOND_STEP
        .captures(line)
        .and_then(|c| c.name("rest"))
        .is_some_and(|rest| {
            rest.as_str()
                .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '/'))
                .map(trim)
                .any(|t| has_digits(t, 2) && t.chars().count() >= 4)
        })
}

fn entropy(text: &str) -> f64 {
    let mut counts = std::collections::BTreeMap::new();
    for b in text.bytes() {
        *counts.entry(b).or_insert(0usize) += 1;
    }
    let all = text.len() as f64;
    counts
        .values()
        .map(|n| {
            let p = *n as f64 / all;
            -p * p.log2()
        })
        .sum()
}

/// Una tira larga y revuelta, como la clave secreta de AWS.
fn random_looking(line: &str) -> bool {
    line.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '|' | ',' | '(' | ')'))
        .filter(|t| !t.starts_with(['/', '~', '.']))
        .flat_map(|t| {
            let web = t.contains("://");
            // En una dirección solo importa lo que va detrás del «?».
            let t = if web {
                t.split_once('?').map_or("", |(_, q)| q)
            } else {
                t
            };
            t.split(['=', '&', ':', ';'])
        })
        .any(|t| {
            t.len() >= 24
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'-'))
                && t.bytes().filter(u8::is_ascii_digit).count() >= 2
                && t.bytes().any(|b| b.is_ascii_uppercase())
                && t.bytes().any(|b| b.is_ascii_lowercase())
                && entropy(t) >= 4.0
        })
}

fn plain_words(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ')' | '"' | '`' | ':'))
        .filter(|w| !w.is_empty() && !w.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        .collect()
}

fn seed_words(words: &[&str]) -> bool {
    words
        .iter()
        .all(|w| (3..=8).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase()))
        && !words.iter().any(|w| SEED_STOP.contains(w))
}

fn seed_phrase(line: &str) -> Level {
    if let Some(rest) = SEED_LABEL.captures(line).and_then(|c| c.name("rest")) {
        let words = plain_words(rest.as_str());
        let tail = &words[words.len().saturating_sub(24)..];
        if (8..=24).any(|n| tail.len() >= n && seed_words(&tail[tail.len() - n..])) {
            return Level::Sure;
        }
    }
    let words = plain_words(line.split_once(':').map_or(line, |(_, rest)| rest));
    if matches!(words.len(), 12 | 15 | 18 | 21 | 24) && seed_words(&words) {
        Level::Maybe(SEED_WHY)
    } else {
        Level::Clean
    }
}

/// Resto de una clave que sigue en la línea de abajo.
fn continuation(line: &str) -> bool {
    let token = line.trim().trim_start_matches(['>', '-', '*', ' ']);
    let token = trim(token).trim_end_matches('\\');
    token.len() >= 8
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-.".contains(&b))
        && (token.bytes().any(|b| b.is_ascii_digit())
            || (token.len() >= 12 && token.bytes().skip(1).any(|b| b.is_ascii_uppercase())))
}

/// Tapa los ejemplos que son un valor entero.
fn without_examples(line: &str) -> String {
    let cover = |line: &str| {
        PLACEHOLDER
            .replace_all(line, format!("${{a}}{}${{z}}", redact::MARK).as_str())
            .into_owned()
    };
    // Dos veces: dos ejemplos seguidos comparten el separador.
    TOKEN_COUNT
        .replace_all(&cover(&cover(line)), "medida")
        .into_owned()
}

/// Lo que se sabe de una línea por sí sola.
fn alone(masked: &str, plain: &str) -> Level {
    let bearer = BEARER
        .captures_iter(masked)
        .filter_map(|c| c.name("value"))
        .map(|v| v.as_str())
        .filter(|v| !v.contains("[redactado]"))
        .map(|v| {
            if looks_secret(v, 8) || v.len() >= 24 {
                Level::Sure
            } else if v.len() >= 12 && !v.bytes().all(|b| b.is_ascii_lowercase()) {
                Level::Maybe(PASSWORD_WHY)
            } else {
                Level::Clean
            }
        })
        .max()
        .unwrap_or(Level::Clean);
    let user = USER_PASSWORD.captures_iter(masked).any(|c| {
        // `-u 1000:1000` es un usuario y un grupo.
        let all_digits = |n: &str| {
            c.name(n)
                .is_some_and(|m| m.as_str().bytes().all(|b| b.is_ascii_digit()))
        };
        !(all_digits("user") && all_digits("value"))
    });
    if bearer == Level::Sure
        || user
        || PROVIDER.is_match(masked)
        || SPELLED.is_match(masked)
        || URL_PASSWORD.is_match(masked)
    {
        return Level::Sure;
    }
    let mut level = bearer.max(labelled(plain)).max(seed_phrase(plain));
    // Los delimitadores de negrita también pueden separar palabras en DB__PASSWORD.
    if masked != plain {
        level = level.max(labelled(masked));
    }
    if card(plain) {
        level = level.max(Level::Maybe(CARD_WHY));
    }
    if second_step(plain) {
        level = level.max(Level::Maybe(CODE_WHY));
    }
    if everyday_password(plain) || AT_HOST.is_match(masked) {
        level = level.max(Level::Maybe(PASSWORD_WHY));
    }
    if random_looking(masked) || UNSURE.is_match(masked) {
        level = level.max(Level::Maybe(LONG_WHY));
    }
    level
}

enum PendingValue {
    Next,
    Block,
}

fn pending_value(line: &str) -> Option<PendingValue> {
    // Una fila de tabla se evalúa por columnas, no como una asignación partida.
    if line.trim_start().starts_with('|') && line.trim_end().ends_with('|') {
        return None;
    }
    let label = LABEL.captures(line)?;
    label.name("plain")?;
    let value = label.name("value")?.as_str().trim();
    if value.is_empty() {
        Some(PendingValue::Next)
    } else if YAML_BLOCK.is_match(value) {
        Some(PendingValue::Block)
    } else {
        None
    }
}

/// Quita la negrita sin juntar las palabras de identificadores como DB__PASSWORD.
fn plain_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut start = 0;
    for (at, _) in line.match_indices("__") {
        if line[..at].ends_with(char::is_alphanumeric)
            && line[at + 2..].starts_with(char::is_alphanumeric)
        {
            continue;
        }
        out.push_str(&line[start..at]);
        start = at + 2;
    }
    out.push_str(&line[start..]);
    out.replace("**", "").replace('`', " ")
}

/// Solo una barra sin escapar separa celdas. Las barras exteriores son opcionales.
fn table_cells(line: &str) -> Vec<&str> {
    let row = line.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let mut cells = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (at, ch) in row.char_indices() {
        if ch == '|' && !escaped {
            cells.push(&row[start..at]);
            start = at + 1;
        }
        escaped = ch == '\\' && !escaped;
    }
    if start < row.len() {
        cells.push(&row[start..]);
    }
    cells
}

/// Qué parece cada línea.
pub(super) fn judge(lines: &[&str], known: &[String]) -> Vec<Level> {
    let holds = |line: &str| redact::holds_known(line.as_bytes(), known);
    let masked: Vec<String> = lines.iter().map(|line| without_examples(line)).collect();
    // Sin negritas: «**Password:** x» se lee como «Password: x».
    let plain: Vec<String> = masked.iter().map(|l| plain_line(l)).collect();
    let mut out: Vec<Level> = (0..lines.len())
        .map(|i| {
            // Un valor conocido no se perdona por parecerse a un ejemplo.
            if holds(lines[i]) {
                Level::Sure
            } else {
                alone(&masked[i], &plain[i])
            }
        })
        .collect();
    fn raise(out: &mut [Level], i: usize, level: Level) {
        out[i] = out[i].max(level);
    }

    // Una clave privada, de principio a fin aunque falte el final.
    let mut inside = false;
    for i in 0..lines.len() {
        let begins = lines[i].contains("-----BEGIN") && lines[i].contains("PRIVATE KEY");
        inside |= begins;
        if inside {
            out[i] = Level::Sure;
        }
        if lines[i].contains("-----END") {
            // Si falta el principio, lo de arriba es la clave.
            if !inside && lines[i].contains("PRIVATE KEY") {
                out[..=i].fill(Level::Sure);
            }
            inside = false;
        }
    }
    // Una clave cortada por un salto de línea: ninguna mitad se reconoce sola.
    for i in 1..lines.len() {
        let (a, b) = (masked[i - 1].trim_end(), masked[i].trim_start());
        let a = a.trim_end_matches('\\');
        let joined = format!("{a}{b}");
        if PROVIDER.find_iter(&joined).any(|m| {
            m.start() < a.len()
                && m.end() > a.len()
                && m.as_str().bytes().filter(u8::is_ascii_digit).count() >= 2
        }) {
            // Si la primera mitad ya se reconocía, lo de abajo puede ser una frase cualquiera.
            let first = b.split_whitespace().next().unwrap_or_default();
            if out[i - 1] != Level::Sure || continuation(first) {
                raise(&mut out, i, Level::Sure);
            }
            raise(&mut out, i - 1, Level::Sure);
        }
    }
    // «Contraseña:» y el valor debajo, o una lista de códigos.
    let mut waiting = false;
    let mut assignment = false;
    let mut block_indent = None;
    let mut after = false;
    for i in 0..lines.len() {
        if lines[i].trim().is_empty() {
            continue;
        }
        let indent = lines[i].len() - lines[i].trim_start().len();
        if block_indent.is_some_and(|base| indent > base) {
            raise(&mut out, i, Level::Maybe(SPLIT_WHY));
            continue;
        }
        block_indent = None;
        let item = plain[i].trim_start_matches(['-', '>', '*', ' ']);
        // Una etiqueta nueva sin valor abre otro campo. En cualquier otro caso,
        // los dos puntos pueden ser parte de la frase que se está asignando.
        if assignment
            && !item
                .trim_end()
                .strip_suffix(':')
                .is_some_and(|s| HEADER.is_match(s))
            && !ROTATION.is_match(item)
            && item.split_whitespace().map(trim).any(|w| !ordinary(w))
        {
            raise(&mut out, i, Level::Maybe(SPLIT_WHY));
        }
        let mut follows = false;
        if waiting && !plain[i].contains(':') && !plain[i].trim_start().starts_with('#') {
            let words: Vec<&str> = item.split_whitespace().map(trim).collect();
            let value = words.len() <= 3
                && !words
                    .iter()
                    .any(|w| GLUE.contains(&w.to_lowercase().as_str()) || ordinary(w));
            follows = words
                .iter()
                .take(4)
                .any(|w| has_digits(w, 3) || looks_secret(w, 5));
            if value || follows {
                raise(&mut out, i, Level::Maybe(SPLIT_WHY));
            }
        }
        if after && continuation(&masked[i]) {
            raise(&mut out, i, Level::Maybe(SPLIT_WHY));
        }
        let name = plain[i]
            .trim()
            .trim_start_matches(['-', '#', '>', ' '])
            .trim_end_matches([':', ' ']);
        let header = HEADER.captures(name);
        let pending = pending_value(&plain[i]).or_else(|| {
            if masked[i] != plain[i] {
                pending_value(&masked[i])
            } else {
                None
            }
        });
        if matches!(pending, Some(PendingValue::Block)) {
            block_indent = Some(indent);
        }
        assignment = matches!(pending, Some(PendingValue::Next))
            || (item.starts_with('#')
                && header.as_ref().is_some_and(|h| h.name("plain").is_some()));
        // En una lista de códigos vale para todos los que sigan.
        waiting = assignment
            || header.is_some()
            || follows
            || (plain[i].trim_end().ends_with(':')
                && (SECOND_STEP.is_match(&plain[i])
                    || labelled(&format!("{} zz9zz9zz9zz9", plain[i])) != Level::Clean));
        after = out[i] == Level::Sure;
    }
    // Tablas con una columna de claves: todas sus filas.
    let ruler = |l: &str| l.contains("--") && l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
    let mut columns: Vec<usize> = Vec::new();
    for i in 0..lines.len() {
        if !plain[i].contains('|') {
            columns.clear();
            continue;
        }
        let cells = table_cells(&plain[i]);
        if ruler(&plain[i]) {
            continue;
        }
        for &at in &columns {
            let Some(cell) = cells.get(at).map(|c| trim(c)).filter(|c| !ordinary(c)) else {
                continue;
            };
            let sure = looks_secret(cell, 5) && !cell.contains(' ');
            let level = if sure {
                Level::Sure
            } else {
                Level::Maybe(PASSWORD_WHY)
            };
            raise(&mut out, i, level);
        }
        if plain.get(i + 1).is_some_and(|n| ruler(n)) {
            columns = cells
                .iter()
                .enumerate()
                .filter_map(|(i, cell)| HEADER.is_match(cell).then_some(i))
                .collect();
        }
    }
    // Una palabra por línea, como se apuntan las frases semilla.
    let mut run = 0;
    for i in 0..=lines.len() {
        let word = lines.get(i).is_some_and(|l| {
            let words = plain_words(l.trim_start_matches(['-', '*', ' ']));
            words.len() == 1 && seed_words(&words)
        });
        if word {
            run += 1;
        } else {
            if run >= 12 {
                for at in i - run..i {
                    raise(&mut out, at, Level::Maybe(SEED_WHY));
                }
            }
            run = 0;
        }
    }
    out
}

#[cfg(test)]
mod tests;
