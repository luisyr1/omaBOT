use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{ForgeError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    GitHub,
    Gitea,
    GitLab,
}

/// Referencia de repositorio serializada como `propietario/nombre`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepoRef {
    owner: String,
    name: String,
}

impl RepoRef {
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Result<Self> {
        fn valid(segment: &str) -> bool {
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        }

        let owner = owner.into();
        let name = name.into();
        // GitLab admite namespaces anidados: `grupo/subgrupo/proyecto`. Guardamos el
        // namespace completo en owner; GitHub y Gitea siguen usando un solo segmento.
        if !owner.split('/').all(valid) || !valid(&name) {
            return Err(ForgeError::InvalidRepo);
        }
        Ok(Self { owner, name })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for RepoRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl FromStr for RepoRef {
    type Err = ForgeError;

    fn from_str(value: &str) -> Result<Self> {
        let (owner, name) = value.split_once('/').ok_or(ForgeError::InvalidRepo)?;
        Self::new(owner, name)
    }
}

impl TryFrom<String> for RepoRef {
    type Error = ForgeError;

    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}

impl From<RepoRef> for String {
    fn from(repo: RepoRef) -> Self {
        repo.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub login: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceState {
    #[serde(alias = "opened")]
    Open,
    #[serde(alias = "merged", alias = "locked")]
    Closed,
}

impl ResourceState {
    pub(crate) fn query(state: Option<Self>) -> &'static str {
        match state {
            Some(Self::Open) => "open",
            Some(Self::Closed) => "closed",
            None => "all",
        }
    }
}

/// Filtro de [`crate::Forge::list_issues`]. Las etiquetas se combinan con «y»: la issue tiene
/// que tenerlas todas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueFilter {
    #[serde(default)]
    pub state: Option<ResourceState>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignee: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    /// Marca temporal del proveedor para detectar ediciones concurrentes, si está disponible.
    pub revision: Option<String>,
    /// Versión de contenido de Gitea para PATCH con bloqueo optimista.
    pub content_version: Option<i64>,
    pub title: String,
    pub body: Option<String>,
    pub state: ResourceState,
    pub author: Option<Account>,
    pub assignees: Vec<Account>,
    pub labels: Vec<String>,
    pub url: String,
}

impl Issue {
    /// Cuentas asignadas, por nombre.
    pub fn assignees_logins(&self) -> Vec<String> {
        self.assignees.iter().map(|a| a.login.clone()).collect()
    }

    /// ¿Tiene esta etiqueta? (sin distinguir mayúsculas).
    pub fn has_label(&self, name: &str) -> bool {
        self.labels.iter().any(|l| l.eq_ignore_ascii_case(name))
    }
}

/// Comentario de conversación de una issue, no de una revisión de PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    pub id: u64,
    pub author: Option<Account>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPullRequest {
    pub head: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    /// Última modificación que informa la forja, en RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub body: Option<String>,
    pub state: ResourceState,
    pub author: Option<Account>,
    pub url: String,
    pub head: String,
    pub head_sha: String,
    pub base: String,
    pub draft: bool,
    pub merged: bool,
    pub mergeability: Mergeability,
    /// Se calcula al consultar el detalle del PR.
    pub ci_status: Option<CiStatus>,
    /// Trabajos de CI de la cabecera, de las mismas respuestas que `ci_status`. `None` si la
    /// forja no los detalla todos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckCounts>,
    /// Nombres de los trabajos omitidos. Ausente si la forja no permite conocerlos todos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_names: Option<Vec<String>>,
    /// Si los nombres fueron truncados por superar el límite de transporte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_names_truncated: Option<bool>,
    /// Informe estructurado de pruebas aportado por la forja, si existe. Va asociado a una
    /// cabecera concreta y no se usa para decidir si el PR puede fusionarse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_report: Option<TestReport>,
    /// ¿Va por detrás de su base? Solo si la forja lo dice en el propio PR (Gitea y Forgejo,
    /// con `merge_base`); en GitHub, [`crate::Forge::commits_behind`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<bool>,
}

/// Informe estructurado de una ejecución de pruebas de CI. Los artefactos solo llevan un
/// identificador opaco, nunca una URL firmada ni una ruta local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestReport {
    pub head_sha: String,
    pub attempt: u32,
    pub state: TestRunState,
    pub passed: u32,
    pub failed: u32,
    pub omitted: u32,
    /// Ausente cuando el informe no permite contar las pruebas desconocidas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<u32>,
    /// Controles verdes cuyo detalle de pruebas no se publicó.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreported_jobs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omitted_cases: Vec<OmittedCase>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<TestArtifact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestRunState {
    Pending,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmittedCase {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestArtifact {
    pub name: String,
    pub provenance: String,
    pub state: TestArtifactState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestArtifactState {
    Available,
    Expired,
    Forbidden,
}

/// Trabajos de CI de un commit por estado. Los omitidos no cuentan; los de estado desconocido,
/// solo en el total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckCounts {
    pub total: u32,
    pub success: u32,
    pub pending: u32,
    pub failure: u32,
}

impl CheckCounts {
    pub(crate) fn add(&mut self, state: CheckState) {
        match state {
            CheckState::Skipped => return,
            CheckState::Success => self.success += 1,
            CheckState::Pending => self.pending += 1,
            CheckState::Failure => self.failure += 1,
            CheckState::Unknown => {}
        }
        self.total += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mergeability {
    Unknown,
    Mergeable,
    Conflicting,
    Blocked,
    Behind,
    Draft,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiStatus {
    NoChecks,
    Pending,
    Success,
    Failure,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub id: u64,
    pub action: ReviewAction,
    pub author: Option<Account>,
    pub body: Option<String>,
    pub url: String,
    /// Commit revisado, si la forja lo dice (GitHub y Gitea lo dan). Sirve para no tomar
    /// por vigente una petición de cambios sobre una cabecera anterior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<String>,
}

/// Comentario en línea de una revisión nueva: sobre la línea `line` (desde 1) del fichero
/// `path` en el lado nuevo del diff (la cabecera del PR).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReviewComment {
    pub path: String,
    pub line: u64,
    pub body: String,
}

/// Revisión que se publica de una vez ([`crate::Forge::submit_review`]): veredicto, texto
/// general, comentarios en línea y, si se sabe, el commit revisado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReview {
    pub action: ReviewAction,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<NewReviewComment>,
    /// Commit revisado (la cabecera del PR). Sin él, la forja toma su cabecera actual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<String>,
}

impl NewReview {
    /// Texto general con los comentarios en línea escritos debajo como `fichero:línea`, para
    /// las forjas que no los admiten.
    pub fn body_with_comments(&self) -> String {
        if self.comments.is_empty() {
            return self.body.clone();
        }
        let mut out = self.body.trim_end().to_owned();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        for c in &self.comments {
            out.push_str(&format!("- `{}:{}`: {}\n", c.path, c.line, c.body.trim()));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOutcome {
    Merged,
    Queued,
}

/// Estado de un check suelto (un estado de commit o un check run).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Pending,
    Success,
    Failure,
    /// Omitido o neutral: no cuenta ni a favor ni en contra.
    Skipped,
    Unknown,
}

/// Un check de un commit: un estado de commit (`context`) o, en GitHub, un check run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    /// Página del check en la forja, si la da (absoluta).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Job de Actions del que se puede leer el log ([`crate::Forge::check_log_tail`]): en
    /// GitHub, el id del check run de GitHub Actions; en Gitea y Forgejo, el id del job que va
    /// en la URL del estado (`…/actions/runs/<run>/jobs/<job>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<u64>,
}

/// Evidencia de un contexto en la cabecera consultada, sin deduplicar ni
/// mezclar resultados antiguos. El sello es RFC 3339, si la forja lo ofrece.
#[derive(Debug, Clone)]
pub struct CiEvidence {
    pub name: String,
    pub state: CheckState,
    pub started_at: Option<String>,
    /// Número de ejecución e ID del job, si el estado enlaza a Gitea Actions.
    pub gitea_job: Option<(u64, u64)>,
}

/// Comentario en línea de una revisión de PR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<u64>,
    pub path: String,
    /// Línea del fichero, si la forja la da (y el comentario no se ha quedado obsoleto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub body: String,
    pub author: Option<Account>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_id: Option<String>,
    #[serde(default)]
    pub url: String,
    /// Respuesta a otro comentario (GitHub).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<u64>,
    /// Marcado como resuelto (Gitea y Forgejo lo dicen; la API REST de GitHub, no).
    #[serde(default)]
    pub resolved: bool,
    /// El código comentado ya ha cambiado (GitHub lo dice; Gitea y Forgejo, no).
    #[serde(default)]
    pub outdated: bool,
}

/// Final de un log de CI: como mucho las últimas `lines` líneas no vacías, sin códigos de
/// color ANSI ni la marca de tiempo con la que Actions empieza cada línea.
pub fn log_tail(log: &str, lines: usize) -> String {
    let cleaned: Vec<String> = log
        .lines()
        .map(|l| strip_timestamp(&strip_ansi(l)).trim_end().to_owned())
        .filter(|l| !l.trim().is_empty())
        .collect();
    let start = cleaned.len().saturating_sub(lines);
    cleaned[start..].join("\n")
}

/// Quita las secuencias de escape ANSI (`ESC [ … letra`) y los demás caracteres de control
/// salvo el tabulador.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_control() && c != '\t' {
            continue;
        }
        out.push(c);
    }
    out
}

/// Quita una marca de tiempo RFC 3339 inicial (`2026-01-01T00:00:00.1234567Z `).
fn strip_timestamp(line: &str) -> &str {
    let b = line.as_bytes();
    let looks = b.len() > 20
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':';
    if !looks {
        return line;
    }
    match line.find(' ') {
        Some(i) if line[..i].ends_with('Z') || line[..i].contains('+') => &line[i + 1..],
        _ => line,
    }
}
