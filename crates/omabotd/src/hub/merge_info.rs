//! Datos informativos de `merge_readiness` para la tarjeta «PR listo» (#537): quién revisó y
//! qué versión, si la rama va por detrás de la base y cuántas limitaciones declara el PR.
//!
//! No deciden nada: si el PR se puede fusionar lo dice [`super::merge::assess`]. Lo que la forja
//! no da va ausente, y que falle la consulta de uno no afecta al resto.

use std::time::Duration;

use omabot_forge::{Forge, Mergeability, PullRequest, RepoRef, Review, ReviewAction};
use omabot_proto::{
    MergeJobs, MergeReview, MergeReviewAction, OmittedCase, TestArtifact, TestArtifactState,
    TestReport, TestRunState,
};

use super::merge::valid_sha;
use super::prsync::standing_request;
use crate::redact;

/// Plazo de la consulta que solo sirve para estos datos: la persona está esperando la tarjeta.
const EXTRA_TIMEOUT: Duration = Duration::from_secs(5);
/// Caracteres, como mucho, de una cuenta de la forja.
const MAX_LOGIN: usize = 60;
/// Caracteres, como mucho, del nombre de un control de CI de la forja.
const MAX_CHECK_NAME: usize = 80;
/// Bytes, como mucho, de la descripción del PR en la que se buscan las limitaciones.
const MAX_BODY: usize = 64 * 1024;
const MAX_OMITTED_CASES: usize = 100;
const MAX_ARTIFACTS: usize = 20;
const MAX_TEST_NAME_CHARS: usize = 120;
const OMITTED_METADATA: &str = "[omitido]";

/// ¿Consta si hay conflictos? O los hay, o la forja dice que se puede fusionar o que solo va por
/// detrás. Lo demás (aún lo calcula, borrador, bloqueado por otra cosa…) no lo aclara.
pub(super) fn conflicts_known(conflicts: bool, pr: &PullRequest) -> bool {
    conflicts
        || matches!(
            pr.mergeability,
            Mergeability::Mergeable | Mergeability::Behind
        )
}

pub(super) fn jobs(pr: &PullRequest) -> Option<MergeJobs> {
    pr.checks.as_ref().map(|c| MergeJobs {
        total: c.total,
        success: c.success,
        pending: c.pending,
        failure: c.failure,
        skipped_names: pr.skipped_names.as_ref().map(|names| {
            let mut clean = Vec::new();
            for name in names {
                let name = plain(name, MAX_CHECK_NAME).unwrap_or_else(|| "sin nombre".into());
                if !clean.contains(&name) {
                    clean.push(name);
                }
            }
            clean
        }),
        skipped_names_truncated: pr.skipped_names_truncated,
    })
}

/// Copia el informe solo si pertenece a la cabecera consultada. Los campos externos se limitan
/// y los metadatos de artefacto nunca admiten URLs, rutas ni credenciales.
pub(super) fn test_report(pr: &PullRequest) -> Option<TestReport> {
    let report = pr
        .test_report
        .as_ref()
        .filter(|r| r.head_sha == pr.head_sha)?;
    Some(TestReport {
        head_sha: report.head_sha.clone(),
        attempt: report.attempt,
        state: match report.state {
            omabot_forge::TestRunState::Pending => TestRunState::Pending,
            omabot_forge::TestRunState::Passed => TestRunState::Passed,
            omabot_forge::TestRunState::Failed => TestRunState::Failed,
        },
        passed: report.passed,
        failed: report.failed,
        omitted: report.omitted,
        unknown: report.unknown,
        unreported_jobs: report
            .unreported_jobs
            .iter()
            .take(20)
            .map(|name| safe_test_name(name))
            .collect(),
        omitted_cases: report
            .omitted_cases
            .iter()
            .take(MAX_OMITTED_CASES)
            .map(|c| OmittedCase {
                name: safe_test_name(&c.name),
                reason: safe_test_name(&c.reason),
            })
            .collect(),
        artifacts: report
            .artifacts
            .iter()
            .take(MAX_ARTIFACTS)
            .map(|a| TestArtifact {
                name: safe_test_name(&a.name),
                provenance: safe_provenance(&a.provenance),
                state: match a.state {
                    omabot_forge::TestArtifactState::Available => TestArtifactState::Available,
                    omabot_forge::TestArtifactState::Expired => TestArtifactState::Expired,
                    omabot_forge::TestArtifactState::Forbidden => TestArtifactState::Forbidden,
                },
            })
            .collect(),
    })
}

/// Acepta nombres cortos de pruebas con caracteres de uso corriente, sin cadenas que parezcan
/// identificadores opacos.
fn safe_test_name(value: &str) -> String {
    let value = value.trim_matches(' ');
    let valid_chars = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | ':' | '-');
    let mut run = 0;
    let mut has_long_alphanumeric_run = false;
    for c in value.chars() {
        if c.is_alphanumeric() {
            run += 1;
            has_long_alphanumeric_run |= run >= 24;
        } else {
            run = 0;
        }
    }
    if !value.is_empty()
        && value.chars().count() <= MAX_TEST_NAME_CHARS
        && value.chars().all(valid_chars)
        && !has_long_alphanumeric_run
    {
        value.to_owned()
    } else {
        OMITTED_METADATA.to_owned()
    }
}

/// La procedencia nunca se acepta desde texto libre: solo estos valores del informe local.
fn safe_provenance(value: &str) -> String {
    match value {
        "CI escritorio" | "CI núcleo" => value.to_owned(),
        _ => OMITTED_METADATA.to_owned(),
    }
}

/// ¿Va por detrás de la base, y cuántos commits? En GitHub, una petición; en Gitea y Forgejo,
/// ninguna (lo dice el propio PR, sin la cantidad).
pub(super) async fn behind(
    forge: &dyn Forge,
    repo: &RepoRef,
    pr: &PullRequest,
) -> (Option<bool>, Option<u32>) {
    let asked = forge.commits_behind(repo, &pr.base, &pr.head_sha);
    match tokio::time::timeout(EXTRA_TIMEOUT, asked).await {
        Ok(Ok(Some(n))) => return (Some(n > 0), Some(n)),
        Ok(Ok(None)) => {}
        Ok(Err(e)) => tracing::debug!(pr = pr.number, "sin la distancia a la base: {e}"),
        Err(_) => tracing::debug!(pr = pr.number, "sin la distancia a la base: plazo agotado"),
    }
    let known = pr
        .behind
        .or((pr.mergeability == Mergeability::Behind).then_some(true));
    (known, None)
}

/// Texto de la forja en una línea y acotado: sin caracteres de control ni marcas de dirección.
fn plain(text: &str, max: usize) -> Option<String> {
    let clean: String = text
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{2060}'
                        | '\u{feff}'
                )
        })
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| redact::clip(clean, max).0)
}

/// La revisión que se enseña. Con `downgraded`, el revisor pidió cambios sobre esta cabecera,
/// pero se publicaron como comentario por ir con la cuenta del autor (#51).
pub(super) fn review(
    pr: &PullRequest,
    reviews: &[Review],
    downgraded: bool,
) -> Option<MergeReview> {
    let current = |r: &Review| {
        r.commit_id
            .as_deref()
            .filter(|_| !pr.head_sha.is_empty())
            .map(|c| c == pr.head_sha)
    };
    let by_author = |r: &Review| pr.author.is_some() && r.author == pr.author;
    let asked = standing_request(pr, reviews).or_else(|| {
        reviews
            .iter()
            .filter(|r| downgraded && by_author(r) && current(r) == Some(true))
            .max_by_key(|r| r.id)
    });
    let (r, action) = match asked {
        Some(r) => (r, MergeReviewAction::RequestChanges),
        None => {
            // Los comentarios del propio autor (sus respuestas) solo valen si no hay otra cosa;
            // luego, la versión actual, un veredicto antes que un comentario y la más nueva.
            let r = reviews.iter().max_by_key(|r| {
                let version = match current(r) {
                    Some(true) => 2,
                    None => 1,
                    Some(false) => 0,
                };
                let verdict = r.action != ReviewAction::Comment;
                (!by_author(r), version, verdict, r.id)
            })?;
            let action = match r.action {
                ReviewAction::Approve => MergeReviewAction::Approve,
                ReviewAction::RequestChanges => MergeReviewAction::RequestChanges,
                ReviewAction::Comment => MergeReviewAction::Comment,
            };
            (r, action)
        }
    };
    Some(MergeReview {
        author: r.author.as_ref().and_then(|a| plain(&a.login, MAX_LOGIN)),
        action,
        head_sha: r.commit_id.clone().filter(|c| valid_sha(c)),
        current: current(r),
    })
}

/// Título de una línea: `## Algo` (con su nivel) o la línea entera en negrita (nivel 7).
fn heading(line: &str) -> Option<(usize, &str)> {
    let text = line.trim();
    let level = text.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&level) && text[level..].starts_with(' ') {
        let title = text[level..].trim().trim_end_matches('#');
        return Some((level, title.trim_matches(['*', ':', ' '])));
    }
    let title = text
        .trim_end_matches(':')
        .strip_prefix("**")?
        .strip_suffix("**")?;
    (!title.contains("**")).then(|| (7, title.trim_matches([':', ' '])))
}

/// Texto de un punto de lista.
fn list_item(line: &str) -> Option<&str> {
    let text = line.trim_start();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = if digits > 0 {
        text[digits..].strip_prefix(['.', ')'])?
    } else {
        text.strip_prefix(['-', '*', '+'])?
    };
    rest.starts_with([' ', '\t']).then(|| rest.trim())
}

fn says_none(text: &str) -> bool {
    matches!(
        text.trim().trim_end_matches('.').to_lowercase().as_str(),
        "ninguna" | "ninguna conocida" | "no hay" | "no hay limitaciones" | "sin limitaciones"
    )
}

/// La línea sin sus comentarios HTML, estén en medio o vengan de líneas anteriores (`commented`).
/// Uno abierto dentro de código en línea («`<!--`») es texto.
fn visible(line: &str, commented: &mut bool) -> String {
    let mut out = String::new();
    let mut rest = line;
    let mut code = false;
    loop {
        if *commented {
            let Some(end) = rest.find("-->") else {
                return out;
            };
            *commented = false;
            rest = &rest[end + 3..];
        }
        let Some(start) = rest.find("<!--") else {
            out.push_str(rest);
            return out;
        };
        let before = &rest[..start];
        out.push_str(before);
        code ^= before.matches('`').count() % 2 == 1;
        if code {
            out.push_str("<!--");
        } else {
            *commented = true;
        }
        rest = &rest[start + 4..];
    }
}

/// Columna en la que empieza el texto de `line`, que arranca en la columna `start` (el tabulador
/// llega a la siguiente múltiplo de cuatro), y ese texto sin blancos alrededor.
fn indentation(line: &str, start: usize) -> (usize, &str) {
    let blank = [' ', '\t'];
    let text = line.trim_start_matches(blank);
    let column = line[..line.len() - text.len()]
        .bytes()
        .fold(start, |n, b| if b == b'\t' { n / 4 * 4 + 4 } else { n + 1 });
    (column, text.trim_end_matches(blank))
}

/// Columna en la que empieza el contenido de un punto de lista, y su texto. `text` es la línea
/// sin sangría y `column`, la de su marca.
fn item_content(text: &str, column: usize) -> Option<(usize, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let rest = if digits > 0 {
        text[digits..].strip_prefix(['.', ')'])?
    } else {
        text.strip_prefix(['-', '*', '+'])?
    };
    let after = column + text.len() - rest.len();
    let (content, rest) = indentation(rest, after);
    if rest.is_empty() || content > after + 4 {
        // Punto vacío, o que empieza con código sangrado: el margen es un solo espacio.
        return Some((after + 1, ""));
    }
    (content > after).then_some((content, rest))
}

/// Separador: tres o más `-`, `*` o `_` iguales, con o sin blancos.
fn is_rule(text: &str) -> bool {
    let mut marks = text.chars().filter(|c| !matches!(c, ' ' | '\t'));
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let mut len = 1;
    marks.all(|c| {
        len += 1;
        c == first
    }) && len >= 3
}

/// Márgenes de los puntos de lista abiertos, de fuera adentro: lo justo de Markdown para saber
/// desde dónde se cuenta la sangría de un bloque de código.
#[derive(Default)]
struct ListMargins {
    open: Vec<usize>,
    /// La línea anterior puede ser de un párrafo, que sigue aunque la próxima pierda sangría.
    prose: bool,
}

impl ListMargins {
    /// Cuántos puntos siguen abiertos con esa sangría y el margen del último (0 en la raíz).
    fn place(&self, indent: usize) -> (usize, usize) {
        let kept = self.open.iter().take_while(|m| **m <= indent).count();
        (kept, self.open[..kept].last().copied().unwrap_or(0))
    }

    /// Margen del bloque que abre una valla con esa sangría. `None` si lleva cuatro espacios o
    /// más desde él: entonces no es una valla.
    fn fence(&mut self, indent: usize) -> Option<usize> {
        let (kept, margin) = self.place(indent);
        if indent >= margin + 4 {
            return None;
        }
        self.open.truncate(kept);
        self.prose = false;
        Some(margin)
    }

    /// Apunta una línea que no es de un bloque con vallas y dice cómo leerla.
    fn line(&mut self, indent: usize, text: &str) -> Line {
        if text.is_empty() {
            self.prose = false;
            return Line::Text(0);
        }
        let (kept, margin) = self.place(indent);
        if indent >= margin + 4 {
            if !self.prose {
                self.open.truncate(kept);
            }
            return Line::Deep;
        }
        let rule = is_rule(text);
        let breaks = rule || (text.starts_with('#') && heading(text).is_some());
        let mut item = item_content(text, indent).filter(|_| !rule);
        if breaks || item.is_some() || !self.prose {
            self.open.truncate(kept);
        }
        self.prose = !breaks;
        // Un punto puede empezar con otro: «- - Una».
        while let Some((content, rest)) = item {
            self.open.push(content);
            if fence_open(rest).is_some() {
                return Line::ItemFence;
            }
            item = item_content(rest, content);
        }
        Line::Text(kept)
    }
}

/// Cómo leer una línea que no es de un bloque con vallas.
enum Line {
    /// Cuatro espacios o más desde su margen: es código sangrado o sigue un párrafo, nunca un
    /// título ni un punto.
    Deep,
    /// Un punto que abre un bloque de código en su misma línea: no se sigue.
    ItemFence,
    /// Lo demás, dentro de tantos puntos de lista.
    Text(usize),
}

/// Valla de un bloque de código, en una línea ya sin sangría: su carácter, cuántos lleva (tres
/// o más) y el texto de detrás.
fn fence_mark(text: &str) -> Option<(char, usize, &str)> {
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    // Las dos marcas son de un byte: la diferencia es cuántas hay.
    let len = text.len() - rest.len();
    (len >= 3).then_some((mark, len, rest))
}

/// Valla que abre un bloque. Con acentos graves detrás («```x```») es código en línea.
fn fence_open(text: &str) -> Option<(char, usize)> {
    fence_mark(text)
        .filter(|(mark, _, rest)| *mark != '`' || !rest.contains('`'))
        .map(|(mark, len, _)| (mark, len))
}

/// Cuántas limitaciones declara la descripción del PR: los puntos de su apartado «Limitaciones»
/// (uno si es un párrafo; ninguno si dice que no hay). `None` sin apartado o con él vacío. Los
/// puntos anidados, el código y los comentarios HTML no cuentan. Tampoco hay recuento si la
/// descripción es enorme, deja un comentario o un bloque de código sin cerrar, no está claro
/// dónde acaban o dice que no hay y añade algo más. No se lee todo Markdown: ante la duda, mejor
/// `None` que contar de menos.
pub(super) fn limitations(body: &str) -> Option<u32> {
    if body.len() > MAX_BODY {
        return None;
    }
    let mut section = None;
    // Carácter y longitud de la valla del bloque de código abierto, y el margen del bloque.
    let mut fence: Option<(char, usize, usize)> = None;
    let mut lists = ListMargins::default();
    let mut commented = false;
    // Nivel del primer punto, si ese punto dice que no hay, y puntos de su nivel.
    let mut first_item: Option<(usize, bool)> = None;
    let mut top = 0_u32;
    // Líneas con algo en el apartado: solo con una, «Ninguna» es cero.
    let mut said = 0_u32;
    // Si el primer párrafo dice que no hay.
    let mut first_prose: Option<bool> = None;
    for raw in body.lines() {
        let (indent, code) = indentation(raw, 0);
        if let Some((mark, len, margin)) = fence {
            // El punto de lista del bloque acaba aquí, y el bloque con él, sin valla de cierre:
            // está mal escrito y contar a partir de aquí sería adivinar.
            if indent < margin && !code.is_empty() {
                return None;
            }
            // Cierra una valla del mismo carácter, al menos igual de larga, sin nada detrás y a
            // menos de cuatro espacios del margen, lleve los que lleve la de apertura.
            let closes = fence_mark(code)
                .is_some_and(|(m, n, rest)| m == mark && n >= len && rest.is_empty());
            if closes && indent < margin + 4 {
                fence = None;
            }
            continue;
        }
        // Un comentario solo sigue en otra línea con seguridad si la abre en la raíz: dentro de
        // un punto o de un párrafo puede acabar con ellos, sin `-->`.
        let mut block = commented && !code.contains("-->");
        let mut depth = 0;
        if !commented {
            fence =
                fence_open(code).and_then(|(mark, len)| Some((mark, len, lists.fence(indent)?)));
            if fence.is_some() {
                continue;
            }
            match lists.line(indent, code) {
                Line::ItemFence => return None,
                Line::Deep => {
                    said += u32::from(section.is_some());
                    // Si sigue un párrafo, puede abrir un comentario; si es código, no.
                    if lists.prose {
                        visible(raw, &mut commented);
                    }
                    if commented {
                        return None;
                    }
                    continue;
                }
                Line::Text(kept) => depth = kept,
            }
            block = code.starts_with("<!--") && !code.contains("-->") && lists.place(indent).0 == 0;
        }
        let line = visible(raw, &mut commented);
        if commented && !block {
            return None;
        }
        let line = line.as_str();
        let text = line.trim();
        if let Some((level, title)) = heading(line) {
            match section {
                None if title.to_lowercase().starts_with("limitaciones") => section = Some(level),
                // Un título dentro de un punto no acaba el apartado.
                Some(own) if level <= own && lists.open.is_empty() => break,
                _ => {}
            }
            continue;
        }
        // Ni la firma de quien abre el PR, ni un separador, ni un punto vacío son limitaciones.
        if section.is_none()
            || text.starts_with('🤖')
            || text.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '))
        {
            continue;
        }
        said += 1;
        match list_item(line) {
            Some(item) => {
                let (own, _) = *first_item.get_or_insert((depth, says_none(item)));
                top += u32::from(depth <= own);
            }
            None => {
                first_prose.get_or_insert(says_none(text));
            }
        }
    }
    if commented || fence.is_some() {
        return None;
    }
    let (none, count) = match first_item {
        Some((_, none)) => (none && top == 1, top),
        None => (first_prose?, 1),
    };
    match (none, said) {
        (false, _) => Some(count),
        (true, 1) => Some(0),
        (true, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_forge::{
        Account, CheckCounts, CiStatus, OmittedCase as ForgeOmittedCase, ResourceState,
        TestArtifact as ForgeTestArtifact, TestArtifactState as ForgeArtifactState,
        TestReport as ForgeTestReport, TestRunState as ForgeRunState,
    };

    const HEAD: &str = "abcdef0123456789";
    const OLD: &str = "1111111111111111";

    fn pr() -> PullRequest {
        PullRequest {
            number: 7,
            title: "Saludo".into(),
            body: None,
            state: ResourceState::Open,
            author: Some(Account {
                login: "autor".into(),
            }),
            url: String::new(),
            head: "bot/saludo".into(),
            head_sha: HEAD.into(),
            base: "main".into(),
            draft: false,
            merged: false,
            mergeability: Mergeability::Mergeable,
            ci_status: Some(CiStatus::Success),
            checks: None,
            skipped_names: None,
            skipped_names_truncated: None,
            test_report: None,
            updated_at: None,
            behind: None,
        }
    }

    fn rev(id: u64, who: &str, action: ReviewAction, commit: Option<&str>) -> Review {
        Review {
            id,
            action,
            author: Some(Account { login: who.into() }),
            body: None,
            url: String::new(),
            commit_id: commit.map(Into::into),
        }
    }

    #[test]
    fn jobs_keep_counts_and_sanitize_forge_skip_names() {
        let mut pr = pr();
        pr.checks = Some(CheckCounts {
            total: 5,
            success: 5,
            ..CheckCounts::default()
        });
        pr.skipped_names = Some(vec![
            "Docs\ncheck".into(),
            "Docs\u{061c}check".into(),
            "\u{200b}\u{200c}\u{200d}\u{2060}\u{feff}".into(),
            "x".repeat(100),
        ]);
        pr.skipped_names_truncated = Some(false);
        let summary = jobs(&pr).unwrap();
        assert_eq!((summary.total, summary.success), (5, 5));
        assert_eq!(
            summary.skipped_names,
            Some(vec![
                "Docscheck".into(),
                "sin nombre".into(),
                format!("{}…", "x".repeat(80))
            ])
        );
        assert_eq!(summary.skipped_names_truncated, Some(false));

        pr.skipped_names = Some(vec![]);
        pr.skipped_names_truncated = Some(false);
        assert_eq!(jobs(&pr).unwrap().skipped_names, Some(vec![]));
        pr.skipped_names = None;
        pr.skipped_names_truncated = None;
        assert_eq!(jobs(&pr).unwrap().skipped_names, None);
    }

    #[test]
    fn structured_test_report_is_sha_scoped_and_strips_sensitive_artifact_data() {
        let mut current = pr();
        current.test_report = Some(ForgeTestReport {
            head_sha: HEAD.into(),
            attempt: 2,
            state: ForgeRunState::Passed,
            passed: 9,
            failed: 0,
            omitted: 6,
            unknown: None,
            unreported_jobs: vec!["núcleo".into()],
            omitted_cases: (1..=6)
                .map(|n| ForgeOmittedCase {
                    name: format!("navegador {n}"),
                    reason: "falta navegador Chromium".into(),
                })
                .collect(),
            artifacts: vec![
                ForgeTestArtifact {
                    name: "captura.png".into(),
                    provenance: "CI escritorio".into(),
                    state: ForgeArtifactState::Available,
                },
                ForgeTestArtifact {
                    name: "registro.txt".into(),
                    provenance: "CI núcleo".into(),
                    state: ForgeArtifactState::Expired,
                },
                ForgeTestArtifact {
                    name: "captura privada.png".into(),
                    provenance: "CI escritorio".into(),
                    state: ForgeArtifactState::Forbidden,
                },
            ],
        });
        let report = test_report(&current).unwrap();
        assert_eq!(report.passed, 9);
        assert_eq!(report.omitted_cases.len(), 6);
        assert_eq!(report.unreported_jobs, vec!["núcleo".to_owned()]);
        assert_eq!(report.artifacts[0].provenance, "CI escritorio");
        assert_eq!(report.artifacts[1].state, TestArtifactState::Expired);
        assert_eq!(report.artifacts[2].state, TestArtifactState::Forbidden);

        current.head_sha = OLD.into();
        assert!(test_report(&current).is_none());

        current.head_sha = HEAD.into();
        let mut unsafe_report = current.test_report.take().unwrap();
        unsafe_report.artifacts[0].name = "https%3A%2F%2Ffake.invalid%2Fsigned%3Fv%3D1".into();
        unsafe_report.artifacts[0].provenance = "CI&#x2f;host".into();
        unsafe_report.omitted_cases[0].reason = "..%2F..%2Fprivate".into();
        current.test_report = Some(unsafe_report);
        let sanitized = test_report(&current).unwrap();
        assert_eq!(sanitized.artifacts[0].name, OMITTED_METADATA);
        assert_eq!(sanitized.artifacts[0].provenance, OMITTED_METADATA);
        assert_eq!(sanitized.omitted_cases[0].reason, OMITTED_METADATA);
        let value = serde_json::to_value(&sanitized).unwrap();
        assert!(value["artifacts"][0].get("id").is_none());
    }

    #[test]
    fn test_metadata_whitelists_normal_names_and_omits_opaque_values() {
        let mut current = pr();
        current.test_report = Some(ForgeTestReport {
            head_sha: HEAD.into(),
            attempt: 1,
            state: ForgeRunState::Passed,
            passed: 1,
            failed: 0,
            omitted: 0,
            unknown: None,
            unreported_jobs: vec![
                "navegador Chromium 123".into(),
                "aB3dE5fG7hJ9kL2mN4pQ6rS8tU1vW3x".into(),
                "/home/persona/x".into(),
                "~/x".into(),
            ],
            omitted_cases: Vec::new(),
            artifacts: vec![
                ForgeTestArtifact {
                    name: "navegador Chromium 123".into(),
                    provenance: "CI escritorio".into(),
                    state: ForgeArtifactState::Available,
                },
                ForgeTestArtifact {
                    name: "aB3dE5fG7hJ9kL2mN4pQ6rS8tU1vW3x".into(),
                    provenance: "run-8K2fQ9mV7xN4pR1tY6wC3zA5bD0eL2hJ".into(),
                    state: ForgeArtifactState::Available,
                },
            ],
        });

        let report = test_report(&current).unwrap();
        assert_eq!(report.unreported_jobs[0], "navegador Chromium 123");
        assert_eq!(report.unreported_jobs[1], OMITTED_METADATA);
        assert_eq!(report.unreported_jobs[2], OMITTED_METADATA);
        assert_eq!(report.unreported_jobs[3], OMITTED_METADATA);
        assert_eq!(report.artifacts[0].name, "navegador Chromium 123");
        assert_eq!(report.artifacts[0].provenance, "CI escritorio");
        assert_eq!(report.artifacts[1].name, OMITTED_METADATA);
        assert_eq!(report.artifacts[1].provenance, OMITTED_METADATA);
    }

    fn shown(reviews: &[Review], downgraded: bool) -> (String, MergeReviewAction, Option<bool>) {
        let r = review(&pr(), reviews, downgraded).unwrap();
        (r.author.unwrap(), r.action, r.current)
    }

    #[test]
    fn the_review_shown_is_the_one_that_matters() {
        use MergeReviewAction as Shown;
        use ReviewAction::*;
        assert_eq!(review(&pr(), &[], false), None);
        // Una revisión antigua no es de esta versión, aunque aprobara.
        let old = rev(1, "ana", Approve, Some(OLD));
        assert_eq!(
            shown(std::slice::from_ref(&old), false),
            ("ana".into(), Shown::Approve, Some(false))
        );
        // La de esta versión gana, aunque solo comente.
        let comment = rev(2, "lupa", Comment, Some(HEAD));
        assert_eq!(
            shown(&[old.clone(), comment.clone()], false),
            ("lupa".into(), Shown::Comment, Some(true))
        );
        // Los cambios pedidos vigentes ganan a una aprobación posterior de otra persona.
        let asks = rev(3, "eva", RequestChanges, Some(HEAD));
        let approves = rev(4, "ana", Approve, Some(HEAD));
        assert_eq!(
            shown(&[comment, asks, approves.clone()], false),
            ("eva".into(), Shown::RequestChanges, Some(true))
        );
        // Sin commit no se sabe qué versión revisó.
        assert_eq!(
            shown(&[rev(5, "ana", Approve, None)], false),
            ("ana".into(), Shown::Approve, None)
        );
        // Una respuesta del autor no tapa la última revisión de verdad.
        let reply = rev(9, "autor", Comment, Some(HEAD));
        assert_eq!(
            shown(&[old, reply.clone()], false),
            ("ana".into(), Shown::Approve, Some(false))
        );
        // Cambios pedidos que se publicaron como comentario por ser la cuenta del autor.
        assert_eq!(
            shown(&[approves, reply], true),
            ("autor".into(), Shown::RequestChanges, Some(true))
        );
    }

    #[test]
    fn conflicts_are_known_only_if_the_forge_says_so() {
        for (mergeability, known) in [
            (Mergeability::Mergeable, true),
            (Mergeability::Behind, true),
            (Mergeability::Unknown, false),
            (Mergeability::Blocked, false),
            (Mergeability::Draft, false),
        ] {
            let pr = PullRequest {
                mergeability,
                ..pr()
            };
            assert_eq!(conflicts_known(false, &pr), known, "{mergeability:?}");
            assert!(conflicts_known(true, &pr));
        }
    }

    #[test]
    fn review_text_is_plain_and_short() {
        let login = format!("a\n\u{202e}<b>{}", "x".repeat(200));
        let r = rev(1, &login, ReviewAction::Comment, Some("no es un sha"));
        let r = review(&pr(), &[r], false).unwrap();
        let author = r.author.unwrap();
        assert!(author.starts_with("a<b>x"), "{author}");
        assert_eq!(author.chars().count(), MAX_LOGIN + 1);
        assert_eq!((r.head_sha, r.current), (None, Some(false)));
        let blank = rev(1, " \n", ReviewAction::Comment, None);
        assert_eq!(review(&pr(), &[blank], false).unwrap().author, None);
    }

    #[test]
    fn counts_declared_limitations() {
        for (body, want) in [
            ("", None),
            ("Sin apartado.", None),
            ("## Limitaciones\n", None),
            ("## Limitaciones\n\n## Pruebas\n\n- cargo test", None),
            (
                "## Limitaciones\n\n<!-- por rellenar -->\n\n🤖 Generado",
                None,
            ),
            (
                "## Qué cambia\n- x\n\n## Limitaciones\n- Una\n- Dos\n\n## Más\n- z",
                Some(2),
            ),
            (
                "**Limitaciones:**\n\nNo se probó en Windows.\nNi en macOS.",
                Some(1),
            ),
            ("**Limitaciones**:\n- Una\n\n**Pruebas**\n- z", Some(1)),
            (
                "### Limitaciones conocidas\r\n\r\n1. Una\r\n2) Dos\r\n",
                Some(2),
            ),
            (
                "## Limitaciones\n- **Capturas**: faltan\n  - detalle\n- Otra",
                Some(2),
            ),
            // Un título más profundo sigue dentro; el código no cuenta ni corta.
            (
                "## Limitaciones\n- Una\n### Aparte\n- Dos\n```sh\n# no\n- no\n```\n- Tres",
                Some(3),
            ),
            ("```md\n## Limitaciones\n- no\n```\n", None),
            ("## Limitaciones\n\nNinguna.\n\n🤖 Generado", Some(0)),
            ("## Limitaciones\n- Sin limitaciones", Some(0)),
            // Comentarios HTML en medio de una línea, de varias líneas y en código en línea.
            (
                "## Limitaciones\n- Una <!-- a --> y <!-- b -->\n- Dos\n\n<!-- abre\n- no\n-->\n- Tres",
                Some(3),
            ),
            // Si se abre en un punto o en un párrafo, el punto siguiente lo puede cortar.
            (
                "## Limitaciones\n- Ninguna\n  <!-- abre\n- No probado en macOS\n  -->",
                None,
            ),
            ("## Limitaciones\n- Una <!-- abre\n- Dos\n-->", None),
            ("## Limitaciones\n- <!-- por rellenar -->\n\n---\n", None),
            (
                "## Limitaciones\n- Quita los `<!--` sueltos\n- Otra",
                Some(2),
            ),
            ("## Limitaciones\n- Una\n<!-- sin cerrar\n- Dos", None),
            ("## Limitaciones\nNinguna.\n```\n- Una", None),
            // `~~~` dentro de un bloque de ``` no lo cierra.
            (
                "## Limitaciones\n- Una\n```\n~~~\n- no\n```\n- Dos",
                Some(2),
            ),
            // Cuatro acentos graves no se cierran con tres; sí con cuatro o más.
            (
                "## Limitaciones\n- Una\n````md\n```\n- no\n```\n- no\n````\n- Dos",
                Some(2),
            ),
            ("## Limitaciones\n- Una\n```\n- no\n`````  \n- Dos", Some(2)),
            // Con texto detrás no cierra.
            (
                "## Limitaciones\n- Una\n```\n- no\n```sh\n- no\n```\n- Dos",
                Some(2),
            ),
            // Virgulillas: las mismas reglas, y su texto sí puede llevar acentos graves.
            (
                "## Limitaciones\n- Una\n~~~~ `md`\n```\n~~~\n- no\n~~~~ x\n- no\n~~~~\n- Dos",
                Some(2),
            ),
            // Sin cerrar: solo hay una valla más corta, de otro carácter o con texto detrás.
            ("## Limitaciones\n- Una\n````\n- no\n```\n- Dos", None),
            ("## Limitaciones\n- Una\n~~~\n- no\n```\n- Dos", None),
            ("## Limitaciones\n- Una\n```\n- no\n``` fin\n- Dos", None),
            // Bloque sangrado dentro de un punto, también anidado o con tabulador.
            (
                "## Limitaciones\n- Una\n  ```\n  - no\n\n  ```\n- Dos",
                Some(2),
            ),
            (
                "## Limitaciones\n- Una\n  - detalle\n    ```\n    - no\n    ```\n- Dos",
                Some(2),
            ),
            (
                "## Limitaciones\n- Una\n\t```\n    - no\n\t```\n- Dos",
                Some(2),
            ),
            // En la raíz, cada valla lleva de cero a tres espacios, sin depender de la otra.
            (
                "## Limitaciones\n- Una\n\n ```\nejemplo\n```\n- Dos",
                Some(2),
            ),
            (
                "## Limitaciones\n- Una\n\nAsí:\n\n   ```\n   - no\n ```\n- Dos",
                Some(2),
            ),
            ("## Limitaciones\n- Una\n```\n- no\n   ```\n- Dos", Some(2)),
            // Con cuatro o un tabulador es código sangrado: ni valla, ni título, ni punto.
            ("## Limitaciones\nEsta:\n\n\t```\n\n- Una\n- Dos", Some(2)),
            (
                "## Limitaciones\nEsta:\n\n    ```\n    # no\n    - no\n    <!--\n\n- Una",
                Some(1),
            ),
            // En un punto se cuenta desde su texto, también si la de apertura va más adentro.
            (
                "## Limitaciones\n- Una\n   ```\n  - no\n  ```\n- Dos",
                Some(2),
            ),
            (
                "## Limitaciones\n10. Una\n\n    ```\n    # no\n    ```\n11. Dos",
                Some(2),
            ),
            (
                "## Limitaciones\n- - Una\n      ```\n      # no\n      ```\n- Dos",
                Some(2),
            ),
            // Un párrafo que pierde la sangría sigue en su punto, y el bloque también.
            (
                "## Limitaciones\n- Ninguna\nque sepamos\n  ```\n- No probado en macOS\n  ```",
                None,
            ),
            // Si el punto acaba con el bloque abierto, el de fuera no se pierde ni da cero.
            (
                "## Limitaciones\n- Ninguna\n\n    ```\n\n- No probado en macOS\n\n    ```",
                None,
            ),
            (
                "## Limitaciones\n- Ninguna\n  ```\n- No probado en macOS\n  ```",
                None,
            ),
            (
                "## Limitaciones\n- Ninguna\n- ```\n  x\n  ```\n- No probado en macOS\n  ```\n  ```",
                None,
            ),
            // Una valla con cuatro espacios no cierra un bloque sin sangría; con tres, sí.
            (
                "## Limitaciones\n- Una\n```\n    ```\n- no\n   ```\n- Dos",
                Some(2),
            ),
            ("## Limitaciones\n- Una\n```\n- no\n    ```\n- Dos", None),
            // Dentro de un punto, igual, desde su margen.
            (
                "## Limitaciones\n- Una\n  ```\n      ```\n  - no\n    ```\n- Dos",
                Some(2),
            ),
            // Nunca menos de las que hay. En la raíz, cuatro espacios o un tabulador no abren
            // un bloque que esconda lo que sigue.
            (
                "## Limitaciones\nEsta:\n\n    ```\n- Una\n\nOtra:\n\n    ```\n- Dos",
                Some(2),
            ),
            (
                "## Limitaciones\nNinguna.\n\n\t```\n- No probado en macOS\n\n\t```",
                None,
            ),
            // Un punto hermano con otra sangría o con tabulador detrás de la marca.
            (
                "## Limitaciones\n- Ninguna\n - No probado en macOS",
                Some(2),
            ),
            ("## Limitaciones\n- Una\n-\tDos", Some(2)),
            // Un título o un bloque dentro de un punto no acaban el apartado.
            ("## Limitaciones\n- Una\n  # Nota\n- Dos", Some(2)),
            (
                "## Limitaciones\n- Ninguna\n  - ```sh\n    # x\n    ```\n- No probado",
                None,
            ),
            // «Ninguna» y algo más: no se sabe.
            ("## Limitaciones\nNinguna.\n\nNo probado en macOS.", None),
            ("## Limitaciones\n- Ninguna\n  - No probado en macOS", None),
            // Código en línea con tres acentos graves: no abre un bloque.
            ("## Limitaciones\n```x``` no va.\n\n## Más\n- z", Some(1)),
        ] {
            assert_eq!(limitations(body), want, "{body:?}");
        }
        let long = format!("## Limitaciones\n{}", "- una\n".repeat(MAX_BODY / 6));
        assert_eq!(limitations(&long), None);
    }
}
