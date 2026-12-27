//! Lectura local y de solo lectura de un fichero vCard aportado (#965, primer corte).
//!
//! No conecta con CardDAV, iCloud ni Contacts de Apple: solo interpreta el texto de un `.vcf`
//! que alguien ha aportado. El parser está acotado a vCard 3.0 y 4.0 y solo entiende FN, N,
//! EMAIL (varias por ficha), UID, líneas plegadas y escapes. El resto de propiedades se ignora
//! y nunca se guarda.
//!
//! Selección explícita: buscar por nombre devuelve [`Candidate`]s con una referencia opaca y
//! nunca un destinatario. Solo [`VcardBook::choose`] produce un [`Recipient`], y exige una
//! ficha (referencia o UID) y un índice concreto de dirección. Con dos fichas homónimas, por
//! tanto, nunca se elige una por nombre.
//!
//! Lo que sale hacia el modelo son el nombre y la dirección elegida, etiquetados con
//! [`SOURCE_LABEL`]. Notas, teléfonos, fotos y el resto de campos no se almacenan.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    io::{self, Read},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Etiqueta de procedencia de todo lo que sale de este módulo.
pub const SOURCE_LABEL: &str = "vCard aportada";

/// Tamaño máximo aceptado para un fichero aportado.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Cada [`VcardBook`] recibe un identificador distinto: una referencia solo vale en el
/// libro que la emitió.
static NEXT_BOOK_ID: AtomicU64 = AtomicU64::new(1);

/// Referencia opaca a una ficha de un libro concreto. Solo se obtiene de
/// [`VcardBook::search_by_name`] y solo sirve en ese mismo [`VcardBook`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CardRef {
    book: u64,
    ordinal: usize,
}

impl fmt::Debug for CardRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CardRef([opaca])")
    }
}

/// Problema encontrado al leer el fichero, con el número de línea donde se ve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseIssue {
    /// Línea (base 1) donde empieza la ficha o donde está el problema.
    pub line: usize,
    pub reason: String,
}

/// Resultado de buscar por nombre. No es un destinatario: solo sirve para elegir después.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    pub reference: CardRef,
    pub display_name: String,
    pub address_count: usize,
}

/// Cómo se identifica la ficha que se quiere elegir.
#[derive(Clone, PartialEq, Eq)]
pub enum Selector {
    Reference(CardRef),
    Uid(String),
}

/// Destinatario elegido: el único tipo que sale de este módulo hacia el modelo.
#[derive(Clone, PartialEq, Eq)]
pub struct Recipient {
    pub name: String,
    pub address: String,
    pub source: &'static str,
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("address_count", &self.address_count)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selector([opaco])")
    }
}

impl fmt::Debug for Recipient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Recipient([oculto])")
    }
}

/// Procedencia declarada por la persona, sin verificar la cuenta ni conectarse a ella.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    ICloud,
    Other,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactSource {
    SuppliedVcard(Origin),
    CardDav(Origin),
    AppleContacts(Origin),
}

impl ContactSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::SuppliedVcard(Origin::ICloud) => "vCard aportada (iCloud declarado)",
            Self::SuppliedVcard(Origin::Other) => "vCard aportada (otra procedencia)",
            Self::SuppliedVcard(Origin::Unknown) => SOURCE_LABEL,
            Self::CardDav(_) => "Libreta remota CardDAV (no disponible)",
            Self::AppleContacts(_) => "Contacts local de Apple (no disponible)",
        }
    }
}

/// Acceso local revocable. Solo se conservan las fichas concedidas, sin sincronización
/// ni permisos de marketing. Una nueva concesión no reactiva elecciones anteriores.
pub struct ContactAccess {
    source: ContactSource,
    account: crate::email::AccountId,
    cards: Vec<GrantedCard>,
}

struct GrantedCard {
    grant: uuid::Uuid,
    card: Card,
}

impl fmt::Debug for ContactAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactAccess([oculto])")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ContactChoice {
    grant: uuid::Uuid,
    index: usize,
    address: String,
}

impl fmt::Debug for ContactChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactChoice([oculta])")
    }
}

impl ContactChoice {
    pub fn address(&self) -> &str {
        &self.address
    }
}

impl ContactAccess {
    pub fn local(
        book: VcardBook,
        origin: Origin,
        account: crate::email::AccountId,
        allowed: &[CardRef],
    ) -> Self {
        Self {
            source: ContactSource::SuppliedVcard(origin),
            account,
            cards: book
                .granted_cards(allowed)
                .map(|card| GrantedCard {
                    grant: uuid::Uuid::now_v7(),
                    card,
                })
                .collect(),
        }
    }

    pub fn revoke(&mut self) {
        self.cards.clear();
    }

    /// Sustituye la instantánea completa de esta agenda. Solo continúan fichas
    /// concedidas en ambas lecturas con UID inequívoco. Nunca amplía el permiso.
    pub fn refresh(
        &mut self,
        source: ContactSource,
        account: &crate::email::AccountId,
        book: VcardBook,
        allowed: &[CardRef],
    ) -> Result<(), ChooseError> {
        if source != self.source || account != &self.account {
            return Err(ChooseError::NotFound);
        }
        let previous: HashMap<_, _> = self
            .cards
            .iter()
            .filter_map(|entry| Some((entry.card.uid.as_deref()?, entry)))
            .collect();
        self.cards = book
            .granted_cards(allowed)
            .filter_map(|card| {
                let old = previous.get(card.uid.as_deref()?)?;
                // Una vuelta a los valores anteriores tampoco restaura la revisión.
                let grant = if old.card.addresses == card.addresses
                    && old.card.display_name == card.display_name
                {
                    old.grant
                } else {
                    uuid::Uuid::now_v7()
                };
                Some(GrantedCard { grant, card })
            })
            .collect();
        Ok(())
    }

    pub fn choose(
        &self,
        source: ContactSource,
        account: &crate::email::AccountId,
        card: &CardRef,
        index: usize,
    ) -> Result<ContactChoice, ChooseError> {
        if source != self.source || account != &self.account {
            return Err(ChooseError::NotFound);
        }
        let entry = self
            .cards
            .iter()
            .find(|entry| &entry.card.reference == card)
            .ok_or(ChooseError::NotFound)?;
        Ok(ContactChoice {
            grant: entry.grant,
            index,
            address: entry.card.address(index)?.to_owned(),
        })
    }

    pub fn permits(&self, choice: &ContactChoice) -> bool {
        self.cards.iter().any(|entry| {
            entry.grant == choice.grant
                && entry.card.addresses.get(choice.index) == Some(&choice.address)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChooseError {
    /// No hay ficha bien formada con esa referencia o ese UID.
    NotFound,
    /// Varias fichas comparten el UID: no se elige ninguna.
    AmbiguousUid,
    /// La ficha no tiene ninguna dirección.
    NoAddress,
    /// El índice pedido no existe en la ficha.
    AddressOutOfRange { available: usize },
}

impl fmt::Display for ChooseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("no hay ninguna ficha bien formada con esa selección"),
            Self::AmbiguousUid => {
                f.write_str("varias fichas comparten ese UID; no se elige ninguna")
            }
            Self::NoAddress => f.write_str("la ficha no tiene ninguna dirección de correo"),
            Self::AddressOutOfRange { available } => {
                write!(
                    f,
                    "la dirección pedida no existe; la ficha tiene {available}"
                )
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Card {
    reference: CardRef,
    display_name: String,
    uid: Option<String>,
    addresses: Vec<String>,
}

impl Card {
    fn address(&self, index: usize) -> Result<&str, ChooseError> {
        match self.addresses.get(index) {
            Some(address) => Ok(address),
            None if self.addresses.is_empty() => Err(ChooseError::NoAddress),
            None => Err(ChooseError::AddressOutOfRange {
                available: self.addresses.len(),
            }),
        }
    }
}

/// Fichas bien formadas de un fichero aportado, más los problemas encontrados.
#[derive(Clone, PartialEq, Eq)]
pub struct VcardBook {
    cards: Vec<Card>,
    issues: Vec<ParseIssue>,
}

impl fmt::Debug for VcardBook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "VcardBook {{ fichas: {}, problemas: {} }}",
            self.cards.len(),
            self.issues.len()
        )
    }
}

impl VcardBook {
    fn granted_cards(self, allowed: &[CardRef]) -> impl Iterator<Item = Card> {
        let allowed: HashSet<_> = allowed.iter().cloned().collect();
        // Contar antes de filtrar impide confundir un homónimo sin permiso.
        let mut counts = HashMap::new();
        for uid in self.cards.iter().filter_map(|card| card.uid.clone()) {
            *counts.entry(uid).or_insert(0usize) += 1;
        }
        let clean = self.issues.is_empty();
        self.cards.into_iter().filter_map(move |mut card| {
            if !allowed.contains(&card.reference) {
                return None;
            }
            card.uid = card.uid.filter(|uid| clean && counts.get(uid) == Some(&1));
            Some(card)
        })
    }

    /// Interpreta el texto de un fichero vCard. Las fichas mal formadas no entran en la
    /// selección y se describen en [`VcardBook::issues`] con su número de línea.
    /// Rechaza un texto que supere [`MAX_BYTES`], también al llamarlo directamente.
    pub fn parse(input: &str) -> io::Result<Self> {
        if input.len() as u64 > MAX_BYTES {
            return Err(too_large(input.len() as u64));
        }
        let id = NEXT_BOOK_ID.fetch_add(1, Ordering::Relaxed);
        let input = input.trim_start_matches('\u{feff}');
        let mut cards = Vec::new();
        let mut issues = Vec::new();
        let mut current: Option<Builder> = None;

        for (line, text) in unfold(input) {
            if text.trim().is_empty() {
                continue;
            }
            let Some((name, value)) = split_property(&text) else {
                push_issue(
                    &mut issues,
                    current.as_mut(),
                    line,
                    "línea sin formato «NOMBRE:valor»",
                );
                continue;
            };
            let value = value.trim();

            if name == "BEGIN" {
                if !value.eq_ignore_ascii_case("VCARD") {
                    push_issue(
                        &mut issues,
                        current.as_mut(),
                        line,
                        "BEGIN distinto de VCARD",
                    );
                    continue;
                }
                if let Some(abandoned) = current.take() {
                    issues.push(ParseIssue {
                        line: abandoned.start,
                        reason: "ficha sin END:VCARD antes de otra BEGIN".into(),
                    });
                }
                current = Some(Builder::new(line));
                continue;
            }

            if name == "END" {
                if !value.eq_ignore_ascii_case("VCARD") {
                    push_issue(&mut issues, current.as_mut(), line, "END distinto de VCARD");
                } else if let Some(done) = current.take() {
                    finish(done, id, &mut cards, &mut issues);
                } else {
                    issues.push(ParseIssue {
                        line,
                        reason: "END:VCARD sin BEGIN:VCARD".into(),
                    });
                }
                continue;
            }

            let Some(open) = current.as_mut() else {
                issues.push(ParseIssue {
                    line,
                    reason: "línea fuera de una ficha vCard".into(),
                });
                continue;
            };
            match name.as_str() {
                "VERSION" => open.version = Some(value.to_string()),
                "FN" => {
                    let full = unescape(value);
                    if !full.is_empty() && open.full_name.is_none() {
                        open.full_name = Some(full);
                    }
                }
                "N" => {
                    let parts = split_unescaped_semicolons(value);
                    let family = parts.first().map(|p| unescape(p)).unwrap_or_default();
                    let given = parts.get(1).map(|p| unescape(p)).unwrap_or_default();
                    let full = [given, family]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !full.is_empty() && open.structured_name.is_none() {
                        open.structured_name = Some(full);
                    }
                }
                "UID" => {
                    let uid = unescape(value);
                    if uid.is_empty() || open.uid.is_some() {
                        push_issue(&mut issues, Some(open), line, "UID vacío o repetido");
                    } else {
                        open.uid = Some(uid);
                    }
                }
                "EMAIL" => {
                    let address = unescape(value);
                    if is_plausible_address(&address) {
                        open.addresses.push(address);
                    } else {
                        open.bad = true;
                        issues.push(ParseIssue {
                            line,
                            reason: "EMAIL sin formato de dirección".into(),
                        });
                    }
                }
                _ => {}
            }
        }

        if let Some(open) = current {
            issues.push(ParseIssue {
                line: open.start,
                reason: "ficha sin END:VCARD al final del fichero".into(),
            });
        }

        Ok(Self { cards, issues })
    }

    /// Problemas de lectura, con su número de línea.
    pub fn issues(&self) -> &[ParseIssue] {
        &self.issues
    }

    /// Número de fichas bien formadas.
    pub fn card_count(&self) -> usize {
        self.cards.len()
    }

    /// Candidatos cuyo nombre contiene la consulta (sin distinguir mayúsculas ni espacios
    /// repetidos). Nunca devuelve destinatarios.
    pub fn search_by_name(&self, query: &str) -> Vec<Candidate> {
        let needle = normalize(query);
        if needle.is_empty() {
            return Vec::new();
        }
        self.cards
            .iter()
            .filter(|card| normalize(&card.display_name).contains(&needle))
            .map(|card| Candidate {
                reference: card.reference.clone(),
                display_name: card.display_name.clone(),
                address_count: card.addresses.len(),
            })
            .collect()
    }

    /// Elige una dirección concreta de una ficha concreta. No hay forma de elegir solo por
    /// nombre: la selección exige referencia o UID, y el índice de la dirección.
    pub fn choose(
        &self,
        selector: &Selector,
        address_index: usize,
    ) -> Result<Recipient, ChooseError> {
        let card = match selector {
            Selector::Reference(reference) => self
                .cards
                .iter()
                .find(|card| &card.reference == reference)
                .ok_or(ChooseError::NotFound)?,
            Selector::Uid(uid) => {
                let mut hits = self
                    .cards
                    .iter()
                    .filter(|card| card.uid.as_deref() == Some(uid.as_str()));
                let first = hits.next().ok_or(ChooseError::NotFound)?;
                if hits.next().is_some() {
                    return Err(ChooseError::AmbiguousUid);
                }
                first
            }
        };
        Ok(Recipient {
            name: card.display_name.clone(),
            address: card.address(address_index)?.to_owned(),
            source: SOURCE_LABEL,
        })
    }
}

/// Lee un fichero `.vcf` aportado en modo solo lectura, con tope de tamaño.
/// El tope se aplica al leer los bytes, no a la longitud anunciada por el sistema de
/// ficheros: así un fichero que crece o se sustituye durante la lectura también se corta.
pub fn load(path: &Path) -> io::Result<VcardBook> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "el fichero no está en UTF-8"))?;
    VcardBook::parse(&text)
}

fn too_large(size: u64) -> io::Error {
    io::Error::other(format!(
        "la vCard ocupa {size} bytes y el máximo es {MAX_BYTES}"
    ))
}

/// Ficha en construcción. Cualquier problema la marca como mal formada.
struct Builder {
    start: usize,
    bad: bool,
    version: Option<String>,
    full_name: Option<String>,
    structured_name: Option<String>,
    uid: Option<String>,
    addresses: Vec<String>,
}

impl Builder {
    fn new(start: usize) -> Self {
        Self {
            start,
            bad: false,
            version: None,
            full_name: None,
            structured_name: None,
            uid: None,
            addresses: Vec::new(),
        }
    }
}

/// Registra un problema y, si hay una ficha abierta, la marca como mal formada.
fn push_issue(issues: &mut Vec<ParseIssue>, open: Option<&mut Builder>, line: usize, reason: &str) {
    if let Some(open) = open {
        open.bad = true;
    }
    issues.push(ParseIssue {
        line,
        reason: reason.into(),
    });
}

fn finish(card: Builder, book: u64, cards: &mut Vec<Card>, issues: &mut Vec<ParseIssue>) {
    if card.bad {
        return;
    }
    if !matches!(card.version.as_deref(), Some("3.0" | "4.0")) {
        issues.push(ParseIssue {
            line: card.start,
            reason: "versión ausente o no soportada (se aceptan 3.0 y 4.0)".into(),
        });
        return;
    }
    let Some(display_name) = card.full_name.or(card.structured_name) else {
        issues.push(ParseIssue {
            line: card.start,
            reason: "ficha sin nombre (FN ni N)".into(),
        });
        return;
    };
    cards.push(Card {
        reference: CardRef {
            book,
            ordinal: cards.len() + 1,
        },
        display_name,
        uid: card.uid,
        addresses: card.addresses,
    });
}

/// Une las líneas plegadas (que empiezan por espacio o tabulador) con la anterior.
/// Devuelve cada línea lógica con el número de su primera línea física.
fn unfold(input: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for (index, raw) in input.lines().enumerate() {
        let folded = raw.strip_prefix(' ').or_else(|| raw.strip_prefix('\t'));
        if let (Some(rest), Some((_, last))) = (folded, out.last_mut()) {
            last.push_str(rest);
        } else {
            out.push((index + 1, raw.to_string()));
        }
    }
    out
}

/// Separa «NOMBRE;PARAMETROS:valor». Ignora grupos («item1.EMAIL») y parámetros, y busca los
/// dos puntos fuera de comillas.
fn split_property(line: &str) -> Option<(String, &str)> {
    let mut in_quotes = false;
    let mut colon = None;
    for (index, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let at = colon?;
    let head = &line[..at];
    let value = &line[at + 1..];
    let name_part = head.split(';').next()?;
    let name = name_part.rsplit('.').next()?.trim().to_ascii_uppercase();
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    valid.then_some((name, value))
}

/// Deshace los escapes de vCard (`\\`, `\,`, `\;`, `\n`). Un salto de línea escapado pasa a
/// espacio, porque los nombres y direcciones se muestran en una línea.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push(' '),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out.trim().to_string()
}

/// Parte un valor por los `;` no escapados (campos de N).
fn split_unescaped_semicolons(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (index, c) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            ';' => {
                parts.push(&raw[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&raw[start..]);
    parts
}

/// Comprobación mínima: `local@dominio.tld`, sin espacios. No valida el correo a fondo.
fn is_plausible_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !address.chars().any(char::is_whitespace)
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une líneas con CRLF, como suelen venir los `.vcf`.
    fn vcf(lines: &[&str]) -> String {
        let mut text = lines.join("\r\n");
        text.push_str("\r\n");
        text
    }

    fn parse(input: &str) -> VcardBook {
        VcardBook::parse(input).expect("entrada dentro del límite")
    }

    #[test]
    fn referencia_de_otro_libro_no_elige_destinatario() {
        let text = vcf(&[
            "BEGIN:VCARD",
            "VERSION:4.0",
            "FN:Ana Uno",
            "EMAIL:ana@example.test",
            "END:VCARD",
        ]);
        let first = parse(&text);
        let second = parse(&text);
        let reference = first
            .search_by_name("Ana")
            .into_iter()
            .next()
            .expect("candidata")
            .reference;

        assert!(
            first
                .choose(&Selector::Reference(reference.clone()), 0)
                .is_ok()
        );
        assert_eq!(
            second.choose(&Selector::Reference(reference), 0),
            Err(ChooseError::NotFound)
        );
    }

    #[test]
    fn texto_por_encima_del_limite_se_rechaza_al_parsear() {
        let text = "x".repeat(MAX_BYTES as usize + 1);
        assert!(VcardBook::parse(&text).is_err());
    }

    #[test]
    fn load_lee_dentro_del_limite_y_corta_el_que_lo_supera() {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let small = dir.path().join("pequeno.vcf");
        std::fs::write(
            &small,
            vcf(&[
                "BEGIN:VCARD",
                "VERSION:3.0",
                "FN:Ana Carga",
                "EMAIL:ana@example.test",
                "END:VCARD",
            ]),
        )
        .expect("escribir fichero pequeño");
        let book = load(&small).expect("fichero dentro del límite");
        assert_eq!(book.card_count(), 1);

        let big = dir.path().join("grande.vcf");
        std::fs::write(&big, vec![b'a'; MAX_BYTES as usize + 1]).expect("escribir fichero grande");
        assert!(load(&big).is_err());
    }

    #[test]
    fn load_acepta_exactamente_el_limite_y_rechaza_un_byte_mas() {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let exact = dir.path().join("exacto.vcf");
        std::fs::write(&exact, vec![b'\n'; MAX_BYTES as usize]).expect("escribir fichero exacto");
        assert_eq!(
            load(&exact).expect("exacto dentro del límite").card_count(),
            0
        );

        let plus_one = dir.path().join("mas-uno.vcf");
        std::fs::write(&plus_one, vec![b'\n'; MAX_BYTES as usize + 1])
            .expect("escribir fichero con un byte de más");
        let err = load(&plus_one).expect_err("un byte de más debe rechazarse");
        assert_eq!(err.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn load_informa_de_error_de_lectura() {
        // Un directorio se abre, pero no se puede leer como fichero: el error de E/S sale tal cual.
        let dir = tempfile::tempdir().expect("directorio temporal");
        assert!(load(dir.path()).is_err());
        let missing = dir.path().join("no-existe.vcf");
        let err = load(&missing).expect_err("fichero inexistente");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn refresh_never_extends_access_or_matches_by_name_or_position() {
        let card = |uid: &str| {
            format!("BEGIN:VCARD\nVERSION:4.0\nFN:Alias\n{uid}EMAIL:a@example.test\nEND:VCARD\n")
        };
        let first = card("UID:one\n");
        let second = card("UID:two\n");
        let book = parse(&format!("{first}{second}"));
        let original = &book.search_by_name("Alias")[0].reference;
        let account = crate::email::AccountId::new("agenda").unwrap();
        let grant = || {
            ContactAccess::local(
                book.clone(),
                Origin::Unknown,
                account.clone(),
                std::slice::from_ref(original),
            )
        };
        let mut access = grant();
        let source = ContactSource::SuppliedVcard(Origin::Unknown);
        let choice = access.choose(source, &account, original, 0).unwrap();
        let other = crate::email::AccountId::new("otra").unwrap();
        assert!(access.refresh(source, &other, parse(""), &[]).is_err());
        let reordered = parse(&format!("{second}{first}"));
        let hits = reordered.search_by_name("Alias");
        let refs = [hits[0].reference.clone(), hits[1].reference.clone()];
        access.refresh(source, &account, reordered, &refs).unwrap();
        assert!(access.permits(&choice));
        assert!(access.choose(source, &account, &refs[0], 0).is_err());
        assert_eq!(
            access.choose(source, &account, &refs[1], 0).unwrap(),
            choice
        );
        let mut restricted = grant();
        let prior = restricted.choose(source, &account, original, 0).unwrap();
        restricted
            .refresh(source, &account, book.clone(), &[])
            .unwrap();
        assert!(!restricted.permits(&prior));
        for text in [card(""), format!("{first}{first}"), second] {
            let mut scoped = grant();
            let prior = scoped.choose(source, &account, original, 0).unwrap();
            let book = parse(&text);
            let selected = &book.search_by_name("Alias")[0].reference;
            scoped
                .refresh(source, &account, book, std::slice::from_ref(selected))
                .unwrap();
            assert!(!scoped.permits(&prior));
            assert!(scoped.choose(source, &account, selected, 0).is_err());
        }
        access.revoke();
        access
            .refresh(
                source,
                &account,
                book.clone(),
                std::slice::from_ref(original),
            )
            .unwrap();
        assert!(access.choose(source, &account, original, 0).is_err());
        assert!(!access.permits(&choice));
    }

    fn book_with_private_fields() -> VcardBook {
        parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Ana García",
            "N:García;Ana;;;",
            "EMAIL;TYPE=HOME:ana.personal@example.test",
            "EMAIL;TYPE=WORK:ana.trabajo@example.test",
            "TEL;TYPE=CELL:+34 600 000 000",
            "NOTE:nota privada de prueba",
            "ORG:Empresa Ficticia",
            "PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQSkZJRgABAQ==",
            "UID:uid-ana-1",
            "END:VCARD",
        ]))
    }

    #[test]
    fn exposes_only_expected_contact_fields() {
        let book = book_with_private_fields();
        let candidates = book.search_by_name("ana garcía");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].display_name, "Ana García");
        assert_eq!(candidates[0].address_count, 2);

        let Recipient {
            name,
            address,
            source,
        } = book
            .choose(&Selector::Uid("uid-ana-1".into()), 1)
            .expect("la ficha existe y tiene dos direcciones");
        assert_eq!(name, "Ana García");
        assert_eq!(address, "ana.trabajo@example.test");
        assert_eq!(source, SOURCE_LABEL);
    }

    #[test]
    fn debug_hides_contact_fields_and_uid() {
        let book = book_with_private_fields();
        let candidates = book.search_by_name("ana garcía");
        let selector = Selector::Uid("uid-ana-1".into());
        let recipient = book.choose(&selector, 1).unwrap();
        let account = crate::email::AccountId::new("agenda-oculta").unwrap();
        let card = &candidates[0].reference;
        let mut access = ContactAccess::local(
            book.clone(),
            Origin::Other,
            account.clone(),
            std::slice::from_ref(card),
        );
        let source = ContactSource::SuppliedVcard(Origin::Other);
        let updated = book_with_private_fields();
        let reference = &updated.search_by_name("Ana")[0].reference;
        access
            .refresh(source, &account, updated, std::slice::from_ref(reference))
            .unwrap();
        let choice = access.choose(source, &account, reference, 1).unwrap();
        let exposed =
            format!("{book:?} {candidates:?} {recipient:?} {selector:?} {access:?} {choice:?}");
        for secreto in [
            "agenda-oculta",
            "Ana García",
            "@example.test",
            "600 000",
            "nota privada",
            "Empresa Ficticia",
            "/9j/",
            "uid-ana-1",
        ] {
            assert!(!exposed.contains(secreto), "se filtró «{secreto}»");
        }
    }

    #[test]
    fn despliega_lineas_plegadas_y_deshace_escapes() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:4.0",
            "FN:Ana Gar",
            "\tcía",
            "N:Pérez\\, Ana;Ana\\;Lu;;;",
            "EMAIL:ana.lu@example.test",
            "END:VCARD",
        ]));
        let candidates = book.search_by_name("ana garcía");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].display_name, "Ana García");

        let escaped = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:3.0",
            "N:Pérez\\, Ana;;;;",
            "FN:Pérez\\, Ana\\; equipo",
            "EMAIL:equipo@example.test",
            "UID:uid-escapes",
            "END:VCARD",
        ]));
        let found = escaped.search_by_name("pérez");
        assert_eq!(found[0].display_name, "Pérez, Ana; equipo");
    }

    #[test]
    fn dos_homonimas_no_eligen_destinatario_por_nombre() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Ana García",
            "EMAIL:uno@example.test",
            "UID:uid-1",
            "END:VCARD",
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Ana  García",
            "EMAIL:dos@example.test",
            "UID:uid-2",
            "END:VCARD",
        ]));
        let candidates = book.search_by_name("Ana García");
        assert_eq!(candidates.len(), 2);
        assert_ne!(candidates[0].reference, candidates[1].reference);

        // La búsqueda no produce destinatarios; elegir exige una ficha concreta.
        let by_ref = book
            .choose(&Selector::Reference(candidates[1].reference.clone()), 0)
            .expect("la referencia viene de la búsqueda");
        assert_eq!(by_ref.address, "dos@example.test");

        let by_uid = book
            .choose(&Selector::Uid("uid-1".into()), 0)
            .expect("UID único");
        assert_eq!(by_uid.address, "uno@example.test");
        assert_eq!(
            book.choose(&Selector::Uid("no-existe".into()), 0),
            Err(ChooseError::NotFound)
        );
    }

    #[test]
    fn uid_repetido_no_elige_ninguna_ficha() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Ana García",
            "EMAIL:uno@example.test",
            "UID:mismo",
            "END:VCARD",
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Luis Ejemplo",
            "EMAIL:dos@example.test",
            "UID:mismo",
            "END:VCARD",
        ]));
        assert_eq!(
            book.choose(&Selector::Uid("mismo".into()), 0),
            Err(ChooseError::AmbiguousUid)
        );
    }

    #[test]
    fn ficha_sin_direccion_y_direccion_fuera_de_rango() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:3.0",
            "FN:Sin Correo",
            "UID:sin-correo",
            "END:VCARD",
            "BEGIN:VCARD",
            "VERSION:4.0",
            "FN:Con Uno",
            "EMAIL:uno@example.test",
            "UID:con-uno",
            "END:VCARD",
        ]));
        let found = book.search_by_name("sin correo");
        assert_eq!(found[0].address_count, 0);
        assert_eq!(
            book.choose(&Selector::Uid("sin-correo".into()), 0),
            Err(ChooseError::NoAddress)
        );
        assert_eq!(
            book.choose(&Selector::Uid("con-uno".into()), 3),
            Err(ChooseError::AddressOutOfRange { available: 1 })
        );
    }

    #[test]
    fn fichas_mal_formadas_se_senalan_con_su_linea() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",               // 1
            "VERSION:3.0",               // 2
            "FN:Sin Final",              // 3
            "EMAIL:final@example.test",  // 4
            "BEGIN:VCARD",               // 5 (la anterior queda sin END)
            "VERSION:2.1",               // 6
            "FN:Version Vieja",          // 7
            "END:VCARD",                 // 8
            "BEGIN:VCARD",               // 9
            "VERSION:3.0",               // 10
            "FN:Linea Rota",             // 11
            "esto no es una propiedad",  // 12
            "END:VCARD",                 // 13
            "BEGIN:VCARD",               // 14
            "VERSION:3.0",               // 15
            "FN:Correo Malo",            // 16
            "EMAIL:no-es-un-correo",     // 17
            "END:VCARD",                 // 18
            "BEGIN:VCARD",               // 19
            "VERSION:3.0",               // 20
            "EMAIL:sin@nombre.test",     // 21
            "END:VCARD",                 // 22
            "BEGIN:VCARD",               // 23
            "VERSION:3.0",               // 24
            "FN:Valida",                 // 25
            "EMAIL:valida@example.test", // 26
            "END:VCARD",                 // 27
        ]));
        assert_eq!(
            book.card_count(),
            1,
            "solo la ficha válida entra en la selección"
        );
        assert_eq!(book.search_by_name("valida").len(), 1);
        for name in ["sin final", "version vieja", "linea rota", "correo malo"] {
            assert!(
                book.search_by_name(name).is_empty(),
                "{name} no debe ser elegible"
            );
        }

        // Línea de cada problema: la ficha sin END (1), la de versión no soportada (5, donde
        // empieza), la propiedad suelta (12), el correo mal formado (17) y la ficha sin nombre (19).
        let lines: Vec<usize> = book.issues().iter().map(|issue| issue.line).collect();
        assert_eq!(lines, vec![1, 5, 12, 17, 19]);
    }

    #[test]
    fn fichero_sin_fin_y_lineas_sueltas_se_senalan() {
        let book = parse(&vcf(&[
            "fuera de cualquier ficha", // 1
            "BEGIN:VCARD",              // 2
            "VERSION:3.0",              // 3
            "FN:Sin Cierre",            // 4
        ]));
        assert_eq!(book.card_count(), 0);
        let lines: Vec<usize> = book.issues().iter().map(|issue| issue.line).collect();
        assert_eq!(lines, vec![1, 2]);
    }

    #[test]
    fn acepta_parametros_con_dos_puntos_entre_comillas() {
        let book = parse(&vcf(&[
            "BEGIN:VCARD",
            "VERSION:4.0",
            "FN;X-NOTA=\"a:b\":Ana Parámetros",
            "item1.EMAIL;TYPE=work:ana@example.test",
            "UID:uid-param",
            "END:VCARD",
        ]));
        let recipient = book
            .choose(&Selector::Uid("uid-param".into()), 0)
            .expect("ficha válida");
        assert_eq!(recipient.name, "Ana Parámetros");
        assert_eq!(recipient.address, "ana@example.test");
    }

    #[test]
    fn fichero_vacio_no_tiene_fichas() {
        let book = parse("");
        assert_eq!(book.card_count(), 0);
        assert!(book.search_by_name("   ").is_empty());
        assert_eq!(
            book.choose(&Selector::Uid(String::new()), 0),
            Err(ChooseError::NotFound)
        );
        assert_eq!(format!("{book:?}"), "VcardBook { fichas: 0, problemas: 0 }");
    }
}
