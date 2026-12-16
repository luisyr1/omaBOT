//! Formato de `MEMORY.md` (#152): entradas con fecha y origen, legibles a mano.
//!
//! ```markdown
//! <!-- omabot-memory v1 · una entrada por punto: «- [fecha · origen] texto» … -->
//! - [2026-12-03 · persona] Prefiere las respuestas cortas.
//! - [2026-12-03 · bot] El proyecto de casa es la reforma de la cocina.
//!   Las líneas con sangría siguen la entrada de arriba.
//! ```
//!
//! - Una entrada empieza con `- ` (o `* `) al principio de la línea. Si sigue
//!   `[fecha · origen] `, son sus datos; el origen es `bot` o `persona`. Detrás del origen
//!   pueden ir, también separadas por `·`, las marcas `fijada` (la persona la protege del
//!   ordenado, #374) y `hasta AAAA-MM-DD` (caduca al acabar ese día; se acepta `until`).
//! - Las líneas con sangría continúan la entrada anterior. Una línea en blanco la cierra.
//! - Lo que no tiene ese formato (texto escrito a mano antes de #152, encabezados) también
//!   cuenta: cada párrafo es una entrada sin fecha ni origen. No se pierde nada; al primer
//!   cambio desde la app o una herramienta, el fichero se reescribe ya con puntos.
//! - Los comentarios HTML de una línea (la cabecera) no son entradas.
//!
//! Todo son funciones puras; leer y escribir el fichero es cosa de `crate::identity` y del
//! `Hub` (`hub/memory.rs`).

use omabot_proto::{MemoryEntry, MemoryOrigin};

/// Primera línea del fichero cuando lo escribe el daemon: explica el formato a quien lo abra.
pub const HEADER: &str = "<!-- omabot-memory v1 · una entrada por punto: «- [fecha · origen] texto»; \
     origen «bot» o «persona»; marcas opcionales «· fijada» y «· hasta AAAA-MM-DD»; las líneas \
     con sangría siguen la entrada. -->";

/// Una entrada tal como está en el fichero (sin su id, que se deriva del contenido).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Fecha y origen. Lo escrito a mano sin formato no los tiene.
    pub meta: Option<(String, MemoryOrigin)>,
    /// Texto, con las líneas de continuación separadas por `\n` y sin sangría.
    pub text: String,
    /// Fijada por la persona (marca `fijada`, #374). Solo con `meta`.
    pub pinned: bool,
    /// Caduca al acabar este día (marca `hasta AAAA-MM-DD`, #374). Solo con `meta`.
    pub until: Option<String>,
}

impl Entry {
    pub fn new(date: String, origin: MemoryOrigin, text: String) -> Self {
        Self {
            meta: Some((date, origin)),
            text,
            pinned: false,
            until: None,
        }
    }

    fn plain(text: String) -> Self {
        Self {
            meta: None,
            text,
            pinned: false,
            until: None,
        }
    }

    /// ¿La protege el ordenado (#374)? Lo que escribió la persona (origen `persona` o a mano,
    /// sin datos), lo fijado y lo que suena a una decisión suya. El modelo no puede borrarla ni
    /// reescribirla; solo señalar que contradice a otra.
    pub fn protected(&self) -> bool {
        match &self.meta {
            None => true,
            Some((_, MemoryOrigin::Person)) => true,
            Some((_, MemoryOrigin::Bot)) => self.pinned || looks_like_decision(&self.text),
        }
    }

    /// ¿Ha caducado a `today` (`AAAA-MM-DD`)? Caduca el día siguiente a su `hasta`.
    pub fn expired(&self, today: &str) -> bool {
        self.until.as_deref().is_some_and(|u| u < today)
    }
}

/// Las entradas que siguen vigentes a `today`: sin las caducadas (#376). Lo caducado sale del
/// prompt aunque el daemon aún no lo haya pasado al archivo (lo hace una vez al día).
pub fn live(entries: &[Entry], today: &str) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| !e.expired(today))
        .cloned()
        .collect()
}

/// Por encima de este porcentaje del tope, el prompt pide fusionar u olvidar antes de apuntar.
pub const NEARLY_FULL_PERCENT: usize = 80;

/// Línea de uso que encabeza «Tu memoria» en el prompt (#376): cuántas entradas, cuánto ocupa
/// el fichero de lo que admite y, si pasa del [`NEARLY_FULL_PERCENT`], qué hacer.
pub fn usage_line(entries: usize, bytes: usize, max_bytes: usize) -> String {
    let percent = (bytes * 100).checked_div(max_bytes).unwrap_or(100);
    let mut s = format!(
        "[Uso: {entries} {} · {:.1} de {} KiB ({percent} %)]",
        if entries == 1 { "entrada" } else { "entradas" },
        bytes as f64 / 1024.0,
        max_bytes / 1024,
    );
    if percent >= NEARLY_FULL_PERCENT {
        s.push_str(
            " Está casi llena: antes de apuntar algo nuevo, fusiona entradas parecidas \
             (memory_add con `merge`) u olvida lo que ya no sirva (memory_forget).",
        );
    }
    s
}

/// Forma de comparar textos para el deduplicado (#376): sin mayúsculas, con los espacios
/// juntos y sin el punto final.
fn dedup_key(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined
        .trim_end_matches(['.', '。', '!', '¡'])
        .trim()
        .to_lowercase()
}

/// Posición de una entrada que ya dice `text` (#376), si la hay.
pub fn duplicate_of(entries: &[Entry], text: &str) -> Option<usize> {
    let key = dedup_key(text);
    entries.iter().position(|e| dedup_key(&e.text) == key)
}

/// Bytes que ocupa una entrada en el fichero.
pub fn entry_bytes(e: &Entry) -> usize {
    let mut s = String::new();
    render_entry(e, &mut s);
    s.len()
}

/// Cuántas entradas propone como mucho el error de memoria llena.
const FULL_ADVICE_MAX: usize = 8;

/// Error de memoria llena con qué hacer (#376): cuántos bytes faltan y qué entradas conviene
/// archivar o fusionar, primero las caducadas y luego las más antiguas que no protege el
/// daemon (las de la persona, fijadas o con una decisión suya no se proponen).
pub fn full_advice(
    entries: &[Entry],
    missing_bytes: usize,
    max_bytes: usize,
    today: &str,
) -> String {
    let ids = ids(entries);
    let mut out = format!(
        "la memoria está llena: {} admite {} KiB y faltan {missing_bytes} bytes.",
        omabot_proto::BOT_FILE_MEMORY,
        max_bytes / 1024
    );
    let mut picks: Vec<usize> = (0..entries.len())
        .filter(|&i| entries[i].expired(today))
        .collect();
    picks.extend(
        (0..entries.len()).filter(|&i| !entries[i].expired(today) && !entries[i].protected()),
    );
    if picks.is_empty() {
        out.push_str(
            " Todas las entradas son de la persona o están protegidas: pídele que revise la \
             memoria en la app o resume lo que ibas a apuntar.",
        );
        return out;
    }
    out.push_str(
        " Haz sitio en la misma llamada: memory_add con `merge` (los ids de las entradas que \
         la nueva resume; se quitan a la vez) o memory_forget de lo que ya no sirva. \
         Candidatas, de las que más convienen a las que menos:",
    );
    let mut freed = 0;
    for &i in picks.iter().take(FULL_ADVICE_MAX) {
        let e = &entries[i];
        let size = entry_bytes(e);
        freed += size;
        let why = if e.expired(today) {
            "caducada"
        } else {
            "antigua"
        };
        let text: String = e.text.replace('\n', " ").chars().take(80).collect();
        let more = if e.text.chars().count() > 80 {
            "…"
        } else {
            ""
        };
        out.push_str(&format!(
            "\n- {} ({why}, {size} bytes): {text}{more}",
            ids[i]
        ));
    }
    if freed < missing_bytes {
        out.push_str("\nNi con todas esas basta: resume también lo que ibas a apuntar.");
    }
    out
}

/// Cambia en `text` el fragmento `old` por `new` (edición por fragmento, #376). `old` tiene que
/// aparecer exactamente una vez: así no se pisan los demás datos de la entrada.
pub fn patch_text(text: &str, old: &str, new: &str) -> Result<String, String> {
    if old.is_empty() {
        return Err("falta el fragmento que cambiar (`old`)".into());
    }
    match text.matches(old).count() {
        0 => Err(format!(
            "«{old}» no está en esa entrada: copia el fragmento exacto de memory_list"
        )),
        1 => Ok(text.replacen(old, new, 1)),
        n => Err(format!(
            "«{old}» aparece {n} veces en esa entrada: alarga el fragmento para que sea único"
        )),
    }
}

/// Frases de una instrucción permanente (#377): lo que la persona quiere «a partir de ahora»
/// va a las instrucciones del bot (`AGENTS.md`), no a la memoria. Sin distinguir mayúsculas.
const PERMANENT_MARKERS: &[&str] = &[
    "a partir de ahora",
    "desde ahora",
    "de ahora en adelante",
    "en adelante",
    "from now on",
    "going forward",
];

/// ¿Suena `text` a una instrucción permanente? Ver [`PERMANENT_MARKERS`].
pub fn looks_like_permanent_rule(text: &str) -> bool {
    let t = text.to_lowercase();
    PERMANENT_MARKERS.iter().any(|m| t.contains(m))
}

/// Frases que suenan a una decisión o un acuerdo de la persona (#374, idea del «salvage» de
/// Orca adaptada al español): una entrada del bot que las lleva se protege igual que una de la
/// persona. Basta con que aparezca una, sin distinguir mayúsculas.
const DECISION_MARKERS: &[&str] = &[
    "ha decidido",
    "decidió",
    "decidimos",
    "decisión de",
    "ha aprobado",
    "aprobó",
    "aprobado por",
    "acordado",
    "acordamos",
    "hemos quedado",
    "ha elegido",
    "eligió",
    "ha pedido que",
    "pidió que",
    "approved by",
    "decided",
];

/// ¿Suena `text` a una decisión de la persona? Ver [`DECISION_MARKERS`].
pub fn looks_like_decision(text: &str) -> bool {
    let t = text.to_lowercase();
    DECISION_MARKERS.iter().any(|m| t.contains(m))
}

/// ¿Es `s` una fecha `AAAA-MM-DD` válida?
pub fn valid_day(s: &str) -> bool {
    s.len() == 10 && s.parse::<jiff::civil::Date>().is_ok()
}

/// Lee las entradas de un `MEMORY.md`, en el orden del fichero.
pub fn parse(content: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    // Entrada en curso y si es un párrafo suelto (sin `- `): sus líneas siguientes sin
    // sangría también le pertenecen.
    let mut current: Option<(Entry, bool)> = None;
    let flush = |cur: &mut Option<(Entry, bool)>, out: &mut Vec<Entry>| {
        if let Some((e, _)) = cur.take()
            && !e.text.is_empty()
        {
            out.push(e);
        }
    };
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current, &mut entries);
            continue;
        }
        if current.is_none() && trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            continue;
        }
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or((line == "-" || line == "*").then_some(""));
        if let Some(rest) = bullet {
            flush(&mut current, &mut entries);
            let (meta, text) = split_meta(rest);
            let mut entry = Entry::plain(text.trim().to_owned());
            if let Some(m) = meta {
                entry.meta = Some((m.date, m.origin));
                entry.pinned = m.pinned;
                entry.until = m.until;
            }
            current = Some((entry, false));
            continue;
        }
        let indented = line.starts_with([' ', '\t']);
        match &mut current {
            Some((e, paragraph)) if indented || *paragraph => {
                if !e.text.is_empty() {
                    e.text.push('\n');
                }
                e.text.push_str(trimmed);
            }
            _ => {
                flush(&mut current, &mut entries);
                current = Some((Entry::plain(trimmed.to_owned()), true));
            }
        }
    }
    flush(&mut current, &mut entries);
    entries
}

/// Datos de una entrada: `[fecha · origen · marcas…]`.
struct Meta {
    date: String,
    origin: MemoryOrigin,
    pinned: bool,
    until: Option<String>,
}

/// `[fecha · origen (· fijada)? (· hasta AAAA-MM-DD)?] texto` → datos y texto. Si no encaja
/// (una marca desconocida, una fecha de caducidad inválida…), todo es texto.
fn split_meta(rest: &str) -> (Option<Meta>, &str) {
    let parsed = (|| {
        let inner = rest.strip_prefix('[')?;
        let close = inner.find(']')?;
        let mut parts = inner[..close].split('·');
        let date = parts.next()?.trim();
        let origin = MemoryOrigin::parse(parts.next()?)?;
        if date.is_empty() {
            return None;
        }
        let mut meta = Meta {
            date: date.to_owned(),
            origin,
            pinned: false,
            until: None,
        };
        for flag in parts {
            let flag = flag.trim();
            let lower = flag.to_lowercase();
            if lower == "fijada" || lower == "pinned" {
                meta.pinned = true;
                continue;
            }
            let day = ["hasta", "until"]
                .iter()
                .find_map(|k| lower.strip_prefix(k))
                .map(|d| d.trim_start_matches(':').trim())
                .filter(|d| valid_day(d))?;
            meta.until = Some(day.to_owned());
        }
        Some((meta, &inner[close + 1..]))
    })();
    match parsed {
        Some((meta, text)) => (Some(meta), text),
        None => (None, rest),
    }
}

/// Una entrada en una línea, como en el fichero pero sin saltos (para diffs y avisos).
pub fn render_one(e: &Entry) -> String {
    let mut s = String::new();
    render_entry(e, &mut s);
    s.trim_end().replace("\n  ", " ")
}

/// Una entrada en Markdown: `- [fecha · origen] primera línea` y el resto con sangría.
pub fn render_entry(e: &Entry, out: &mut String) {
    out.push_str("- ");
    if let Some((date, origin)) = &e.meta {
        out.push_str(&format!("[{date} · {}", origin.as_file_str()));
        if e.pinned {
            out.push_str(" · fijada");
        }
        if let Some(u) = &e.until {
            out.push_str(&format!(" · hasta {u}"));
        }
        out.push_str("] ");
    }
    for (i, line) in e.text.lines().enumerate() {
        if i > 0 {
            out.push_str("\n  ");
        }
        out.push_str(line);
    }
    out.push('\n');
}

/// El fichero entero: cabecera y una entrada por punto. Sin entradas, vacío.
pub fn render(entries: &[Entry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = format!("{HEADER}\n\n");
    for e in entries {
        render_entry(e, &mut out);
    }
    out
}

/// Texto de la sección «Tu memoria» del prompt: las últimas entradas que quepan en `limit`
/// caracteres. Devuelve el texto (`None` si no hay entradas) y cuántas entradas han entrado.
/// Si no caben todas, el texto empieza con un aviso para el modelo.
pub fn prompt_text(entries: &[Entry], limit: usize) -> (Option<String>, usize) {
    if entries.is_empty() {
        return (None, 0);
    }
    let shown = fitting(entries, limit);
    let mut out = String::new();
    if shown < entries.len() {
        out.push_str(&format!(
            "(Tu memoria es larga: aquí solo están las {} entradas más recientes de {}. \
             Las anteriores siguen en {} y puedes consultarlas con memory_list si tienes esa \
             herramienta.)\n\n",
            shown.max(1),
            entries.len(),
            omabot_proto::BOT_FILE_MEMORY,
        ));
    }
    let first = entries.len() - shown;
    for e in &entries[first..] {
        render_entry(e, &mut out);
    }
    if shown == 0 {
        // Ni la última cabe entera (solo pasa con entradas enormes escritas a mano).
        let mut last = String::new();
        render_entry(&entries[entries.len() - 1], &mut last);
        let cut: String = last.chars().take(limit).collect();
        out.push_str(&cut);
        out.push_str(" […]");
        return (Some(out.trim_end().to_owned()), 1);
    }
    (Some(out.trim_end().to_owned()), shown)
}

/// Cuántas entradas entran en el prompt con [`prompt_text`] (si ni la última cabe, entra
/// recortada: cuenta como una).
pub fn in_prompt(entries: &[Entry], limit: usize) -> usize {
    match fitting(entries, limit) {
        0 if !entries.is_empty() => 1,
        n => n,
    }
}

/// Cuántas de las últimas entradas caben enteras en `limit` caracteres.
pub fn fitting(entries: &[Entry], limit: usize) -> usize {
    let mut used = 0;
    let mut shown = 0;
    for e in entries.iter().rev() {
        let mut s = String::new();
        render_entry(e, &mut s);
        let len = s.chars().count();
        if used + len > limit {
            break;
        }
        used += len;
        shown += 1;
    }
    shown
}

/// Ids de las entradas: un hash corto del contenido (FNV-1a de 64 bits) y, si dos entradas
/// son idénticas, `-2`, `-3`… para distinguirlas.
pub fn ids(entries: &[Entry]) -> Vec<String> {
    let mut seen = std::collections::HashMap::<String, usize>::new();
    entries
        .iter()
        .map(|e| {
            let base = hash_id(e);
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            if *n == 1 { base } else { format!("{base}-{n}") }
        })
        .collect()
}

fn hash_id(e: &Entry) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    if let Some((date, origin)) = &e.meta {
        feed(date.as_bytes());
        feed(&[0]);
        feed(origin.as_file_str().as_bytes());
    }
    // Las marcas solo cuentan si están: los ids de antes de #374 no cambian.
    if e.pinned {
        feed(&[2]);
    }
    if let Some(u) = &e.until {
        feed(&[3]);
        feed(u.as_bytes());
    }
    feed(&[1]);
    feed(e.text.as_bytes());
    format!("{:010x}", h >> 24)
}

/// Las entradas con su id, para el protocolo.
pub fn to_proto(entries: &[Entry]) -> Vec<MemoryEntry> {
    entries
        .iter()
        .zip(ids(entries))
        .map(|(e, id)| MemoryEntry {
            id,
            date: e.meta.as_ref().map(|(d, _)| d.clone()),
            origin: e.meta.as_ref().map(|(_, o)| *o),
            text: e.text.clone(),
            pinned: e.pinned,
            until: e.until.clone(),
            protected: e.protected(),
        })
        .collect()
}

/// Limpia el texto de una entrada nueva o editada: sin espacios sobrantes ni líneas en
/// blanco (una línea en blanco cerraría la entrada en el fichero) y con `max_chars` como
/// mucho.
pub fn clean_text(text: &str, max_chars: usize) -> Result<String, String> {
    let text = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return Err("la entrada está vacía".into());
    }
    let n = text.chars().count();
    if n > max_chars {
        return Err(format!(
            "la entrada tiene {n} caracteres y el máximo es {max_chars}: resúmela"
        ));
    }
    Ok(text)
}

/// Huella de un `MEMORY.md` (FNV-1a de 64 bits, en hexadecimal): para saber si ha cambiado.
pub fn content_hash(content: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in content.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Fecha de hoy en la zona horaria local del sistema, `AAAA-MM-DD` (#337): «hoy» para la
/// persona, no para UTC.
pub fn today() -> String {
    date_in(omabot_proto::now_ms(), &jiff::tz::TimeZone::system())
}

/// Fecha y hora locales de `ms` (ms desde la época Unix), `AAAA-MM-DD HH:MM`.
pub fn date_time(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

/// Fecha local de `ms` (ms desde la época Unix) en la zona `tz`, `AAAA-MM-DD`.
fn date_in(ms: i64, tz: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(tz.clone())
        .strftime("%Y-%m-%d")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(date: &str, origin: MemoryOrigin, text: &str) -> Entry {
        Entry::new(date.into(), origin, text.into())
    }

    #[test]
    fn roundtrip_with_continuation_lines() {
        let entries = vec![
            e(
                "2026-12-01",
                MemoryOrigin::Person,
                "Prefiere respuestas cortas.",
            ),
            e(
                "2026-12-03",
                MemoryOrigin::Bot,
                "Reforma de la cocina:\n- presupuesto en enero",
            ),
        ];
        let text = render(&entries);
        assert!(text.starts_with("<!-- omabot-memory v1"), "{text}");
        assert!(
            text.contains("- [2026-12-03 · bot] Reforma de la cocina:\n  - presupuesto en enero\n"),
            "{text}"
        );
        assert_eq!(parse(&text), entries);
        assert_eq!(render(&parse(&text)), text);
        assert_eq!(render(&[]), "");
        assert!(parse("").is_empty());
    }

    #[test]
    fn hand_written_text_is_kept_as_entries() {
        let text =
            "# Memoria\n\nLe gusta el té\ny el café.\n\n- suelto\n* [ayer · alguien] raro\n-\n";
        let got = parse(text);
        let texts: Vec<_> = got.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "# Memoria",
                "Le gusta el té\ny el café.",
                "suelto",
                "[ayer · alguien] raro"
            ]
        );
        assert!(got.iter().all(|e| e.meta.is_none()));
        // Al reescribirlo se queda con puntos y se lee igual.
        assert_eq!(parse(&render(&got)), got);
    }

    #[test]
    fn meta_is_parsed_loosely() {
        let got = parse("- [2026-01-02 ·   Persona ]   Hola\n- [ · bot] sin fecha\n");
        assert_eq!(
            got[0].meta,
            Some(("2026-01-02".into(), MemoryOrigin::Person))
        );
        assert_eq!(got[0].text, "Hola");
        assert_eq!(got[1].meta, None);
        assert_eq!(got[1].text, "[ · bot] sin fecha");
    }

    #[test]
    fn ids_are_stable_and_unique() {
        let a = e("2026-12-01", MemoryOrigin::Bot, "uno");
        let b = e("2026-12-01", MemoryOrigin::Bot, "dos");
        let ids1 = ids(&[a.clone(), b.clone(), a.clone()]);
        assert_eq!(ids1[0].len(), 10);
        assert_ne!(ids1[0], ids1[1]);
        assert_eq!(ids1[2], format!("{}-2", ids1[0]));
        // El id de una entrada no depende de las demás.
        assert_eq!(ids(std::slice::from_ref(&b))[0], ids1[1]);
        // Cambiar el origen o la fecha cambia el id.
        assert_ne!(
            ids(&[e("2026-12-02", MemoryOrigin::Bot, "uno")])[0],
            ids1[0]
        );
        assert_ne!(
            ids(&[e("2026-12-01", MemoryOrigin::Person, "uno")])[0],
            ids1[0]
        );
    }

    #[test]
    fn prompt_keeps_the_most_recent_and_warns() {
        let entries: Vec<_> = (0..10)
            .map(|i| e("2026-12-01", MemoryOrigin::Bot, &format!("entrada {i:02}")))
            .collect();
        let (all, n) = prompt_text(&entries, 10_000);
        assert_eq!(n, 10);
        let all = all.unwrap();
        assert!(!all.contains("memoria es larga"));
        assert!(all.starts_with("- [2026-12-01 · bot] entrada 00"));
        // Cada línea mide 32 caracteres con el salto: caben 3.
        let (cut, n) = prompt_text(&entries, 100);
        let cut = cut.unwrap();
        assert_eq!(n, 3);
        assert!(cut.contains("las 3 entradas más recientes de 10"), "{cut}");
        assert!(
            !cut.contains("entrada 06") && cut.contains("entrada 07"),
            "{cut}"
        );
        assert!(cut.ends_with("entrada 09"));
        assert_eq!(prompt_text(&[], 100), (None, 0));
        // Ni una cabe entera: va la última, recortada.
        let (tiny, n) = prompt_text(&entries, 10);
        assert_eq!(n, 1);
        assert!(tiny.unwrap().ends_with("[…]"));
    }

    #[test]
    fn clean_text_rules() {
        assert_eq!(
            clean_text("  hola \n\n  mundo  ", 100).unwrap(),
            "hola\nmundo"
        );
        assert!(clean_text(" \n ", 100).is_err());
        assert!(clean_text(&"ñ".repeat(11), 10).is_err());
        assert!(clean_text(&"ñ".repeat(10), 10).is_ok());
    }

    #[test]
    fn pinned_and_until_marks() {
        let text = "- [2026-12-01 · bot · fijada · hasta 2027-01-31] Vacaciones\n\
                    - [2026-12-01 · bot · until: 2027-02-01] Otra\n\
                    - [2026-12-01 · bot · rara] Sin marca válida\n\
                    - [2026-12-01 · bot · hasta 2027-13-01] Fecha mala\n";
        let got = parse(text);
        assert!(got[0].pinned);
        assert_eq!(got[0].until.as_deref(), Some("2027-01-31"));
        assert_eq!(got[0].text, "Vacaciones");
        assert!(!got[1].pinned);
        assert_eq!(got[1].until.as_deref(), Some("2027-02-01"));
        assert_eq!(got[2].meta, None);
        assert_eq!(got[2].text, "[2026-12-01 · bot · rara] Sin marca válida");
        assert_eq!(got[3].meta, None);
        // Se reescriben en la forma canónica y se leen igual.
        let again = render(&got);
        assert!(
            again.contains("- [2026-12-01 · bot · fijada · hasta 2027-01-31] Vacaciones\n"),
            "{again}"
        );
        assert!(again.contains("· hasta 2027-02-01] Otra"), "{again}");
        assert_eq!(parse(&again), got);
        // Caducidad: al día siguiente de su fecha.
        assert!(!got[0].expired("2027-01-31"));
        assert!(got[0].expired("2027-02-01"));
        assert!(!got[2].expired("2099-01-01"));
        // Las marcas cambian el id, pero una entrada sin marcas conserva el de antes.
        let plain = e("2026-12-01", MemoryOrigin::Bot, "Vacaciones");
        let mut pinned = plain.clone();
        pinned.pinned = true;
        assert_ne!(ids(std::slice::from_ref(&plain))[0], ids(&[pinned])[0]);
    }

    #[test]
    fn protection() {
        let bot = e("2026-12-01", MemoryOrigin::Bot, "Usa Rust 1.90.");
        assert!(!bot.protected());
        assert!(e("2026-12-01", MemoryOrigin::Person, "x").protected());
        assert!(parse("Escrito a mano")[0].protected());
        let mut pinned = bot.clone();
        pinned.pinned = true;
        assert!(pinned.protected());
        for t in [
            "Luis ha decidido usar SQLite.",
            "Acordado con la persona: PR en borrador.",
            "Diseño aprobado por la persona.",
            "The owner DECIDED to keep it.",
        ] {
            assert!(e("2026-12-01", MemoryOrigin::Bot, t).protected(), "{t}");
        }
        assert!(valid_day("2027-02-28"));
        assert!(!valid_day("2027-02-30"));
        assert!(!valid_day("27-02-01"));
        assert_ne!(content_hash("a"), content_hash("b"));
        assert_eq!(content_hash("a").len(), 16);
    }

    #[test]
    fn local_dates() {
        let tz = |name: &str| jiff::tz::TimeZone::get(name).unwrap();
        let utc = jiff::tz::TimeZone::UTC;
        assert_eq!(date_in(0, &utc), "1970-01-01");
        assert_eq!(date_in(951_782_400_000, &utc), "2000-02-29");
        assert_eq!(date_in(-86_400_000, &utc), "1969-12-31");
        // 2026-12-03 23:30 UTC: en Madrid ya es día 4; en Nueva York, aún el 3.
        let late = 1_796_340_600_000;
        assert_eq!(date_in(late, &utc), "2026-12-03");
        assert_eq!(date_in(late, &tz("Europe/Madrid")), "2026-12-04");
        assert_eq!(date_in(late, &tz("America/New_York")), "2026-12-03");
        assert_eq!(today().len(), 10);
    }

    #[test]
    fn dedup_patch_usage_and_advice() {
        let entries = vec![
            e("2026-12-01", MemoryOrigin::Bot, "Vive en Lugo."),
            e("2026-12-01", MemoryOrigin::Person, "Prefiere el té."),
        ];
        assert_eq!(duplicate_of(&entries, "vive  en lugo"), Some(0));
        assert_eq!(duplicate_of(&entries, "Vive en Ourense."), None);

        assert_eq!(patch_text("a b c", "b", "x").unwrap(), "a x c");
        assert!(
            patch_text("a b b", "b", "x")
                .unwrap_err()
                .contains("2 veces")
        );
        assert!(patch_text("a", "", "x").is_err());

        assert!(looks_like_permanent_rule("A partir de ahora, en inglés"));
        assert!(looks_like_permanent_rule("From now on use tabs"));
        assert!(!looks_like_permanent_rule("Hoy prefiere té"));

        assert_eq!(
            usage_line(1, 512, 16 * 1024),
            "[Uso: 1 entrada · 0.5 de 16 KiB (3 %)]"
        );
        assert!(usage_line(9, 14 * 1024, 16 * 1024).contains("casi llena"));

        // La caducada va primero; lo de la persona nunca.
        let mut old = e("2026-11-01", MemoryOrigin::Bot, "Viaje a Roma.");
        old.until = Some("2026-11-05".into());
        let list = vec![entries[0].clone(), entries[1].clone(), old];
        let ids = ids(&list);
        let advice = full_advice(&list, 10, 16 * 1024, "2026-12-01");
        let roma = advice.find(&ids[2]).unwrap();
        let lugo = advice.find(&ids[0]).unwrap();
        assert!(roma < lugo, "{advice}");
        assert!(advice.contains("caducada"), "{advice}");
        assert!(!advice.contains(&ids[1]), "{advice}");
        let only_person = full_advice(&list[1..2], 10, 16 * 1024, "2026-12-01");
        assert!(only_person.contains("protegidas"), "{only_person}");
        // Vigentes: sin la caducada.
        assert_eq!(live(&list, "2026-12-01").len(), 2);
    }
}
