//! De los ficheros de un agente a trozos que se pueden leer y elegir. Funciones puras.

/// Caracteres de una nota de memoria y de un trozo sobre la persona (los límites del daemon).
pub(super) const NOTE_CHARS: usize = omabot_proto::MAX_MEMORY_ENTRY_CHARS;
const ABOUT_CHARS: usize = 900;

#[derive(Default)]
pub(super) struct Identity {
    pub(super) name: Option<String>,
    /// Líneas para la personalidad («Estilo: …»).
    pub(super) traits: Vec<String>,
}

/// Un trozo de un fichero y, para cada línea suya, de qué línea del fichero sale (desde 1).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Piece {
    pub(super) text: String,
    pub(super) lines: Vec<usize>,
}

impl Piece {
    fn at(text: String, line: usize) -> Self {
        let lines = (line..).take(text.lines().count().max(1)).collect();
        Self { text, lines }
    }

    /// Parte un texto largo por líneas o palabras. No pierde nada.
    fn wrap(&self, max: usize) -> Vec<Piece> {
        let mut out = Vec::new();
        let lead = |t: &str| t.len() - t.trim_start().len();
        let breaks = |t: &str| t.matches('\n').count();
        let mut skipped = breaks(&self.text[..lead(&self.text)]);
        let mut rest = self.text.trim();
        while !rest.is_empty() {
            let cut = match rest.char_indices().nth(max) {
                None => rest.len(),
                Some((limit, _)) => {
                    let head = &rest[..limit];
                    head.rfind('\n')
                        .or_else(|| head.rfind(' '))
                        .filter(|at| *at > limit / 2)
                        .unwrap_or(limit)
                }
            };
            let text = rest[..cut].trim().to_owned();
            let last = self.lines.last().copied().unwrap_or(1);
            let lines = (skipped..skipped + text.lines().count().max(1))
                .map(|i| self.lines.get(i).copied().unwrap_or(last))
                .collect();
            let next = cut + lead(&rest[cut..]);
            skipped += breaks(&rest[..next]);
            rest = &rest[next..];
            out.push(Piece { text, lines });
        }
        out
    }
}

/// Lo que se quita de un texto. Se cuenta para decirlo.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Dropped {
    pub(super) comments: usize,
    /// Rayas, casillas vacías y pistas de la plantilla.
    pub(super) filler: usize,
    pub(super) headers: usize,
}

/// Sin la cabecera de propiedades de las plantillas ni los comentarios HTML, y con las mismas líneas
/// que el fichero, para poder decir dónde está cada cosa. Un comentario sin cerrar no lo es: se
/// queda, con todo lo que le sigue.
pub(super) fn document(text: &str, dropped: &mut Dropped) -> String {
    let blank = |t: &str| "\n".repeat(t.matches('\n').count());
    let start = text.len() - text.trim_start().len();
    let mut out = blank(&text[..start]);
    let mut rest = text.trim();
    if let Some(inner) = rest.strip_prefix("---\n")
        && let Some(end) = inner.find("\n---\n")
        && inner[..end].lines().all(template_property)
    {
        let after = 4 + end + 5;
        out.push_str(&blank(&rest[..after]));
        rest = &rest[after..];
        dropped.headers += 1;
    }
    while let Some(start) = rest.find("<!--")
        && let Some(end) = rest[start..].find("-->")
    {
        out.push_str(&rest[..start]);
        out.push_str(&blank(&rest[start..start + end + 3]));
        rest = &rest[start + end + 3..];
        dropped.comments += 1;
    }
    out.push_str(rest);
    out
}

/// Las propiedades que llevan las plantillas de OpenClaw. Con otra, la cabecera es de la persona.
fn template_property(line: &str) -> bool {
    line.trim().is_empty()
        || line.starts_with([' ', '\t', '-'])
        || ["title:", "summary:", "read_when:"]
            .iter()
            .any(|key| line.starts_with(key))
}

/// Texto de relleno de una plantilla: vacío, una raya o una de sus pistas. Una nota en cursiva no
/// lo es.
fn hint(text: &str) -> bool {
    const HINTS: [&str; 6] = [
        "_learn about the person",
        "_fill this in",
        "_this file is yours",
        "_you're not a chatbot",
        "_(",
        "*(",
    ];
    let t = text.trim();
    let lower = t.to_lowercase();
    t.chars().all(|c| matches!(c, '-' | '*' | '_' | '='))
        || (t.ends_with(['_', '*', ')']) && HINTS.iter().any(|h| lower.starts_with(h)))
}

/// Quita las negritas de Markdown y deja los asteriscos que son otra cosa (`2**3**2`).
fn unbold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("**") {
        let (before, tail) = (&rest[..start], &rest[start + 2..]);
        let free = !before
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back())
            .is_some_and(|c| c.is_alphanumeric() || c == '*');
        let close = tail.find("**").filter(|end| {
            let inner = &tail[..*end];
            !inner.is_empty()
                && !inner.starts_with([' ', '*'])
                && !inner.ends_with(' ')
                && !inner.contains('\n')
                && !tail[end + 2..].starts_with(|c: char| c.is_alphanumeric() || c == '*')
        });
        out.push_str(before);
        match close {
            Some(end) if free => {
                out.push_str(&tail[..end]);
                rest = &tail[end + 2..];
            }
            _ => {
                out.push_str("**");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `**Nombre:** Ana` → (`Nombre`, `Ana`).
fn label(line: &str) -> Option<(String, String)> {
    let line = bullet(line.trim()).unwrap_or(line).trim();
    let (key, value) = line.split_once(':')?;
    // Los separadores internos de una etiqueta técnica delimitan palabras.
    let (mut key, mut value) = (key.trim(), value.trim());
    for mark in ["**", "__", "*", "_"] {
        let Some(inner) = key.strip_prefix(mark) else {
            continue;
        };
        if let Some(name) = inner.strip_suffix(mark) {
            key = name.trim();
        } else if let Some(rest) = value.strip_prefix(mark) {
            key = inner.trim();
            value = rest.trim();
        }
        break;
    }
    (!key.is_empty() && key.chars().count() <= 30).then(|| (key.to_owned(), value.to_owned()))
}

pub(super) fn identity(text: &str, dropped: &mut Dropped) -> Identity {
    let mut out = Identity::default();
    let text = document(text, dropped);
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() || file_title(trimmed) {
            continue;
        }
        let Some((key, mut value)) = label(line) else {
            if hint(trimmed) {
                dropped.filler += 1;
            } else {
                // El nivel Markdown distingue una etiqueta de una mención en prosa.
                let plain = trimmed.trim_start_matches(['-', '*', '+', ' ']);
                out.traits.push(unbold(plain));
            }
            continue;
        };
        // La plantilla deja el valor en la línea de debajo.
        if value.is_empty()
            && let Some(next) =
                lines.next_if(|l| l.starts_with([' ', '\t']) && !l.trim().is_empty())
        {
            value = next.trim().to_owned();
        }
        // Una etiqueta fuera de la plantilla puede anunciar una clave en la
        // línea o viñeta siguiente. El detector necesita ambas líneas.
        const TEMPLATE: &[&str] = &[
            "name", "nombre", "creature", "criatura", "ser", "vibe", "estilo", "theme", "emoji",
            "avatar",
        ];
        if value.is_empty() && !TEMPLATE.contains(&key.to_lowercase().as_str()) {
            out.traits.push(format!("{key}:"));
            continue;
        }
        if value.is_empty() || hint(&value) {
            dropped.filler += 1;
            continue;
        }
        let named = match key.to_lowercase().as_str() {
            "name" | "nombre" if out.name.is_none() => {
                out.name = Some(value);
                continue;
            }
            "creature" | "criatura" | "ser" => "Qué soy",
            "vibe" | "estilo" | "theme" => "Estilo",
            _ => key.as_str(),
        };
        out.traits.push(format!("{named}: {}", unbold(&value)));
    }
    out
}

/// El título de fábrica de un fichero (`# MEMORY.md - Lo que recuerdo`), que no dice nada.
fn file_title(line: &str) -> bool {
    line.trim_start_matches('#')
        .trim()
        .to_lowercase()
        .strip_prefix(['i', 'm', 'u', 's'])
        .is_some_and(|rest| {
            line.starts_with("# ")
                && ["dentity.md", "emory.md", "ser.md", "oul.md"]
                    .iter()
                    .any(|name| rest.starts_with(name))
        })
}

/// Nombre de una línea, sin adornos, para proponerlo.
pub(super) fn tidy_name(name: &str) -> Option<String> {
    let name: String = name
        .lines()
        .next()?
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '*' | '_' | '`' | '#'))
        .collect();
    let name: String = name.trim().chars().take(40).collect();
    let name = name.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn bullet(line: &str) -> Option<&str> {
    for mark in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(mark) {
            return Some(rest);
        }
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (1..=3)
        .contains(&digits)
        .then(|| line[digits..].strip_prefix(". "))
        .flatten()
}

/// Las notas de un fichero de memoria: cada punto o párrafo, con los apartados de los que cuelga.
/// Hermes las separa con una línea «§».
pub(super) fn split(text: &str, dropped: &mut Dropped) -> Vec<Piece> {
    let text = document(text, dropped);
    if text.lines().any(|l| l.trim() == "§") {
        let mut parts = vec![(1, String::new())];
        for (i, line) in text.lines().enumerate() {
            if line.trim() == "§" {
                parts.push((i + 2, String::new()));
            } else if let Some((_, last)) = parts.last_mut() {
                last.push_str(line);
                last.push('\n');
            }
        }
        return parts
            .into_iter()
            .flat_map(|(line, part)| Piece::at(part, line).wrap(NOTE_CHARS))
            .collect();
    }
    let mut notes = Notes::default();
    let mut block_indent = None;
    for (i, line) in text.lines().enumerate() {
        notes.line = i + 1;
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        // Dentro de un escalar YAML incluso los títulos y las viñetas son
        // parte del valor. Conserva su sangría relativa a la etiqueta.
        if let Some(base) = block_indent {
            if trimmed.is_empty() || indent > base {
                notes.push(line.get(base..).unwrap_or_default());
                continue;
            }
            block_indent = None;
        }
        if trimmed.split_once(':').is_some_and(|(_, rest)| {
            rest.trim_start().strip_prefix(['|', '>']).is_some_and(|s| {
                let tail = s.trim_start_matches(|c: char| matches!(c, '+' | '-' | '1'..='9'));
                tail.trim().is_empty() || tail.trim_start().starts_with('#')
            })
        }) {
            block_indent = Some(indent);
        }
        let level = trimmed.len() - trimmed.trim_start_matches('#').len();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            notes.close(dropped);
            notes.open(level, trimmed);
        } else if trimmed.is_empty() {
            if !notes.awaiting_value {
                notes.close(dropped);
            }
        } else if let Some(rest) = bullet(line) {
            if !notes.awaiting_value {
                notes.close(dropped);
            }
            notes.push(rest.trim());
        } else {
            notes.push(trimmed);
        }
    }
    notes.close(dropped);
    notes.leave(0);
    notes.out
}

#[derive(Default)]
struct Notes {
    out: Vec<Piece>,
    current: Piece,
    awaiting_value: bool,
    /// Línea del fichero que se está leyendo.
    line: usize,
    sections: Vec<Section>,
}

/// Un apartado abierto.
struct Section {
    level: usize,
    title: String,
    line: usize,
    /// Ya cuelga algo de él.
    used: bool,
}

impl Notes {
    fn push(&mut self, text: &str) {
        // Una etiqueta sola puede anunciar el valor del párrafo o viñeta siguiente.
        // Solo descartamos como relleno las casillas conocidas de USER.md.
        self.awaiting_value = label(text).is_some_and(|(key, value)| {
            value.is_empty()
                && !PROFILE_LABELS
                    .iter()
                    .any(|(prefix, _)| prefix.strip_suffix(": ") == Some(key.as_str()))
        });
        if !self.current.lines.is_empty() {
            self.current.text.push('\n');
        }
        self.current.text.push_str(text);
        self.current.lines.push(self.line);
    }

    fn open(&mut self, level: usize, line: &str) {
        self.leave(level);
        if file_title(line) {
            return;
        }
        let title = unbold(line[level..].trim());
        self.sections.push(Section {
            level,
            title: title.trim_end_matches(':').to_owned(),
            line: self.line,
            used: false,
        });
    }

    /// Cierra los apartados de ese nivel o más hondos. Uno sin nada debajo es una nota en sí mismo.
    fn leave(&mut self, level: usize) {
        while self.sections.last().is_some_and(|s| s.level >= level) {
            let path = self.path();
            if let Some(section) = self.sections.pop()
                && !section.used
            {
                self.add(Piece::at(path, section.line));
            }
        }
    }

    fn path(&self) -> String {
        let titles: Vec<&str> = self.sections.iter().map(|s| s.title.as_str()).collect();
        titles.join(" · ")
    }

    fn add(&mut self, note: Piece) {
        self.out.extend(note.wrap(NOTE_CHARS));
        for section in &mut self.sections {
            section.used = true;
        }
    }

    fn close(&mut self, dropped: &mut Dropped) {
        self.awaiting_value = false;
        let Piece { text: note, lines } = std::mem::take(&mut self.current);
        if note.trim().is_empty() {
            return;
        }
        let blank = !note.contains('\n')
            && label(&note).is_some_and(|(_, value)| value.is_empty() || hint(&value));
        if blank || hint(&note) {
            dropped.filler += 1;
            return;
        }
        let note = unbold(&note);
        let full = if self.sections.is_empty() {
            note
        } else {
            format!("{}: {note}", self.path())
        };
        self.add(Piece { text: full, lines });
    }
}

/// Lo que dice de la persona, en pocos trozos que se aprueban de uno en uno.
pub(super) fn about(text: &str, dropped: &mut Dropped) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for note in split(text, dropped) {
        let note = Piece {
            text: in_spanish(&note.text),
            ..note
        };
        for part in note.wrap(ABOUT_CHARS) {
            match out.last_mut() {
                Some(last)
                    if last.text.chars().count() + part.text.chars().count() < ABOUT_CHARS =>
                {
                    last.text.push('\n');
                    last.text.push_str(&part.text);
                    last.lines.extend(part.lines);
                }
                _ => out.push(part),
            }
        }
    }
    out
}

const PROFILE_LABELS: [(&str, &str); 6] = [
    ("Name: ", "Nombre: "),
    ("What to call them: ", "Cómo llamarle: "),
    ("Pronouns: ", "Pronombres: "),
    ("Timezone: ", "Zona horaria: "),
    ("Notes: ", "Notas: "),
    ("Context: ", "Contexto: "),
];
/// Las casillas de la plantilla de OpenClaw, en español. El resto se queda como está.
fn in_spanish(note: &str) -> String {
    PROFILE_LABELS
        .iter()
        .find_map(|(from, to)| note.strip_prefix(from).map(|rest| format!("{to}{rest}")))
        .unwrap_or_else(|| note.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(pieces: Vec<Piece>) -> Vec<String> {
        pieces.into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn every_piece_knows_its_line_in_the_file() {
        let text = "\n---\nsummary: x\n---\n# Casa\n<!-- a\nb -->\n- Uno\n  sigue\n\n## Vacío\n";
        let pieces = split(text, &mut Dropped::default());
        let at: Vec<(&str, &[usize])> = pieces
            .iter()
            .map(|p| (p.text.as_str(), p.lines.as_slice()))
            .collect();
        assert_eq!(
            at,
            [
                ("Casa: Uno\nsigue", &[8, 9][..]),
                ("Casa · Vacío", &[11][..])
            ]
        );
        let hermes = split("Uno\n§\nDos\ntres\n", &mut Dropped::default());
        assert_eq!(hermes[1].lines, [3, 4]);
        let long = Piece::at(format!("{}\n\n{}\nfin", "a ".repeat(6), "b ".repeat(6)), 10);
        let parts = long.wrap(12);
        assert_eq!(parts[0].lines, [10]);
        assert_eq!(parts[1].lines[0], 12);
        assert_eq!(parts.last().unwrap().lines.last(), Some(&13));
    }

    fn notes(text: &str) -> Vec<String> {
        texts(split(text, &mut Dropped::default()))
    }

    #[test]
    fn identity_keeps_everything_but_the_hints_of_the_template() {
        let mut dropped = Dropped::default();
        let id = identity(
            "# IDENTITY.md\n\n- **Name:** Lola\n- **Creature:**\n  _(AI? robot?)_\n- **Vibe:** cálida: y directa\n- **Emoji:** 🦊\n- **Idiomas:** gallego\n\nNació en el taller.\n",
            &mut dropped,
        );
        assert_eq!(id.name.as_deref(), Some("Lola"));
        assert_eq!(
            id.traits,
            [
                "Estilo: cálida: y directa",
                "Emoji: 🦊",
                "Idiomas: gallego",
                "Nació en el taller."
            ]
        );
        assert_eq!(dropped.filler, 1);
        assert!(
            identity("- **Name:**\n  _(pick something)_", &mut dropped)
                .name
                .is_none()
        );
        assert_eq!(tidy_name(" **Ana**\nrm -rf").as_deref(), Some("Ana"));
        assert_eq!(tidy_name("  \n"), None);
    }

    #[test]
    fn notes_come_one_by_one_with_their_sections() {
        let mut dropped = Dropped::default();
        let text = "# MEMORY.md\n<!-- nota -->\n- Uno\n  sigue\n- _Dos en cursiva_\n\n## Casa\nObra en marzo.\n\n---\n- **Perro:**\n\n## Solo un título\n\n# Taller\n### Horno\n- Llega el **día** 12\n";
        assert_eq!(
            texts(split(text, &mut dropped)),
            [
                "Uno\nsigue",
                "_Dos en cursiva_",
                "Casa: Obra en marzo.",
                "Solo un título",
                "Taller · Horno: Llega el día 12"
            ]
        );
        assert_eq!((dropped.comments, dropped.filler), (1, 2));
        assert_eq!(
            notes("Le gusta el té\n§\n_Vive_ en Lugo\n§\n"),
            ["Le gusta el té", "_Vive_ en Lugo"]
        );
        let long = "palabra ".repeat(400);
        let parts = notes(&long);
        assert!(parts.len() > 2 && parts.iter().all(|p| p.chars().count() <= NOTE_CHARS));
        assert_eq!(parts.join(" "), long.trim());
        assert_eq!(Piece::at("ñ".repeat(25), 1).wrap(10).len(), 3);
    }

    #[test]
    fn nothing_after_an_open_comment_is_lost() {
        let mut dropped = Dropped::default();
        assert_eq!(
            document("a <!-- sin cierre\nb", &mut dropped),
            "a <!-- sin cierre\nb"
        );
        assert_eq!(notes("- Uno\n<!-- ojo\n- Dos\n").len(), 2);
        assert_eq!(document("---\nsin cierre", &mut dropped), "---\nsin cierre");
        let own = "---\nidioma: gallego\n---\nHola";
        assert_eq!(document(own, &mut dropped), own);
        assert_eq!(dropped, Dropped::default());
        assert_eq!(
            document(
                "---\nsummary: x\n---\n# Hola\n<!-- a\nb -->\nfin",
                &mut dropped
            ),
            "\n\n\n# Hola\n\n\nfin"
        );
        assert_eq!((dropped.headers, dropped.comments), (1, 1));
    }

    #[test]
    fn only_bold_marks_are_removed() {
        for (text, plain) in [
            ("2**3**2", "2**3**2"),
            ("**Nombre:** Ana", "Nombre: Ana"),
            ("un **día** y **otro**.", "un día y otro."),
            ("src/**/*.ts", "src/**/*.ts"),
            ("a ** b ** c", "a ** b ** c"),
            ("**", "**"),
        ] {
            assert_eq!(unbold(text), plain);
        }
    }

    #[test]
    fn about_the_person_drops_empty_fields() {
        assert_eq!(
            texts(about(
                "# USER.md\n_Learn about the person you're helping._\n- **Name:** Ana\n- **Timezone:**\n- **Pronouns:** _(optional)_\n\n## Context\n\nTiene una tienda.\n",
                &mut Dropped::default()
            )),
            ["Nombre: Ana\nContexto: Tiene una tienda."]
        );
    }
}
