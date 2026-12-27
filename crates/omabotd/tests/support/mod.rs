//! Piezas comunes de los tests de extremo a extremo (`dev_loop`, `plan_issues`): una forja
//! falsa en memoria, un cliente del socket del daemon y utilidades de git y directorios.

#![allow(dead_code)]

#[path = "../tmpdir/mod.rs"]
pub mod tmpdir;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use omabot_forge::{
    Account, Check, CheckCounts, CheckState, CiEvidence, CiStatus, DraftChange, Forge, ForgeError,
    ForgeKind, Issue, IssueComment, IssueFilter, MergeMethod, MergeOutcome, Mergeability,
    NewPullRequest, NewReview, PullRequest, RepoRef, ResourceState, Review, ReviewAction,
    ReviewComment,
};
use omabot_proto::{
    Bot, BotSpec, ClientMessage, Event, PROTOCOL_VERSION, PluginConfig, PluginKind, Reply, Request,
    ServerMessage, to_line,
};
use omabotd::{Config, ForgeFactory, ToolSessions};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

pub const TIMEOUT: Duration = Duration::from_secs(20);
pub const MCP_BIN: &str = env!("CARGO_BIN_EXE_omabotd");

// ───────────────────────────── Forja falsa ─────────────────────────────

#[derive(Default)]
pub struct ForgeState {
    pub issues: HashMap<u64, Issue>,
    /// Una lectura de la issue avisa al test y espera hasta que este permita responder.
    pub pause_issue: HashMap<u64, Arc<tokio::sync::Barrier>>,
    pub comments: Vec<(u64, String)>,
    pub issue_comment_reads: Vec<(RepoRef, u64, &'static str)>,
    pub prs: Vec<(RepoRef, NewPullRequest)>,
    pub merges: usize,
    /// Merges hechos: PR y SHA de cabecera que se mandó.
    pub merged: Vec<(u64, String)>,
    /// Issues creadas con `create_issue`, en orden.
    pub created: Vec<u64>,
    /// `whoami` responde 403, como un token de Gitea sin `read:user`.
    pub whoami_forbidden: bool,
    /// PR por número: los abiertos con `create_pull_request` y los que ponga el test.
    pub pulls: HashMap<u64, PullRequest>,
    /// Parches publicados que se pueden leer sin un worktree de omaBOT.
    pub diffs: HashMap<u64, String>,
    /// Revisiones enviadas de cada PR.
    pub reviews: HashMap<u64, Vec<Review>>,
    /// PR pasados de borrador a listos (`mark_pull_request_ready`), en orden.
    pub readied: Vec<u64>,
    /// Checks de cada commit (por SHA).
    pub checks: HashMap<String, Vec<Check>>,
    pub ci_evidence: HashMap<String, Vec<CiEvidence>>,
    pub ci_evidence_fails: bool,
    pub required_ci: Option<Vec<String>>,
    /// Cabeceras de las que se han leído los checks.
    pub check_reads: Vec<String>,
    /// Cambia el PR en la próxima lectura de log, entre los checks y la confirmación.
    pub head_change_on_log: Option<(u64, String, CiStatus)>,
    /// Log de cada job de CI (por id).
    pub logs: HashMap<u64, String>,
    /// Comentarios en línea de las revisiones de cada PR.
    pub review_comments: HashMap<u64, Vec<ReviewComment>>,
    /// Logs pedidos (`check_log_tail`), por id de job.
    pub log_reads: Vec<u64>,
    /// Revisiones publicadas con `submit_review` o `review_pull_request`: (PR, cuenta que la
    /// publica, revisión pedida). Cada una queda además en `reviews` y sus comentarios en
    /// `review_comments`, como en una forja de verdad.
    pub submitted: Vec<(u64, String, NewReview)>,
    /// Colaboradores del repositorio (#71); vacío: solo [`TRUSTED_LOGIN`].
    pub collaborators: Vec<String>,
    /// Commits por detrás de la base (`commits_behind`); `None`: la forja no lo da.
    pub commits_behind: Option<u32>,
    /// `commits_behind` falla.
    pub compare_fails: bool,
    /// Comparaciones pedidas.
    pub compares: usize,
    /// CI de la rama base (`branch_ci_status`); `None`: la forja no la da.
    pub branch_ci: Option<CiStatus>,
    /// Remoto bare del que se lee la cabecera de los PR, como en una forja de verdad. Sin él,
    /// la pone el test con [`ForgeState::set_head`].
    pub remote: Option<PathBuf>,
    /// Lecturas de los comentarios en línea: una por sincronización de un PR abierto.
    pub review_comment_reads: usize,
}

/// Autor de las issues de la forja falsa ([`issue`]) y colaborador por defecto.
pub const TRUSTED_LOGIN: &str = "persona";

/// Token de la segunda cuenta de la forja falsa (la del revisor).
pub const REVIEWER_TOKEN: &str = "token-falso-revisor";
/// Cuenta de cada token de la forja falsa.
pub fn login_of(token: &str) -> &'static str {
    if token == REVIEWER_TOKEN {
        "revi-bot"
    } else {
        "omabot-bot"
    }
}

impl ForgeState {
    /// Un PR abierto sobre `head` (como lo ve la forja tras abrirlo).
    pub fn open_pr(&mut self, number: u64, head: &str) {
        self.pulls.insert(
            number,
            PullRequest {
                number,
                title: format!("PR {number}"),
                body: None,
                state: ResourceState::Open,
                // Lo abre alguien del equipo, como el PR de cualquier tarea.
                author: Some(Account {
                    login: TRUSTED_LOGIN.into(),
                }),
                url: format!("https://forja.example/equipo/proyecto/pulls/{number}"),
                head: head.into(),
                head_sha: String::new(),
                base: "main".into(),
                draft: false,
                merged: false,
                mergeability: Mergeability::Unknown,
                ci_status: Some(CiStatus::NoChecks),
                checks: None,
                skipped_names: None,
                skipped_names_truncated: None,
                test_report: None,
                updated_at: None,
                behind: None,
            },
        );
    }

    /// La cabecera del PR `number` pasa a `sha`, con la CI combinada `ci`.
    pub fn set_head(&mut self, number: u64, sha: &str, ci: CiStatus) {
        let pr = self.pulls.get_mut(&number).expect("PR de la forja falsa");
        pr.head_sha = sha.into();
        pr.ci_status = Some(ci);
        if ci == CiStatus::Success {
            pr.checks = Some(CheckCounts {
                total: 1,
                success: 1,
                ..Default::default()
            });
            self.ci_evidence.insert(
                sha.into(),
                vec![CiEvidence {
                    name: "Rust".into(),
                    state: CheckState::Success,
                    started_at: None,
                    gitea_job: None,
                }],
            );
        }
    }

    /// Con `remote`, un push a la rama del PR cambia su cabecera y deja su CI pendiente.
    fn follow_remote(&mut self, number: u64) {
        let (Some(remote), Some(pr)) = (&self.remote, self.pulls.get(&number)) else {
            return;
        };
        let sha = git(remote, &["rev-parse", &format!("refs/heads/{}", pr.head)]);
        if pr.head_sha != sha {
            self.set_head(number, &sha, CiStatus::Pending);
            self.pulls.get_mut(&number).unwrap().checks = None;
        }
    }

    /// Una persona fusiona (`merged`) o cierra sin fusionar el PR `number`.
    pub fn close_pr(&mut self, number: u64, merged: bool) {
        let pr = self.pulls.get_mut(&number).expect("PR de la forja falsa");
        pr.state = ResourceState::Closed;
        pr.merged = merged;
    }
}

#[derive(Clone, Default)]
pub struct FakeForges(pub Arc<Mutex<ForgeState>>);

/// La forja falsa con la cuenta de un token (`login_of`).
pub struct FakeForge(pub Arc<Mutex<ForgeState>>, pub &'static str);

impl ForgeFactory for FakeForges {
    fn build(
        &self,
        _: PluginKind,
        _: &PluginConfig,
        token: &str,
    ) -> omabot_forge::Result<Box<dyn Forge>> {
        assert!(
            token == "token-falso" || token == REVIEWER_TOKEN,
            "token inesperado"
        );
        Ok(Box::new(FakeForge(self.0.clone(), login_of(token))))
    }
}

pub fn issue(number: u64, labels: &[&str], body: &str, state: ResourceState) -> Issue {
    Issue {
        number,
        revision: None,
        content_version: None,
        title: format!("Issue {number}"),
        body: Some(body.into()),
        state,
        author: Some(Account {
            login: TRUSTED_LOGIN.into(),
        }),
        assignees: vec![],
        labels: labels.iter().map(|l| l.to_string()).collect(),
        url: format!("https://forja.example/equipo/proyecto/issues/{number}"),
    }
}

#[async_trait]
impl Forge for FakeForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitea
    }
    async fn whoami(&self) -> omabot_forge::Result<Account> {
        if self.0.lock().unwrap().whoami_forbidden {
            return Err(ForgeError::Api {
                status: 403,
                message: "token does not have at least one of required scope(s)".into(),
            });
        }
        Ok(Account {
            login: self.1.into(),
        })
    }
    async fn create_issue(
        &self,
        _: &RepoRef,
        title: &str,
        body: &str,
    ) -> omabot_forge::Result<Issue> {
        let mut s = self.0.lock().unwrap();
        let number = s.issues.keys().max().copied().unwrap_or(0) + 1;
        let mut created = issue(number, &[], body, ResourceState::Open);
        created.title = title.into();
        s.created.push(number);
        s.issues.insert(number, created.clone());
        Ok(created)
    }
    async fn list_collaborators(&self, _: &RepoRef) -> omabot_forge::Result<Vec<Account>> {
        let s = self.0.lock().unwrap();
        let list = if s.collaborators.is_empty() {
            vec![TRUSTED_LOGIN.to_owned()]
        } else {
            s.collaborators.clone()
        };
        Ok(list.into_iter().map(|login| Account { login }).collect())
    }
    async fn get_issue(&self, _: &RepoRef, number: u64) -> omabot_forge::Result<Issue> {
        let pause = self.0.lock().unwrap().pause_issue.remove(&number);
        if let Some(pause) = pause {
            pause.wait().await;
            pause.wait().await;
        }
        self.0
            .lock()
            .unwrap()
            .issues
            .get(&number)
            .cloned()
            .ok_or(ForgeError::NotFound)
    }
    async fn list_issue_comments(
        &self,
        repo: &RepoRef,
        number: u64,
    ) -> omabot_forge::Result<Vec<IssueComment>> {
        let mut state = self.0.lock().unwrap();
        state
            .issue_comment_reads
            .push((repo.clone(), number, self.1));
        Ok(state
            .comments
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| *n == number)
            .map(|(i, (_, body))| IssueComment {
                id: i as u64 + 1,
                author: None,
                body: body.clone(),
            })
            .collect())
    }
    async fn list_issues(
        &self,
        _: &RepoRef,
        filter: &IssueFilter,
    ) -> omabot_forge::Result<Vec<Issue>> {
        let mut list: Vec<Issue> = self
            .0
            .lock()
            .unwrap()
            .issues
            .values()
            .filter(|i| filter.state.is_none_or(|s| s == i.state))
            .filter(|i| filter.labels.iter().all(|l| i.has_label(l)))
            .cloned()
            .collect();
        list.sort_by_key(|i| std::cmp::Reverse(i.number));
        Ok(list)
    }
    async fn comment_issue(&self, _: &RepoRef, n: u64, body: &str) -> omabot_forge::Result<()> {
        self.0.lock().unwrap().comments.push((n, body.into()));
        Ok(())
    }
    async fn close_issue(&self, _: &RepoRef, _: u64) -> omabot_forge::Result<Issue> {
        Err(ForgeError::NotFound)
    }
    async fn add_labels(
        &self,
        _: &RepoRef,
        n: u64,
        labels: &[String],
    ) -> omabot_forge::Result<Vec<String>> {
        let mut s = self.0.lock().unwrap();
        let issue = s.issues.get_mut(&n).ok_or(ForgeError::NotFound)?;
        issue.labels.extend(labels.iter().cloned());
        Ok(issue.labels.clone())
    }
    async fn remove_label(&self, _: &RepoRef, n: u64, label: &str) -> omabot_forge::Result<()> {
        if let Some(i) = self.0.lock().unwrap().issues.get_mut(&n) {
            i.labels.retain(|l| l != label);
        }
        Ok(())
    }
    async fn assign_issue(
        &self,
        _: &RepoRef,
        n: u64,
        logins: &[String],
    ) -> omabot_forge::Result<Issue> {
        let mut s = self.0.lock().unwrap();
        let issue = s.issues.get_mut(&n).ok_or(ForgeError::NotFound)?;
        issue
            .assignees
            .extend(logins.iter().map(|l| Account { login: l.clone() }));
        Ok(issue.clone())
    }
    async fn unassign_issue(
        &self,
        _: &RepoRef,
        n: u64,
        _: &[String],
    ) -> omabot_forge::Result<Issue> {
        self.get_issue(&"a/b".parse().unwrap(), n).await
    }
    async fn create_pull_request(
        &self,
        repo: &RepoRef,
        request: &NewPullRequest,
    ) -> omabot_forge::Result<PullRequest> {
        let mut s = self.0.lock().unwrap();
        s.prs.push((repo.clone(), request.clone()));
        let number = 100 + s.prs.len() as u64;
        s.open_pr(number, &request.head);
        s.follow_remote(number);
        let pr = s.pulls.get_mut(&number).ok_or(ForgeError::NotFound)?;
        pr.draft = request.draft;
        pr.title = request.title.clone();
        pr.body = Some(request.body.clone());
        pr.base = request.base.clone();
        pr.author = Some(Account {
            login: self.1.into(),
        });
        Ok(pr.clone())
    }
    async fn update_pull_request(
        &self,
        _: &RepoRef,
        n: u64,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
    ) -> omabot_forge::Result<PullRequest> {
        let mut s = self.0.lock().unwrap();
        let pr = s.pulls.get_mut(&n).ok_or(ForgeError::NotFound)?;
        assert_eq!(pr.draft, draft);
        if let Some(title) = title {
            pr.title = title.into();
        }
        if let Some(body) = body {
            pr.body = Some(body.into());
        }
        Ok(pr.clone())
    }
    async fn get_pull_request(&self, _: &RepoRef, n: u64) -> omabot_forge::Result<PullRequest> {
        let mut s = self.0.lock().unwrap();
        s.follow_remote(n);
        s.pulls.get(&n).cloned().ok_or(ForgeError::NotFound)
    }
    async fn pull_request_diff(&self, _: &RepoRef, n: u64) -> omabot_forge::Result<String> {
        self.0
            .lock()
            .unwrap()
            .diffs
            .get(&n)
            .cloned()
            .ok_or(ForgeError::NotFound)
    }
    async fn branch_ci_status(
        &self,
        _: &RepoRef,
        _: &str,
    ) -> omabot_forge::Result<Option<CiStatus>> {
        Ok(self.0.lock().unwrap().branch_ci)
    }
    async fn change_managed_draft(
        &self,
        repo: &RepoRef,
        observed: &PullRequest,
    ) -> omabot_forge::Result<DraftChange> {
        let n = observed.number;
        let current = self.get_pull_request(repo, n).await?;
        if current.head_sha != observed.head_sha || current.draft != observed.draft {
            return Ok(DraftChange::Stale);
        }
        let changed = if current.draft {
            self.mark_pull_request_ready(repo, n).await?
        } else {
            let mut s = self.0.lock().unwrap();
            let pr = s.pulls.get_mut(&n).ok_or(ForgeError::NotFound)?;
            pr.draft = true;
            pr.clone()
        };
        Ok(DraftChange::Applied(Box::new(changed)))
    }
    async fn ci_evidence(
        &self,
        _: &RepoRef,
        sha: &str,
    ) -> omabot_forge::Result<Option<Vec<CiEvidence>>> {
        let state = self.0.lock().unwrap();
        if state.ci_evidence_fails {
            return Err(ForgeError::Api {
                status: 503,
                message: "CI no disponible".into(),
            });
        }
        Ok(state.ci_evidence.get(sha).cloned())
    }
    async fn required_ci_checks(
        &self,
        _: &RepoRef,
        base: &str,
    ) -> omabot_forge::Result<Option<Vec<String>>> {
        assert_eq!(base, "main");
        Ok(self.0.lock().unwrap().required_ci.clone())
    }
    async fn list_pull_requests(
        &self,
        _: &RepoRef,
        _: Option<ResourceState>,
    ) -> omabot_forge::Result<Vec<PullRequest>> {
        Ok(vec![])
    }
    async fn mark_pull_request_ready(
        &self,
        _: &RepoRef,
        n: u64,
    ) -> omabot_forge::Result<PullRequest> {
        let mut s = self.0.lock().unwrap();
        s.readied.push(n);
        let pr = s.pulls.get_mut(&n).ok_or(ForgeError::NotFound)?;
        pr.draft = false;
        Ok(pr.clone())
    }
    async fn comment_pull_request(&self, _: &RepoRef, _: u64, _: &str) -> omabot_forge::Result<()> {
        Ok(())
    }
    async fn list_reviews(&self, _: &RepoRef, n: u64) -> omabot_forge::Result<Vec<Review>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .reviews
            .get(&n)
            .cloned()
            .unwrap_or_default())
    }
    async fn review_pull_request(
        &self,
        repo: &RepoRef,
        n: u64,
        action: ReviewAction,
        body: &str,
    ) -> omabot_forge::Result<Review> {
        let review = NewReview {
            action,
            body: body.into(),
            comments: vec![],
            commit_id: None,
        };
        self.submit_review(repo, n, &review).await
    }
    async fn submit_review(
        &self,
        _: &RepoRef,
        n: u64,
        review: &NewReview,
    ) -> omabot_forge::Result<Review> {
        let mut s = self.0.lock().unwrap();
        if !s.pulls.contains_key(&n) {
            return Err(ForgeError::NotFound);
        }
        let id = 500 + s.submitted.len() as u64;
        s.submitted.push((n, self.1.into(), review.clone()));
        let author = Some(Account {
            login: self.1.into(),
        });
        let commit_id = review
            .commit_id
            .clone()
            .or_else(|| s.pulls.get(&n).map(|p| p.head_sha.clone()));
        let published = Review {
            id,
            action: review.action,
            author: author.clone(),
            body: Some(review.body.clone()),
            url: format!("https://forja.example/equipo/proyecto/pulls/{n}#review-{id}"),
            commit_id: commit_id.clone(),
        };
        s.reviews.entry(n).or_default().push(published.clone());
        for (i, c) in review.comments.iter().enumerate() {
            s.review_comments.entry(n).or_default().push(ReviewComment {
                id: id * 100 + i as u64,
                review_id: Some(id),
                path: c.path.clone(),
                line: Some(c.line),
                body: c.body.clone(),
                author: author.clone(),
                commit_id: commit_id.clone(),
                url: String::new(),
                in_reply_to: None,
                resolved: false,
                outdated: false,
            });
        }
        Ok(published)
    }
    async fn commits_behind(
        &self,
        _: &RepoRef,
        _: &str,
        _: &str,
    ) -> omabot_forge::Result<Option<u32>> {
        let mut s = self.0.lock().unwrap();
        s.compares += 1;
        if s.compare_fails {
            return Err(ForgeError::RateLimited { retry_after: None });
        }
        Ok(s.commits_behind)
    }
    async fn list_checks(&self, _: &RepoRef, sha: &str) -> omabot_forge::Result<Vec<Check>> {
        let mut s = self.0.lock().unwrap();
        s.check_reads.push(sha.to_owned());
        Ok(s.checks.get(sha).cloned().unwrap_or_default())
    }
    async fn check_log_tail(
        &self,
        _: &RepoRef,
        check: &Check,
        lines: usize,
    ) -> omabot_forge::Result<Option<String>> {
        let Some(job) = check.job_id else {
            return Ok(None);
        };
        let mut s = self.0.lock().unwrap();
        s.log_reads.push(job);
        if let Some((pr, head, ci)) = s.head_change_on_log.take() {
            s.set_head(pr, &head, ci);
        }
        Ok(s.logs.get(&job).map(|l| omabot_forge::log_tail(l, lines)))
    }
    async fn list_review_comments(
        &self,
        _: &RepoRef,
        n: u64,
    ) -> omabot_forge::Result<Vec<ReviewComment>> {
        let mut s = self.0.lock().unwrap();
        s.review_comment_reads += 1;
        Ok(s.review_comments.get(&n).cloned().unwrap_or_default())
    }
    async fn merge_pull_request(
        &self,
        _: &RepoRef,
        n: u64,
        sha: &str,
        _: MergeMethod,
    ) -> omabot_forge::Result<MergeOutcome> {
        let mut s = self.0.lock().unwrap();
        s.merges += 1;
        // Como la forja de verdad: se niega si la cabecera ya no es la que se manda.
        if let Some(pr) = s.pulls.get_mut(&n) {
            if pr.head_sha != sha {
                return Err(ForgeError::Conflict("la cabecera ha cambiado".into()));
            }
            pr.merged = true;
            pr.state = ResourceState::Closed;
        }
        s.merged.push((n, sha.to_owned()));
        Ok(MergeOutcome::Merged)
    }
}

// ───────────────────────────── Daemon ─────────────────────────────

/// Daemon en el propio proceso con la forja falsa, motor falso y secretos en memoria.
pub struct TestDaemon {
    pub cfg: Config,
    pub tools: ToolSessions,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
}

impl TestDaemon {
    pub fn start(dir: &Path, forges: &FakeForges, tweak: impl FnOnce(&mut Config)) -> Self {
        Self::start_with_binder(dir, forges, tweak, omabotd::Daemon::bind)
    }

    pub fn start_with_binder(
        dir: &Path,
        forges: &FakeForges,
        tweak: impl FnOnce(&mut Config),
        bind: impl Fn(Config) -> anyhow::Result<omabotd::Daemon>,
    ) -> Self {
        let mut cfg = Config::from_env().expect("config");
        cfg.keep_awake = omabotd::KeepAwakeConfig::off();
        cfg.skill_dirs = Vec::new();
        // Sin parte diario automático (#356): saldría en el canal del principal a mitad de
        // otras pruebas si el reloj pasa de su hora. `run_brief` funciona igual.
        cfg.brief.off = true;
        cfg.socket_path = dir.join("run").join("omabotd.sock");
        cfg.data_dir = dir.join("data");
        cfg.default_engine = "fake".into();
        cfg.fake_delay = Duration::ZERO;
        // La carga del equipo de CI no debe decidir cuándo arrancan los guiones dobles.
        cfg.checks.min_mem_mb = Some(0);
        cfg.checks.pressure = Some(false);
        cfg.secrets = omabotd::SecretsBackend::Memory;
        // Como antes del plazo de gracia (#25): al parar, los turnos se cancelan enseguida.
        cfg.shutdown_grace = Duration::ZERO;
        tweak(&mut cfg);
        // Al reiniciar el daemon en el mismo test, el cerrojo del anterior puede seguir tomado
        // un instante: todos los daemons de los tests viven en este proceso, y un hijo que otro
        // test acaba de lanzar (una orden, git, el binario MCP) hereda el descriptor del
        // cerrojo entre su `fork` y su `exec` (`O_CLOEXEC` solo actúa en el `exec`). Se espera
        // a que se suelte; con un daemon de verdad, el anterior es otro proceso que ya salió.
        let mut tries = 0;
        let daemon = loop {
            match bind(cfg.clone()) {
                Ok(d) => break d,
                Err(e)
                    if tries < 100 && format!("{e:#}").contains("ya hay un omabotd en marcha") =>
                {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("bind: {e:#}"),
            }
        };
        daemon.set_forge_factory(Arc::new(forges.clone()));
        let tools = daemon.tool_sessions();
        tools.set_program(PathBuf::from(MCP_BIN));
        let (stop, rx) = tokio::sync::oneshot::channel::<()>();
        // Retiene el directorio de la prueba hasta soltarse, también si el test falla (#455).
        let server = tmpdir::spawn_serve(
            &cfg.data_dir,
            daemon.serve(async {
                let _ = rx.await;
            }),
        );
        Self {
            cfg,
            tools,
            stop: Some(stop),
            server: Some(server),
        }
    }

    pub async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.server.take().unwrap().await.unwrap().unwrap();
    }
}

/// Guarda un complemento Gitea con el token falso y devuelve su capacidad `plugin:<id>`.
pub async fn save_plugin(c: &mut Client, name: &str, login: Option<&str>) -> String {
    save_plugin_with(c, name, login, "token-falso").await
}

/// Como [`save_plugin`], con otro token (p. ej. [`REVIEWER_TOKEN`], la cuenta del revisor).
pub async fn save_plugin_with(
    c: &mut Client,
    name: &str,
    login: Option<&str>,
    token: &str,
) -> String {
    let Reply::Plugin { plugin } = c
        .request(Request::SavePlugin {
            id: None,
            kind: PluginKind::Gitea,
            display_name: name.into(),
            enabled: true,
            config: PluginConfig {
                base_url: Some("https://forja.example".into()),
                default_repo: Some("equipo/proyecto".into()),
                login: login.map(Into::into),
            },
            token: Some(omabot_proto::SecretString::new(token)),
            clear_token: false,
        })
        .await
    else {
        panic!("save_plugin")
    };
    omabot_proto::plugin_capability(&plugin.id)
}

/// Da al bot principal la coordinación y las capacidades `extra`.
pub async fn make_coordinator(c: &mut Client, extra: &[&str]) -> Bot {
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    let front = bots.into_iter().find(|b| b.is_front).unwrap();
    let mut capabilities = vec![omabot_proto::CAP_COORDINATION.to_owned()];
    capabilities.extend(extra.iter().map(|c| c.to_string()));
    let spec = BotSpec {
        is_front: true,
        capabilities,
        ..BotSpec::new(front.name.clone())
    };
    match c.request(Request::UpdateBot { id: front.id, spec }).await {
        Reply::Bot { bot } => bot,
        other => panic!("update_bot: {other:?}"),
    }
}

// ───────────────────────────── Git y cliente ─────────────────────────────

/// Directorio temporal de la prueba (ver `tests/tmpdir`): se borra al soltarlo, pero un
/// [`TestDaemon`] que lo use lo retiene hasta que su tarea se suelta (#455).
pub struct TempDir(pub PathBuf, tmpdir::TempDir);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let t = tmpdir::TempDir::new(&format!("omabot-{tag}-"));
        Self(t.0.clone(), t)
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=persona",
            "-c",
            "user.email=persona@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Repositorio `repo` con un remoto bare `origin` y `main` empujada, dentro de `dir`.
pub fn init_repo(dir: &Path) -> PathBuf {
    let remote = dir.join("remoto.git");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "# Proyecto\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "inicio"]);
    git(
        &repo,
        &["remote", "add", "origin", &remote.to_string_lossy()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    repo
}

pub struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
    next_id: u64,
    pub events: Vec<Event>,
}

impl Client {
    pub async fn connect(cfg: &Config) -> Self {
        Self::connect_as(cfg, Some("test-dev-loop")).await
    }

    /// Como [`Self::connect`], pero presentándose como `client` (o sin `hello` con `None`).
    pub async fn connect_as(cfg: &Config, client: Option<&str>) -> Self {
        let (r, w) = UnixStream::connect(&cfg.socket_path)
            .await
            .unwrap()
            .into_split();
        let mut c = Self {
            lines: BufReader::new(r).lines(),
            writer: w,
            next_id: 0,
            events: Vec::new(),
        };
        let Some(client) = client else {
            return c;
        };
        let r = c
            .request(Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: client.into(),
                client_version: None,
            })
            .await;
        assert!(matches!(r, Reply::Hello { .. }), "{r:?}");
        c
    }

    pub async fn read(&mut self) -> ServerMessage {
        let line = tokio::time::timeout(TIMEOUT, self.lines.next_line())
            .await
            .expect("timeout leyendo del daemon")
            .unwrap()
            .expect("conexión cerrada");
        serde_json::from_str(&line).unwrap()
    }

    pub async fn request(&mut self, req: Request) -> Reply {
        self.next_id += 1;
        let id = self.next_id;
        let line = to_line(&ClientMessage { id, req });
        self.writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            match self.read().await {
                ServerMessage::Reply { id: rid, reply } if rid == id => return reply,
                ServerMessage::Event { event, .. } => self.events.push(event),
                _ => {}
            }
        }
    }

    pub async fn create_bot(&mut self, name: &str, caps: &[&str]) -> Bot {
        let spec = BotSpec {
            capabilities: caps.iter().map(|c| c.to_string()).collect(),
            ..BotSpec::new(name)
        };
        match self.request(Request::CreateBot(spec)).await {
            Reply::Bot { bot } => bot,
            other => panic!("create_bot: {other:?}"),
        }
    }

    /// Manda `text` a #general sin esperar la respuesta; devuelve el id del turno.
    pub async fn send(&mut self, text: &str) -> uuid::Uuid {
        let Reply::MessageAccepted { reply_id, .. } = self
            .request(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "#general".into(),
                text: text.into(),
                attachments: Vec::new(),
                mode: Default::default(),
                effort: None,
            })
            .await
        else {
            panic!("send_message")
        };
        reply_id
    }

    /// Espera (o saca de los ya recibidos) el primer evento que cumpla `pred`.
    pub async fn wait_event(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        loop {
            if let Some(i) = self.events.iter().position(&pred) {
                return self.events.remove(i);
            }
            if let ServerMessage::Event { event, .. } = self.read().await {
                self.events.push(event);
            }
        }
    }

    /// Espera el final del turno `reply_id` y devuelve su texto.
    pub async fn wait_done(&mut self, reply_id: uuid::Uuid) -> String {
        let done = self
            .wait_event(
                |e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == reply_id),
            )
            .await;
        let Event::MessageDone { text, .. } = done else {
            unreachable!()
        };
        text
    }

    /// Manda `text` a #general y devuelve la respuesta completa del Coordinador.
    pub async fn say(&mut self, text: &str) -> String {
        let reply_id = self.send(text).await;
        self.wait_done(reply_id).await
    }

    /// El Coordinador manda `prompt` a `bot` y espera su turno; devuelve lo que contestó.
    pub async fn delegate(&mut self, bot: &str, prompt: String) -> String {
        let args = json!({"bot": bot, "prompt": prompt});
        let text = self.say(&format!("/tool bot_send {args}")).await;
        assert!(text.contains("bot_send → Enviado"), "{text}");
        let turn = uuid_after(&text, "Turno: ");
        let text = self
            .say(&format!(
                r#"/tool bot_await_turn {{"turn_id":"{turn}","timeout_s":8}}"#
            ))
            .await;
        assert!(text.contains("terminado"), "{text}");
        text
    }
}

pub fn uuid_after(text: &str, marker: &str) -> uuid::Uuid {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("sin «{marker}»: {text}"))
        + marker.len();
    text[start..start + 36]
        .parse()
        .unwrap_or_else(|e| panic!("uuid tras «{marker}»: {e}: {text}"))
}
