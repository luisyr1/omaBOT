//! Operaciones de forja para omaBOT. La autorización del merge corresponde al daemon.

mod adapter;
mod cache;
mod domain;
mod http;

use async_trait::async_trait;

pub use adapter::{GitHub, GitLab, Gitea};
pub use cache::{CacheStats, cache_stats};
pub use domain::{
    Account, Check, CheckCounts, CheckState, CiEvidence, CiStatus, ForgeKind, Issue, IssueComment,
    IssueFilter, MergeMethod, MergeOutcome, Mergeability, NewPullRequest, NewReview,
    NewReviewComment, OmittedCase, PullRequest, RepoRef, ResourceState, Review, ReviewAction,
    ReviewComment, TestArtifact, TestArtifactState, TestReport, TestRunState, log_tail,
};

pub type Result<T> = std::result::Result<T, ForgeError>;

/// Identidad de ambas ramas para recuperar una creación de resultado incierto.
pub struct PullCandidate {
    pub head_repo: Option<RepoRef>,
    pub base_repo: Option<RepoRef>,
    pub pr: PullRequest,
}

#[derive(Debug)]
pub enum DraftChange {
    Applied(Box<PullRequest>),
    Stale,
    Rejected,
}

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error(
        "repositorio, rama o recurso no encontrado; comprueba el propietario, el nombre y la rama, y que el token tenga acceso"
    )]
    NotFound,
    #[error("la forja no reconoce el token (401): puede estar mal copiado, caducado o revocado")]
    Unauthorized,
    #[error("límite de peticiones de la forja alcanzado (espera en segundos: {retry_after:?})")]
    RateLimited { retry_after: Option<u64> },
    #[error("conflicto en la forja; actualiza los datos y vuelve a intentarlo")]
    Conflict(String),
    #[error("la forja respondió con HTTP {status}: {message}")]
    Api { status: u16, message: String },
    #[error("no se pudo conectar con la forja; comprueba la URL, la red y vuelve a intentarlo")]
    Transport(#[source] reqwest::Error),
    #[error("la URL base debe ser HTTP(S) y no incluir credenciales, consulta ni fragmento")]
    InvalidBaseUrl,
    #[error("credencial de forja inválida")]
    InvalidToken,
    #[error("la referencia de repositorio debe tener el formato propietario/nombre")]
    InvalidRepo,
    #[error("el merge requiere el SHA de la revisión aprobada")]
    MissingHeadSha,
    #[error("etiquetas que no existen en el repositorio: {}", .0.join(", "))]
    UnknownLabels(Vec<String>),
}

#[async_trait]
pub trait Forge: Send + Sync {
    fn kind(&self) -> ForgeKind;
    async fn whoami(&self) -> Result<Account>;
    /// Comprueba que el token puede leer el repositorio. Sirve para probar la conexión con
    /// tokens que no tienen permiso para leer el usuario (`read:user` en Gitea).
    async fn check_repo_access(&self, repo: &RepoRef) -> Result<()> {
        self.get_issue(repo, 1)
            .await
            .map(|_| ())
            .or_else(|e| match e {
                ForgeError::NotFound => Ok(()),
                other => Err(other),
            })
    }
    async fn create_issue(&self, repo: &RepoRef, title: &str, body: &str) -> Result<Issue>;
    async fn get_issue(&self, repo: &RepoRef, number: u64) -> Result<Issue>;
    /// Edita solo los campos indicados de una issue. Etiquetas se gestionan por separado y
    /// esta operación no debe alterar asignaciones, hito ni otros metadatos.
    async fn update_issue(
        &self,
        _repo: &RepoRef,
        _number: u64,
        _body: Option<&str>,
    ) -> Result<Issue> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no admite editar issues".into(),
        })
    }
    /// Edita el cuerpo solo si la versión de contenido sigue siendo la esperada. Las forjas
    /// que no implementan bloqueo optimista deben fallar cerradas.
    async fn update_issue_body_if_version(
        &self,
        _repo: &RepoRef,
        _number: u64,
        _body: &str,
        _content_version: i64,
    ) -> Result<Issue> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no admite editar issues con bloqueo optimista".into(),
        })
    }
    /// Issues (sin PR) que cumplen el filtro, recorriendo todas las páginas.
    async fn list_issues(&self, repo: &RepoRef, filter: &IssueFilter) -> Result<Vec<Issue>>;
    /// Comentarios de conversación, recorriendo todas las páginas.
    async fn list_issue_comments(&self, repo: &RepoRef, number: u64) -> Result<Vec<IssueComment>>;
    async fn comment_issue(&self, repo: &RepoRef, number: u64, body: &str) -> Result<()>;
    async fn close_issue(&self, repo: &RepoRef, number: u64) -> Result<Issue>;
    /// Añade etiquetas (por nombre) a una issue o PR. Devuelve todas las que tiene después.
    /// En Gitea y Forgejo las etiquetas tienen que existir (en el repositorio o en su
    /// organización): los nombres se resuelven a ids y, si falta alguno,
    /// [`ForgeError::UnknownLabels`].
    async fn add_labels(
        &self,
        repo: &RepoRef,
        number: u64,
        labels: &[String],
    ) -> Result<Vec<String>>;
    /// Quita una etiqueta (por nombre) de una issue o PR. Si no la tiene, no hace nada.
    /// En Gitea y Forgejo se resuelve el nombre a su id.
    async fn remove_label(&self, repo: &RepoRef, number: u64, label: &str) -> Result<()>;
    /// Asigna la issue a estas cuentas, además de las que ya tenga. Devuelve la issue.
    async fn assign_issue(&self, repo: &RepoRef, number: u64, logins: &[String]) -> Result<Issue>;
    /// Quita estas cuentas de la asignación de la issue. Devuelve la issue.
    async fn unassign_issue(&self, repo: &RepoRef, number: u64, logins: &[String])
    -> Result<Issue>;
    async fn create_pull_request(
        &self,
        repo: &RepoRef,
        request: &NewPullRequest,
    ) -> Result<PullRequest>;
    /// Edita solo título y cuerpo, sin pasar de borrador a listo.
    async fn update_pull_request(
        &self,
        _repo: &RepoRef,
        _number: u64,
        _title: Option<&str>,
        _body: Option<&str>,
        _draft: bool,
    ) -> Result<PullRequest> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no admite editar PR".into(),
        })
    }

    /// Consulta la posibilidad de fusión y el estado de CI del commit de cabecera.
    async fn get_pull_request(&self, repo: &RepoRef, number: u64) -> Result<PullRequest>;
    /// Parche unificado publicado en la forja. El PR puede cambiar durante la lectura.
    async fn pull_request_diff(&self, _repo: &RepoRef, _number: u64) -> Result<String> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no ofrece el diff del PR".into(),
        })
    }
    async fn list_pull_requests(
        &self,
        repo: &RepoRef,
        state: Option<ResourceState>,
    ) -> Result<Vec<PullRequest>>;
    async fn open_pull_candidates(&self, _repo: &RepoRef) -> Result<Vec<PullCandidate>> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no acredita el origen de los PR".into(),
        })
    }
    /// Pasa un PR de borrador a listo para revisión y lo devuelve. Si ya estaba listo, no
    /// cambia nada. En GitHub, con la mutación GraphQL `markPullRequestReadyForReview` (la API
    /// REST no lo permite); en Gitea y Forgejo, quitando el prefijo `WIP:` o `[WIP]` del
    /// título.
    async fn mark_pull_request_ready(&self, repo: &RepoRef, number: u64) -> Result<PullRequest>;

    /// Cambia el borrador solo si la última lectura coincide con el estado acreditado.
    /// Si cambió la última lectura, devuelve `Stale` sin escribir. Un rechazo
    /// explícito es `Rejected`; un resultado incierto es un error.
    async fn change_managed_draft(
        &self,
        _repo: &RepoRef,
        _pr: &PullRequest,
    ) -> Result<DraftChange> {
        Ok(DraftChange::Rejected)
    }
    async fn comment_pull_request(&self, repo: &RepoRef, number: u64, body: &str) -> Result<()>;
    /// Revisiones enviadas de un PR, de la más antigua a la más nueva. Se omiten las
    /// pendientes, las descartadas y las peticiones de revisión.
    async fn list_reviews(&self, repo: &RepoRef, number: u64) -> Result<Vec<Review>>;
    async fn review_pull_request(
        &self,
        repo: &RepoRef,
        number: u64,
        action: ReviewAction,
        body: &str,
    ) -> Result<Review>;

    /// Publica una revisión entera de una vez: veredicto, texto y comentarios en línea. Por
    /// defecto (una forja sin comentarios en línea), los comentarios van escritos en el texto
    /// como `fichero:línea` ([`NewReview::body_with_comments`]). Quién puede aprobar lo decide
    /// el daemon: los bots nunca llaman a esto con [`ReviewAction::Approve`].
    async fn submit_review(
        &self,
        repo: &RepoRef,
        number: u64,
        review: &NewReview,
    ) -> Result<Review> {
        self.review_pull_request(repo, number, review.action, &review.body_with_comments())
            .await
    }

    /// Cuentas con acceso directo al repositorio (colaboradores), recorriendo todas las páginas.
    /// Sirve para saber de qué autores fiarse (#71). En Gitea y Forgejo no incluye al
    /// propietario del repositorio. Las forjas que no lo dan responden con un error.
    async fn list_collaborators(&self, _repo: &RepoRef) -> Result<Vec<Account>> {
        Err(ForgeError::Api {
            status: 501,
            message: "esta forja no da la lista de colaboradores".into(),
        })
    }

    /// Cuántos commits de la rama `base` le faltan a `head_sha`. En GitHub, una petición
    /// (`compare`). `None`, sin pedir nada, si la forja no lo da barato: en Gitea y Forgejo
    /// la comparación devuelve todos los commits (ver [`PullRequest::behind`]).
    async fn commits_behind(
        &self,
        _repo: &RepoRef,
        _base: &str,
        _head_sha: &str,
    ) -> Result<Option<u32>> {
        Ok(None)
    }

    /// Checks del commit `sha`, uno por nombre: los estados de commit y, en GitHub, también
    /// los check runs. Una forja que no los distingue devuelve la lista vacía.
    async fn list_checks(&self, _repo: &RepoRef, _sha: &str) -> Result<Vec<Check>> {
        Ok(Vec::new())
    }

    /// Resultados completos de la cabecera o `None` si la forja no los acredita.
    async fn ci_evidence(&self, _repo: &RepoRef, _sha: &str) -> Result<Option<Vec<CiEvidence>>> {
        Ok(None)
    }

    /// Nombres de los controles obligatorios publicados para la rama base, si son visibles.
    async fn required_ci_checks(
        &self,
        _repo: &RepoRef,
        _base: &str,
    ) -> Result<Option<Vec<String>>> {
        Ok(None)
    }

    /// CI del commit que la rama apunta a ahora, si la forja permite consultarla.
    async fn branch_ci_status(&self, _repo: &RepoRef, _branch: &str) -> Result<Option<CiStatus>> {
        Ok(None)
    }

    /// Si el proveedor identifica explícitamente un plazo vencido, cancelación
    /// o fallo al iniciar el job. Un `false` no atribuye el fallo a la rama.
    async fn check_runner_failed(&self, _repo: &RepoRef, _check: &Check) -> Result<bool> {
        Ok(false)
    }

    /// Final del log de un check (como mucho `lines` líneas, ver [`log_tail`]), si la forja
    /// lo da: GitHub Actions y Gitea/Forgejo Actions con la API de logs de jobs. `None` si el
    /// check no tiene job, la forja no lo permite o el log ya no existe.
    async fn check_log_tail(
        &self,
        _repo: &RepoRef,
        _check: &Check,
        _lines: usize,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Comentarios en línea de las revisiones de un PR, del más antiguo al más nuevo.
    async fn list_review_comments(
        &self,
        _repo: &RepoRef,
        _number: u64,
    ) -> Result<Vec<ReviewComment>> {
        Ok(Vec::new())
    }

    /// Solo se llama tras una aprobación humana explícita para este PR y este SHA.
    ///
    /// El daemon debe comprobar esa aprobación antes de invocar el método.
    /// Queda prohibida su invocación directa desde cualquier herramienta de bot.
    async fn merge_pull_request(
        &self,
        repo: &RepoRef,
        number: u64,
        expected_head_sha: &str,
        method: MergeMethod,
    ) -> Result<MergeOutcome>;
}

#[cfg(test)]
mod tests;
