use std::fmt;

use async_trait::async_trait;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Account, Check, CheckCounts, CheckState, CiEvidence, CiStatus, DraftChange, Forge, ForgeError,
    ForgeKind, Issue, IssueComment, IssueFilter, MergeMethod, MergeOutcome, Mergeability,
    NewPullRequest, NewReview, PullRequest, RepoRef, ResourceState, Result, Review, ReviewAction,
    ReviewComment, TestReport, domain::log_tail, http::Http,
};

/// Lo que se lee, como mucho, del final de un log de CI antes de quedarse con sus líneas.
const LOG_READ_BYTES: usize = 256 * 1024;
/// Tope de nombres omitidos que se transporta por PR.
const MAX_SKIPPED_NAMES: usize = 50;

pub struct GitHub(Http);

impl GitHub {
    /// Usa la API de github.com.
    pub fn new(token: &str) -> Result<Self> {
        Self::with_base_url("https://api.github.com", token)
    }

    /// Recibe la raíz de la API REST, incluido `/api/v3` en GitHub Enterprise Server.
    pub fn with_base_url(base_url: &str, token: &str) -> Result<Self> {
        Http::new(ForgeKind::GitHub, base_url, token).map(Self)
    }
}

impl fmt::Debug for GitHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GitHub").field(&self.0).finish()
    }
}

pub struct Gitea(Http);

impl Gitea {
    /// Acepta la URL de la instancia, con su subruta si la tiene, o la raíz de la API `/api/v1`.
    pub fn new(base_url: &str, token: &str) -> Result<Self> {
        Http::new(ForgeKind::Gitea, base_url, token).map(Self)
    }
}

/// Adaptador REST para GitLab (API v4).
pub struct GitLab(Http);

impl GitLab {
    /// Acepta la URL de la instancia o la raíz de la API `/api/v4`.
    pub fn new(base_url: &str, token: &str) -> Result<Self> {
        Http::new(ForgeKind::GitLab, base_url, token).map(Self)
    }
}

impl fmt::Debug for GitLab {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GitLab").field(&self.0).finish()
    }
}

impl fmt::Debug for Gitea {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Gitea").field(&self.0).finish()
    }
}

trait Backend: Send + Sync {
    fn http(&self) -> &Http;
}

impl Backend for GitHub {
    fn http(&self) -> &Http {
        &self.0
    }
}

impl Backend for Gitea {
    fn http(&self) -> &Http {
        &self.0
    }
}

impl Backend for GitLab {
    fn http(&self) -> &Http {
        &self.0
    }
}

// None significa «no se puede acreditar» y la puerta lo trata como hasta ahora.
pub(super) fn gitea_required_check_names(data: &Value) -> Option<Vec<String>> {
    let mut names = match data["protected"].as_bool()? {
        false => Vec::new(),
        true => match data["enable_status_check"].as_bool()? {
            false => Vec::new(),
            true => {
                let contexts = data["status_check_contexts"].as_array()?;
                if contexts.is_empty() {
                    return None;
                }
                contexts
                    .iter()
                    .map(|context| {
                        let name = context.as_str()?;
                        (!name
                            .chars()
                            .any(|ch| matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '\\')))
                        .then(|| name.to_owned())
                    })
                    .collect::<Option<Vec<_>>>()?
            }
        },
    };
    names.sort();
    names.dedup();
    Some(names)
}

#[async_trait]
impl<T: Backend> Forge for T {
    fn kind(&self) -> ForgeKind {
        self.http().kind
    }

    async fn whoami(&self) -> Result<Account> {
        let http = self.http();
        let data: UserData = http
            .json(http.request(Method::GET, None, &["user"]))
            .await?;
        Ok(data.into())
    }

    async fn check_repo_access(&self, repo: &RepoRef) -> Result<()> {
        let http = self.http();
        http.send(http.request(Method::GET, Some(repo), &[]))
            .await
            .map(|_| ())
    }

    async fn create_issue(&self, repo: &RepoRef, title: &str, body: &str) -> Result<Issue> {
        let http = self.http();
        let body_key = if http.kind == ForgeKind::GitLab {
            "description"
        } else {
            "body"
        };
        let mut payload = json!({ "title": title });
        payload[body_key] = json!(body);
        let data: IssueData = http
            .json(
                http.request(Method::POST, Some(repo), &["issues"])
                    .json(&payload),
            )
            .await?;
        Ok(data.into())
    }

    async fn get_issue(&self, repo: &RepoRef, number: u64) -> Result<Issue> {
        let http = self.http();
        let data: IssueData = http
            .json(http.request(Method::GET, Some(repo), &["issues", &number.to_string()]))
            .await?;
        if data.pull_request.is_some() {
            return Err(ForgeError::NotFound);
        }
        Ok(data.into())
    }

    async fn update_issue(&self, repo: &RepoRef, number: u64, body: Option<&str>) -> Result<Issue> {
        let http = self.http();
        let mut patch = serde_json::Map::new();
        if let Some(body) = body {
            patch.insert("body".into(), Value::String(body.to_owned()));
        }
        let data: IssueData = http
            .json(
                http.request(Method::PATCH, Some(repo), &["issues", &number.to_string()])
                    .json(&Value::Object(patch)),
            )
            .await?;
        if data.pull_request.is_some() {
            return Err(ForgeError::NotFound);
        }
        Ok(data.into())
    }

    async fn update_issue_body_if_version(
        &self,
        repo: &RepoRef,
        number: u64,
        body: &str,
        content_version: i64,
    ) -> Result<Issue> {
        let http = self.http();
        if http.kind != ForgeKind::Gitea {
            return Err(ForgeError::Api {
                status: 501,
                message: "esta forja no admite editar issues con bloqueo optimista".into(),
            });
        }
        let data: IssueData = http
            .json(
                http.request(Method::PATCH, Some(repo), &["issues", &number.to_string()])
                    .json(&json!({"body": body, "content_version": content_version})),
            )
            .await?;
        if data.pull_request.is_some() {
            return Err(ForgeError::NotFound);
        }
        Ok(data.into())
    }

    async fn list_issues(&self, repo: &RepoRef, filter: &IssueFilter) -> Result<Vec<Issue>> {
        let http = self.http();
        let state = match (http.kind, filter.state) {
            (ForgeKind::GitLab, Some(ResourceState::Open)) => "opened",
            (_, state) => ResourceState::query(state),
        };
        let mut query = vec![("state", state)];
        let assignee_key = match http.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => "assignee",
            ForgeKind::Gitea => {
                query.push(("type", "issues"));
                "assigned_by"
            }
        };
        // Las comas y algunos nombres tienen significado especial en el filtro remoto de
        // etiquetas: esas solo se filtran aquí. El filtro local se aplica siempre.
        let remote: Vec<&str> = filter
            .labels
            .iter()
            .map(String::as_str)
            .filter(|label| {
                !label.is_empty()
                    && !label.contains(',')
                    && !label.starts_with('-')
                    && *label != "0"
                    && label.trim() == *label
            })
            .collect();
        let remote = remote.join(",");
        if !remote.is_empty() {
            query.push(("labels", &remote));
        }
        if let Some(assignee) = filter.assignee.as_deref() {
            query.push((assignee_key, assignee));
        }
        let items: Vec<IssueData> = http.pages(Some(repo), &["issues"], &query).await?;
        Ok(items
            .into_iter()
            .filter(|data| data.pull_request.is_none())
            .map(Issue::from)
            .filter(|issue| {
                filter.labels.iter().all(|name| {
                    issue
                        .labels
                        .iter()
                        .any(|label| label.eq_ignore_ascii_case(name))
                }) && filter.assignee.as_ref().is_none_or(|name| {
                    issue
                        .assignees
                        .iter()
                        .any(|account| account.login.eq_ignore_ascii_case(name))
                })
            })
            .collect())
    }

    async fn list_issue_comments(&self, repo: &RepoRef, number: u64) -> Result<Vec<IssueComment>> {
        let comments: Vec<CommentData> = self
            .http()
            .pages(
                Some(repo),
                &["issues", &number.to_string(), "comments"],
                &[],
            )
            .await?;
        Ok(comments
            .into_iter()
            .map(|c| IssueComment {
                id: c.id,
                author: c.user.map(Into::into),
                body: c.body,
            })
            .collect())
    }

    async fn comment_issue(&self, repo: &RepoRef, number: u64, body: &str) -> Result<()> {
        comment(self.http(), repo, number, body).await
    }

    async fn close_issue(&self, repo: &RepoRef, number: u64) -> Result<Issue> {
        let http = self.http();
        let data: IssueData = http
            .json(
                http.request(Method::PATCH, Some(repo), &["issues", &number.to_string()])
                    .json(&json!({ "state": "closed" })),
            )
            .await?;
        Ok(data.into())
    }

    async fn add_labels(
        &self,
        repo: &RepoRef,
        number: u64,
        labels: &[String],
    ) -> Result<Vec<String>> {
        let http = self.http();
        // GitHub acepta nombres. En Gitea y Forgejo se mandan ids: los nombres solo los
        // aceptan las versiones recientes.
        let payload = match http.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => json!({ "labels": labels }),
            ForgeKind::Gitea => {
                let known = gitea_labels(http, repo).await?;
                let mut ids = Vec::new();
                let mut missing = Vec::new();
                for name in labels {
                    match find_label(&known, name) {
                        Some(label) => ids.push(label.id),
                        None => missing.push(name.clone()),
                    }
                }
                if !missing.is_empty() {
                    return Err(ForgeError::UnknownLabels(missing));
                }
                json!({ "labels": ids })
            }
        };
        let data: Vec<LabelData> = http
            .json(
                http.request(
                    Method::POST,
                    Some(repo),
                    &["issues", &number.to_string(), "labels"],
                )
                .json(&payload),
            )
            .await?;
        Ok(data.into_iter().map(|label| label.name).collect())
    }

    async fn remove_label(&self, repo: &RepoRef, number: u64, label: &str) -> Result<()> {
        let http = self.http();
        let number = number.to_string();
        let segment = match http.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => label.to_owned(),
            ForgeKind::Gitea => match find_label(&gitea_labels(http, repo).await?, label) {
                Some(found) => found.id.to_string(),
                // Si no existe en el repositorio, la issue tampoco la tiene.
                None => return Ok(()),
            },
        };
        match http
            .send(http.request(
                Method::DELETE,
                Some(repo),
                &["issues", &number, "labels", &segment],
            ))
            .await
        {
            // La issue no tenía la etiqueta: no hay nada que quitar.
            Ok(_) | Err(ForgeError::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn assign_issue(&self, repo: &RepoRef, number: u64, logins: &[String]) -> Result<Issue> {
        let http = self.http();
        match http.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => {
                let data: IssueData = http
                    .json(
                        http.request(
                            Method::POST,
                            Some(repo),
                            &["issues", &number.to_string(), "assignees"],
                        )
                        .json(&json!({ "assignees": logins })),
                    )
                    .await?;
                Ok(data.into())
            }
            ForgeKind::Gitea => {
                // Gitea sustituye la lista entera: se une a la que ya hay.
                let mut all = self.get_issue(repo, number).await?.assignees_logins();
                for login in logins {
                    if !all.iter().any(|l| l.eq_ignore_ascii_case(login)) {
                        all.push(login.clone());
                    }
                }
                gitea_set_assignees(http, repo, number, &all).await
            }
        }
    }

    async fn unassign_issue(
        &self,
        repo: &RepoRef,
        number: u64,
        logins: &[String],
    ) -> Result<Issue> {
        let http = self.http();
        match http.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => {
                let data: IssueData = http
                    .json(
                        http.request(
                            Method::DELETE,
                            Some(repo),
                            &["issues", &number.to_string(), "assignees"],
                        )
                        .json(&json!({ "assignees": logins })),
                    )
                    .await?;
                Ok(data.into())
            }
            ForgeKind::Gitea => {
                let mut all = self.get_issue(repo, number).await?.assignees_logins();
                all.retain(|l| !logins.iter().any(|x| x.eq_ignore_ascii_case(l)));
                gitea_set_assignees(http, repo, number, &all).await
            }
        }
    }

    async fn create_pull_request(
        &self,
        repo: &RepoRef,
        request: &NewPullRequest,
    ) -> Result<PullRequest> {
        let http = self.http();
        let payload = match http.kind {
            ForgeKind::GitHub => json!(request),
            ForgeKind::GitLab => json!({
                "source_branch": request.head,
                "target_branch": request.base,
                "title": request.title,
                "description": request.body,
                "draft": request.draft
            }),
            ForgeKind::Gitea => {
                let title = if request.draft && !is_wip_title(&request.title) {
                    format!("WIP: {}", request.title)
                } else {
                    request.title.clone()
                };
                json!({
                    "head": request.head,
                    "base": request.base,
                    "title": title,
                    "body": request.body
                })
            }
        };
        let data: PullData = http
            .json(
                http.request(Method::POST, Some(repo), &["pulls"])
                    .json(&payload),
            )
            .await?;
        Ok(data.into_domain(http.kind))
    }

    async fn update_pull_request(
        &self,
        repo: &RepoRef,
        number: u64,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
    ) -> Result<PullRequest> {
        let http = self.http();
        let mut payload = serde_json::Map::new();
        if let Some(title) = title {
            let title = if http.kind == ForgeKind::Gitea {
                // Gitea representa el borrador mediante el título. Solo cambia el texto,
                // incluso si el modelo incluye (o quita) por su cuenta el marcador.
                let mut title = title.to_owned();
                while let Some(next) = strip_wip(&title) {
                    title = next;
                }
                let title = if title.trim().is_empty() {
                    return Err(ForgeError::Api {
                        status: 422,
                        message: "el PR necesita título".into(),
                    });
                } else {
                    title
                };
                if draft {
                    format!("WIP: {title}")
                } else {
                    title
                }
            } else {
                title.to_owned()
            };
            payload.insert("title".into(), json!(title));
        }
        if let Some(body) = body {
            payload.insert(
                if http.kind == ForgeKind::GitLab {
                    "description"
                } else {
                    "body"
                }
                .into(),
                json!(body),
            );
        }
        if http.kind == ForgeKind::GitLab {
            payload.insert("draft".into(), json!(draft));
        }
        let data: PullData = http
            .json(
                http.request(Method::PATCH, Some(repo), &["pulls", &number.to_string()])
                    .json(&payload),
            )
            .await?;
        Ok(data.into_domain(http.kind))
    }

    async fn get_pull_request(&self, repo: &RepoRef, number: u64) -> Result<PullRequest> {
        let http = self.http();
        let data: PullData = http
            .json(http.request(Method::GET, Some(repo), &["pulls", &number.to_string()]))
            .await?;
        let mut pull = data.into_domain(http.kind);
        let (status, checks, skipped_names, skipped_names_truncated) =
            ci_status(http, repo, &pull.head_sha).await?;
        pull.ci_status = Some(status);
        pull.checks = checks;
        pull.skipped_names = skipped_names;
        pull.skipped_names_truncated = skipped_names_truncated;
        Ok(pull)
    }

    async fn pull_request_diff(&self, repo: &RepoRef, number: u64) -> Result<String> {
        let http = self.http();
        let n = number.to_string();
        let get = |path: &[&str]| http.request(Method::GET, Some(repo), path);
        let request = match http.kind {
            ForgeKind::Gitea => get(&["pulls", &format!("{n}.diff")]),
            ForgeKind::GitHub => {
                get(&["pulls", &n]).header(reqwest::header::ACCEPT, "application/vnd.github.diff")
            }
            ForgeKind::GitLab => get(&["pulls", &n, "raw_diffs"]),
        };
        // Nunca se sigue una URL del PR. En GitHub es la misma ruta que el JSON,
        // con otra representación que no debe compartir su caché condicional.
        http.diff(request).await
    }

    async fn commits_behind(
        &self,
        repo: &RepoRef,
        base: &str,
        head_sha: &str,
    ) -> Result<Option<u32>> {
        let http = self.http();
        if http.kind != ForgeKind::GitHub || base.is_empty() || head_sha.is_empty() {
            return Ok(None);
        }
        let range = format!("{base}...{head_sha}");
        let data: CompareData = http
            .json(
                http.request(Method::GET, Some(repo), &["compare", &range])
                    .query(&[("per_page", 1)]),
            )
            .await?;
        Ok(Some(data.behind_by))
    }

    async fn list_pull_requests(
        &self,
        repo: &RepoRef,
        state: Option<ResourceState>,
    ) -> Result<Vec<PullRequest>> {
        let http = self.http();
        let items: Vec<PullData> = http
            .pages(
                Some(repo),
                &["pulls"],
                &[(
                    "state",
                    match (http.kind, state) {
                        (ForgeKind::GitLab, Some(ResourceState::Open)) => "opened",
                        (_, state) => ResourceState::query(state),
                    },
                )],
            )
            .await?;
        Ok(items
            .into_iter()
            .map(|data| data.into_domain(http.kind))
            .collect())
    }

    async fn open_pull_candidates(&self, repo: &RepoRef) -> Result<Vec<crate::PullCandidate>> {
        let http = self.http();
        let items: Vec<PullData> = http
            .pages(
                Some(repo),
                &["pulls"],
                &[(
                    "state",
                    if http.kind == ForgeKind::GitLab {
                        "opened"
                    } else {
                        "open"
                    },
                )],
            )
            .await?;
        Ok(items
            .into_iter()
            .map(|data| data.into_candidate(http.kind))
            .collect())
    }

    async fn mark_pull_request_ready(&self, repo: &RepoRef, number: u64) -> Result<PullRequest> {
        let http = self.http();
        let number = number.to_string();
        let read = || http.request(Method::GET, Some(repo), &["pulls", &number]);
        let data: PullData = http.json(read()).await?;
        let node_id = data.node_id.clone();
        let current = data.into_domain(http.kind);
        if !current.draft || current.merged || current.state != ResourceState::Open {
            return Ok(current);
        }
        Ok(promote_draft(http, repo, &current, node_id)
            .await?
            .unwrap_or(current))
    }

    async fn change_managed_draft(&self, repo: &RepoRef, pr: &PullRequest) -> Result<DraftChange> {
        let http = self.http();
        let n = pr.number.to_string();
        let data: PullData = http
            .json(http.request(Method::GET, Some(repo), &["pulls", &n]))
            .await?;
        let node_id = data.node_id.clone();
        let current = data.into_domain(http.kind);
        if current.draft != pr.draft
            || current.head_sha != pr.head_sha
            || current.title != pr.title
            || current.body != pr.body
            || current.base != pr.base
            || current.state != pr.state
            || current.state != ResourceState::Open
            || current.merged
        {
            return Ok(DraftChange::Stale);
        }
        // Gitea no permite condicionar el PATCH a esta lectura. En ambos
        // sentidos el PATCH contiene solo el título.
        if !current.draft {
            if matches!(http.kind, ForgeKind::Gitea | ForgeKind::GitLab) {
                return self
                    .update_pull_request(repo, current.number, Some(&current.title), None, true)
                    .await
                    .map(|pr| DraftChange::Applied(Box::new(pr)));
            }
            let id = node_id.ok_or(ForgeError::Api {
                status: 200,
                message: "el PR no trae node_id".into(),
            })?;
            let reply: Value = http.json(http.graphql().json(&json!({
                "query": "mutation($id: ID!) { convertPullRequestToDraft(input: {pullRequestId: $id}) { pullRequest { isDraft } } }",
                "variables": { "id": id },
            }))).await?;
            if reply
                .pointer("/data/convertPullRequestToDraft/pullRequest/isDraft")
                .and_then(Value::as_bool)
                != Some(true)
            {
                return Err(ForgeError::Api {
                    status: 200,
                    message: "GraphQL no confirmó el borrador".into(),
                });
            }
            let data: PullData = http
                .json(http.request(Method::GET, Some(repo), &["pulls", &n]))
                .await?;
            return Ok(DraftChange::Applied(Box::new(data.into_domain(http.kind))));
        }
        match promote_draft(http, repo, &current, node_id).await {
            // Solo un rechazo explícito permite afirmar que el PATCH no se aplicó.
            Err(
                ForgeError::Unauthorized
                | ForgeError::NotFound
                | ForgeError::Conflict(_)
                | ForgeError::Api {
                    status: 400 | 403 | 422,
                    ..
                },
            ) if http.kind == ForgeKind::Gitea => Ok(DraftChange::Rejected),
            result => result.map(|pr| {
                pr.map_or(DraftChange::Rejected, |pr| {
                    DraftChange::Applied(Box::new(pr))
                })
            }),
        }
    }

    async fn comment_pull_request(&self, repo: &RepoRef, number: u64, body: &str) -> Result<()> {
        if self.http().kind == ForgeKind::GitLab {
            let http = self.http();
            http.send(
                http.request(
                    Method::POST,
                    Some(repo),
                    &["pulls", &number.to_string(), "comments"],
                )
                .json(&json!({ "body": body })),
            )
            .await?;
            return Ok(());
        }
        comment(self.http(), repo, number, body).await
    }

    async fn list_collaborators(&self, repo: &RepoRef) -> Result<Vec<Account>> {
        let http = self.http();
        let items: Vec<UserData> = http.pages(Some(repo), &["collaborators"], &[]).await?;
        Ok(items.into_iter().map(Account::from).collect())
    }

    async fn list_reviews(&self, repo: &RepoRef, number: u64) -> Result<Vec<Review>> {
        let http = self.http();
        if http.kind == ForgeKind::GitLab {
            let data: Value = http
                .json(http.request(
                    Method::GET,
                    Some(repo),
                    &["pulls", &number.to_string(), "reviews"],
                ))
                .await?;
            return Ok(data["approved_by"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    let user = &entry["user"];
                    Some(Review {
                        id: user["id"].as_u64()?,
                        action: ReviewAction::Approve,
                        author: user["username"].as_str().map(|login| Account {
                            login: login.into(),
                        }),
                        body: None,
                        url: String::new(),
                        commit_id: None,
                    })
                })
                .collect());
        }
        let items: Vec<ReviewData> = http
            .pages(Some(repo), &["pulls", &number.to_string(), "reviews"], &[])
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|data| {
                let action = match data.state.as_deref()? {
                    "APPROVED" => ReviewAction::Approve,
                    // GitHub: CHANGES_REQUESTED; Gitea y Forgejo: REQUEST_CHANGES.
                    "CHANGES_REQUESTED" | "REQUEST_CHANGES" => ReviewAction::RequestChanges,
                    "COMMENTED" | "COMMENT" => ReviewAction::Comment,
                    _ => return None,
                };
                Some(Review {
                    id: data.id,
                    action,
                    author: data.user.map(Into::into),
                    body: data.body.filter(|b| !b.is_empty()),
                    url: data.html_url,
                    commit_id: data.commit_id.filter(|c| !c.is_empty()),
                })
            })
            .collect())
    }

    async fn review_pull_request(
        &self,
        repo: &RepoRef,
        number: u64,
        action: ReviewAction,
        body: &str,
    ) -> Result<Review> {
        if self.http().kind == ForgeKind::GitLab {
            let http = self.http();
            if action == ReviewAction::Approve {
                http.send(http.request(
                    Method::POST,
                    Some(repo),
                    &["pulls", &number.to_string(), "approve"],
                ))
                .await?;
                return Ok(Review {
                    id: number,
                    action,
                    author: None,
                    body: None,
                    url: String::new(),
                    commit_id: None,
                });
            }
        }
        post_review(self.http(), repo, number, action, json!({ "body": body })).await
    }

    async fn submit_review(
        &self,
        repo: &RepoRef,
        number: u64,
        review: &NewReview,
    ) -> Result<Review> {
        let http = self.http();
        let mut payload = json!({ "body": review.body });
        if let Some(sha) = review.commit_id.as_deref().filter(|s| !s.is_empty()) {
            payload["commit_id"] = json!(sha);
        }
        if !review.comments.is_empty() {
            // GitHub: línea del lado nuevo (`RIGHT`). Gitea y Forgejo: `new_position` es la
            // línea del fichero nuevo (y `old_position` 0, la del viejo).
            let comments: Vec<Value> = review
                .comments
                .iter()
                .map(|c| match http.kind {
                    ForgeKind::GitHub => json!({
                        "path": c.path, "line": c.line, "side": "RIGHT", "body": c.body
                    }),
                    ForgeKind::Gitea => json!({
                        "path": c.path, "new_position": c.line, "old_position": 0, "body": c.body
                    }),
                    ForgeKind::GitLab => json!({ "path": c.path, "line": c.line, "body": c.body }),
                })
                .collect();
            payload["comments"] = Value::Array(comments);
        }
        if http.kind == ForgeKind::GitLab {
            payload["body"] = json!(review.body_with_comments());
            if let Some(object) = payload.as_object_mut() {
                object.remove("comments");
            }
        }
        post_review(http, repo, number, review.action, payload).await
    }

    async fn list_checks(&self, repo: &RepoRef, sha: &str) -> Result<Vec<Check>> {
        if sha.is_empty() {
            return Ok(Vec::new());
        }
        let http = self.http();
        if http.kind == ForgeKind::GitLab {
            let statuses: Vec<Value> = http
                .pages(Some(repo), &["commits", sha, "statuses"], &[])
                .await?;
            return Ok(statuses
                .into_iter()
                .map(|status| Check {
                    name: status["name"].as_str().unwrap_or("pipeline").to_owned(),
                    state: status_state(status["status"].as_str().unwrap_or_default()),
                    url: status["target_url"]
                        .as_str()
                        .and_then(|url| http.absolute(url)),
                    job_id: None,
                })
                .collect());
        }
        let data: StatusList = http
            .json(http.request(Method::GET, Some(repo), &["commits", sha, "status"]))
            .await?;
        let mut checks: Vec<Check> = Vec::new();
        for status in data.statuses {
            let url = status
                .target_url
                .filter(|u| !u.is_empty())
                .and_then(|u| http.absolute(&u));
            let job_id = match http.kind {
                ForgeKind::Gitea => url.as_deref().and_then(gitea_job_id),
                ForgeKind::GitHub | ForgeKind::GitLab => None,
            };
            let state = status.state.or(status.status).unwrap_or_default();
            push_check(
                &mut checks,
                Check {
                    name: status.context,
                    state: status_state(&state),
                    url,
                    job_id,
                },
            );
        }
        if http.kind == ForgeKind::GitHub {
            for page in 1_u64.. {
                let (data, more): (CheckRuns, bool) = http
                    .json_page(
                        http.request(Method::GET, Some(repo), &["commits", sha, "check-runs"])
                            .query(&[("page", page), ("per_page", 100)]),
                    )
                    .await?;
                for run in data.check_runs {
                    let actions = run
                        .app
                        .as_ref()
                        .is_some_and(|a| a.slug.as_deref() == Some("github-actions"));
                    push_check(
                        &mut checks,
                        Check {
                            name: run.name.unwrap_or_else(|| "check".into()),
                            state: run_state(&run.status, run.conclusion.as_deref()),
                            url: run.html_url.or(run.details_url).filter(|u| !u.is_empty()),
                            job_id: run.id.filter(|_| actions),
                        },
                    );
                }
                if !more {
                    break;
                }
            }
        }
        Ok(checks)
    }

    async fn branch_ci_status(&self, repo: &RepoRef, branch: &str) -> Result<Option<CiStatus>> {
        let http = self.http();
        let data: Value = http
            .json(http.request(Method::GET, Some(repo), &["branches", branch]))
            .await?;
        // GitHub usa commit.sha y Gitea/Forgejo, commit.id.
        let Some(sha) = data["commit"]["sha"]
            .as_str()
            .or_else(|| data["commit"]["id"].as_str())
            .filter(|sha| !sha.is_empty())
        else {
            return Ok(None);
        };
        let (status, _, _, _) = ci_status(http, repo, sha).await?;
        Ok(Some(status))
    }

    async fn required_ci_checks(&self, repo: &RepoRef, base: &str) -> Result<Option<Vec<String>>> {
        let http = self.http();
        let path: &[&str] = match http.kind {
            ForgeKind::Gitea => &["branches", base],
            ForgeKind::GitHub => &["branches", base, "protection", "required_status_checks"],
            ForgeKind::GitLab => return Ok(None),
        };
        let data: Value = match http.json(http.request(Method::GET, Some(repo), path)).await {
            Ok(data) => data,
            Err(
                ForgeError::NotFound
                | ForgeError::Unauthorized
                | ForgeError::Api { status: 403, .. },
            ) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut names = Vec::new();
        match http.kind {
            ForgeKind::Gitea => return Ok(gitea_required_check_names(&data)),
            ForgeKind::GitHub => {
                if data["contexts"].as_array().is_none() && data["checks"].as_array().is_none() {
                    return Ok(None);
                }
                for context in data["contexts"].as_array().into_iter().flatten() {
                    let Some(name) = context.as_str() else {
                        return Ok(None);
                    };
                    names.push(name.to_owned());
                }
                for check in data["checks"].as_array().into_iter().flatten() {
                    let Some(name) = check["context"].as_str() else {
                        return Ok(None);
                    };
                    names.push(name.to_owned());
                }
            }
            ForgeKind::GitLab => return Ok(None),
        }
        names.sort();
        names.dedup();
        Ok(Some(names))
    }

    async fn ci_evidence(&self, repo: &RepoRef, sha: &str) -> Result<Option<Vec<CiEvidence>>> {
        let http = self.http();
        if http.kind == ForgeKind::GitLab {
            let statuses: Vec<Value> = http
                .pages(Some(repo), &["commits", sha, "statuses"], &[])
                .await?;
            return Ok(Some(
                statuses
                    .into_iter()
                    .map(|status| CiEvidence {
                        name: status["name"].as_str().unwrap_or_default().into(),
                        state: status_state(status["status"].as_str().unwrap_or_default()),
                        started_at: status["created_at"].as_str().map(str::to_owned),
                        gitea_job: None,
                    })
                    .collect(),
            ));
        }
        let statuses: StatusList = http
            .json(http.request(Method::GET, Some(repo), &["commits", sha, "status"]))
            .await?;
        let Some(mut results) = statuses.into_ci_evidence(sha, http.kind) else {
            return Ok(None);
        };
        if http.kind == ForgeKind::GitHub {
            let mut received = 0;
            for page in 1_u64.. {
                let (runs, more): (CheckRuns, bool) = http
                    .json_page(
                        http.request(Method::GET, Some(repo), &["commits", sha, "check-runs"])
                            .query(&[
                                ("page", page.to_string()),
                                ("per_page", "100".into()),
                                ("filter", "latest".into()),
                            ]),
                    )
                    .await?;
                received += runs.check_runs.len() as u64;
                results.extend(runs.check_runs.into_iter().map(check_run_evidence));
                if !more {
                    if runs.total_count.as_u64() != Some(received) {
                        return Ok(None);
                    }
                    break;
                }
            }
        }
        Ok(Some(results))
    }

    async fn check_runner_failed(&self, repo: &RepoRef, check: &Check) -> Result<bool> {
        let Some(job) = check.job_id else {
            return Ok(false);
        };
        let http = self.http();
        let data: JobData = match http
            .json(http.request(
                Method::GET,
                Some(repo),
                &["actions", "jobs", &job.to_string()],
            ))
            .await
        {
            Ok(data) => data,
            Err(ForgeError::NotFound | ForgeError::Api { status: 403, .. }) => return Ok(false),
            Err(e) => return Err(e),
        };
        if http.kind == ForgeKind::Gitea
            && !matches!((check.url.as_deref(), data.html_url.as_deref()),
                (Some(a), Some(b)) if a.trim_end_matches('/') == b.trim_end_matches('/'))
        {
            return Ok(false);
        }
        Ok([data.conclusion, data.status].iter().any(|value| {
            matches!(
                value.as_str(),
                Some("timed_out" | "cancelled" | "canceled" | "startup_failure")
            )
        }))
    }

    async fn check_log_tail(
        &self,
        repo: &RepoRef,
        check: &Check,
        lines: usize,
    ) -> Result<Option<String>> {
        let Some(job) = check.job_id else {
            return Ok(None);
        };
        let http = self.http();
        let job = job.to_string();
        if http.kind == ForgeKind::Gitea {
            // Las versiones antiguas ponen en la URL el índice del job y no su id: se comprueba
            // que el job con ese id es el del check antes de leer su log.
            let data: JobData = match http
                .json(http.request(Method::GET, Some(repo), &["actions", "jobs", &job]))
                .await
            {
                Ok(data) => data,
                Err(ForgeError::NotFound | ForgeError::Api { status: 403, .. }) => {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            let same = match (check.url.as_deref(), data.html_url.as_deref()) {
                (Some(a), Some(b)) => a.trim_end_matches('/') == b.trim_end_matches('/'),
                _ => false,
            };
            if !same {
                return Ok(None);
            }
        }
        let log = http
            .text_tail(
                http.request(Method::GET, Some(repo), &["actions", "jobs", &job, "logs"]),
                LOG_READ_BYTES,
            )
            .await?;
        Ok(log.map(|l| log_tail(&l, lines)).filter(|l| !l.is_empty()))
    }

    async fn list_review_comments(
        &self,
        repo: &RepoRef,
        number: u64,
    ) -> Result<Vec<ReviewComment>> {
        let http = self.http();
        let n = number.to_string();
        let mut comments: Vec<ReviewComment> = match http.kind {
            ForgeKind::GitHub => {
                let items: Vec<CommentData> = http
                    .pages(Some(repo), &["pulls", &n, "comments"], &[])
                    .await?;
                items
                    .into_iter()
                    .map(|c| {
                        let outdated = c.position.is_none() && c.line.is_none();
                        c.into_domain(outdated)
                    })
                    .collect()
            }
            ForgeKind::Gitea => {
                let reviews: Vec<ReviewData> = http
                    .pages(Some(repo), &["pulls", &n, "reviews"], &[])
                    .await?;
                let mut all = Vec::new();
                for review in reviews.iter().filter(|r| r.comments_count.unwrap_or(1) > 0) {
                    let items: Vec<CommentData> = match http
                        .json(http.request(
                            Method::GET,
                            Some(repo),
                            &["pulls", &n, "reviews", &review.id.to_string(), "comments"],
                        ))
                        .await
                    {
                        Ok(items) => items,
                        Err(ForgeError::NotFound) => continue,
                        Err(e) => return Err(e),
                    };
                    all.extend(items.into_iter().map(|mut c| {
                        c.pull_request_review_id.get_or_insert(review.id);
                        c.into_domain(false)
                    }));
                }
                all
            }
            ForgeKind::GitLab => {
                let items: Vec<Value> = http
                    .pages(Some(repo), &["pulls", &n, "discussions"], &[])
                    .await?;
                items
                    .into_iter()
                    .flat_map(|discussion| {
                        discussion["notes"].as_array().cloned().unwrap_or_default()
                    })
                    .filter(|note| note["system"] != true)
                    .map(|note| ReviewComment {
                        id: note["id"].as_u64().unwrap_or_default(),
                        review_id: None,
                        path: note["position"]["new_path"]
                            .as_str()
                            .unwrap_or_default()
                            .into(),
                        line: note["position"]["new_line"].as_u64(),
                        body: note["body"].as_str().unwrap_or_default().into(),
                        author: note["author"]["username"].as_str().map(|login| Account {
                            login: login.into(),
                        }),
                        commit_id: note["position"]["head_sha"].as_str().map(str::to_owned),
                        url: note["url"].as_str().unwrap_or_default().into(),
                        in_reply_to: None,
                        resolved: false,
                        outdated: note["resolvable"].as_bool() == Some(false),
                    })
                    .collect()
            }
        };
        comments.sort_by_key(|c| c.id);
        comments.dedup_by_key(|c| c.id);
        Ok(comments)
    }

    async fn merge_pull_request(
        &self,
        repo: &RepoRef,
        number: u64,
        expected_head_sha: &str,
        method: MergeMethod,
    ) -> Result<MergeOutcome> {
        if expected_head_sha.trim().is_empty() {
            return Err(ForgeError::MissingHeadSha);
        }
        let http = self.http();
        let path = ["pulls", &number.to_string(), "merge"];
        let method = method.as_str();
        match http.kind {
            ForgeKind::GitHub => {
                let data: MergeData = http
                    .json(
                        http.request(Method::PUT, Some(repo), &path)
                            .json(&json!({ "sha": expected_head_sha, "merge_method": method })),
                    )
                    .await?;
                if !data.merged {
                    return Err(ForgeError::Conflict("la forja no fusionó el PR".into()));
                }
                Ok(MergeOutcome::Merged)
            }
            ForgeKind::Gitea => {
                let response = http
                    .send(
                        http.request(Method::POST, Some(repo), &path)
                            .json(&json!({ "Do": method, "head_commit_id": expected_head_sha })),
                    )
                    .await?;
                match response.status() {
                    StatusCode::CREATED | StatusCode::ACCEPTED => Ok(MergeOutcome::Queued),
                    // Gitea respondía 204; versiones recientes fusionan y responden 200.
                    StatusCode::OK | StatusCode::NO_CONTENT => Ok(MergeOutcome::Merged),
                    status => Err(ForgeError::Api {
                        status: status.as_u16(),
                        message: "respuesta de merge inesperada".into(),
                    }),
                }
            }
            ForgeKind::GitLab => {
                let response = http
                    .send(http.request(Method::PUT, Some(repo), &path).json(&json!({
                        "sha": expected_head_sha,
                        "squash": method == "squash"
                    })))
                    .await?;
                match response.status() {
                    StatusCode::OK => Ok(MergeOutcome::Merged),
                    StatusCode::ACCEPTED => Ok(MergeOutcome::Queued),
                    status => Err(ForgeError::Api {
                        status: status.as_u16(),
                        message: "respuesta de merge inesperada".into(),
                    }),
                }
            }
        }
    }
}

/// Etiquetas de un repositorio de Gitea y, si es de una organización, también las de esta.
async fn gitea_labels(http: &Http, repo: &RepoRef) -> Result<Vec<LabelData>> {
    let mut labels: Vec<LabelData> = http.pages(Some(repo), &["labels"], &[]).await?;
    match http
        .pages::<LabelData>(None, &["orgs", repo.owner(), "labels"], &[])
        .await
    {
        Ok(org) => labels.extend(org),
        // El propietario es un usuario (sin etiquetas de organización), o el token no puede
        // leer organizaciones (`read:organization`): basta con las del repositorio.
        Err(ForgeError::NotFound) | Err(ForgeError::Api { status: 403, .. }) => {}
        Err(e) => return Err(e),
    }
    Ok(labels)
}

/// Etiqueta por nombre: primero la exacta y, si no, sin distinguir mayúsculas.
fn find_label<'a>(labels: &'a [LabelData], name: &str) -> Option<&'a LabelData> {
    labels
        .iter()
        .find(|l| l.name == name)
        .or_else(|| labels.iter().find(|l| l.name.eq_ignore_ascii_case(name)))
}

async fn gitea_set_assignees(
    http: &Http,
    repo: &RepoRef,
    number: u64,
    logins: &[String],
) -> Result<Issue> {
    let data: IssueData = http
        .json(
            http.request(Method::PATCH, Some(repo), &["issues", &number.to_string()])
                .json(&json!({ "assignees": logins })),
        )
        .await?;
    Ok(data.into())
}

async fn comment(http: &Http, repo: &RepoRef, number: u64, body: &str) -> Result<()> {
    http.send(
        http.request(
            Method::POST,
            Some(repo),
            &["issues", &number.to_string(), "comments"],
        )
        .json(&json!({ "body": body })),
    )
    .await?;
    Ok(())
}

#[derive(Debug)]
struct UserData {
    login: String,
}

impl<'de> Deserialize<'de> for UserData {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Fields {
            #[serde(default)]
            login: Option<String>,
            #[serde(default)]
            username: Option<String>,
        }

        let fields = Fields::deserialize(deserializer)?;
        let login = fields
            .login
            .or(fields.username)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                <D::Error as serde::de::Error>::custom(
                    "la cuenta de la forja no incluye login ni username",
                )
            })?;
        Ok(Self { login })
    }
}

impl From<UserData> for Account {
    fn from(user: UserData) -> Self {
        Self { login: user.login }
    }
}

#[derive(Deserialize)]
struct IssueData {
    #[serde(alias = "iid")]
    number: u64,
    updated_at: Option<String>,
    content_version: Option<i64>,
    title: String,
    #[serde(alias = "description")]
    body: Option<String>,
    state: ResourceState,
    #[serde(alias = "author")]
    user: Option<UserData>,
    assignee: Option<UserData>,
    assignees: Option<Vec<UserData>>,
    labels: Option<Vec<LabelData>>,
    #[serde(alias = "web_url")]
    html_url: String,
    pull_request: Option<Value>,
}

#[derive(Debug)]
struct LabelData {
    id: u64,
    name: String,
}

impl<'de> Deserialize<'de> for LabelData {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Object {
                #[serde(default)]
                id: u64,
                name: String,
            },
            Name(String),
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Object { id, name } => Self { id, name },
            Wire::Name(name) => Self { id: 0, name },
        })
    }
}

impl From<IssueData> for Issue {
    fn from(data: IssueData) -> Self {
        let mut assignees = data.assignees.unwrap_or_default();
        if assignees.is_empty() {
            assignees.extend(data.assignee);
        }
        Self {
            number: data.number,
            revision: data.updated_at,
            content_version: data.content_version,
            title: data.title,
            body: data.body,
            state: data.state,
            author: data.user.map(Into::into),
            assignees: assignees.into_iter().map(Into::into).collect(),
            labels: data
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|label| label.name)
                .collect(),
            url: data.html_url,
        }
    }
}

#[derive(Deserialize)]
struct PullData {
    #[serde(alias = "iid")]
    number: u64,
    title: String,
    updated_at: Option<String>,
    #[serde(alias = "description")]
    body: Option<String>,
    state: ResourceState,
    #[serde(alias = "author")]
    user: Option<UserData>,
    #[serde(alias = "web_url")]
    html_url: String,
    #[serde(default)]
    head: BranchData,
    #[serde(default)]
    base: BranchData,
    draft: Option<bool>,
    /// Id global de GitHub (para GraphQL).
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    merged: bool,
    merged_at: Option<String>,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    #[serde(default)]
    source_branch: Option<String>,
    #[serde(default)]
    target_branch: Option<String>,
    #[serde(default)]
    sha: Option<String>,
    /// Gitea y Forgejo: antepasado común de la cabecera y la base. Sin tipar: si viene raro, no
    /// se sabe si va por detrás, pero el PR se lee igual.
    #[serde(default)]
    merge_base: Value,
    /// Extensión opcional del informe estructurado usada por forjas compatibles y la simulación.
    #[serde(default)]
    test_report: Option<TestReport>,
}

/// Comparación de GitHub: solo interesa cuánto va por detrás.
#[derive(Deserialize)]
struct CompareData {
    behind_by: u32,
}

#[derive(Default, Deserialize)]
struct BranchData {
    #[serde(rename = "ref")]
    #[serde(default)]
    name: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    repo: Option<BranchRepo>,
}

#[derive(Deserialize)]
struct BranchRepo {
    full_name: Option<String>,
}

impl BranchData {
    fn repository(&self) -> Option<RepoRef> {
        self.repo.as_ref()?.full_name.as_ref()?.parse().ok()
    }
}

impl PullData {
    fn into_candidate(self, kind: ForgeKind) -> crate::PullCandidate {
        crate::PullCandidate {
            head_repo: self.head.repository(),
            base_repo: self.base.repository(),
            pr: self.into_domain(kind),
        }
    }

    fn into_domain(self, kind: ForgeKind) -> PullRequest {
        let merged = self.merged || self.merged_at.is_some();
        let draft = self
            .draft
            .unwrap_or_else(|| kind == ForgeKind::Gitea && is_wip_title(&self.title));
        let mergeability = if merged {
            Mergeability::Merged
        } else if self.state == ResourceState::Closed {
            Mergeability::Closed
        } else if draft {
            Mergeability::Draft
        } else {
            match (self.mergeable_state.as_deref(), self.mergeable) {
                (Some("dirty"), _) => Mergeability::Conflicting,
                (Some("blocked"), _) => Mergeability::Blocked,
                (Some("behind"), _) => Mergeability::Behind,
                (Some("draft"), _) => Mergeability::Draft,
                (_, Some(true)) => Mergeability::Mergeable,
                (_, Some(false)) if kind == ForgeKind::GitHub => Mergeability::Conflicting,
                (_, Some(false)) => Mergeability::Blocked,
                _ => Mergeability::Unknown,
            }
        };
        // En Gitea, `base.sha` es la punta de la rama base: si no es el antepasado común, a la
        // rama le faltan commits. En GitHub no sirve: es la base de cuando se actualizó el PR.
        let open = !merged && self.state == ResourceState::Open;
        let behind = self
            .merge_base
            .as_str()
            .filter(|m| {
                kind == ForgeKind::Gitea && open && !m.is_empty() && !self.base.sha.is_empty()
            })
            .map(|m| m != self.base.sha);

        let head = self.source_branch.unwrap_or(self.head.name);
        let head_sha = self.sha.unwrap_or(self.head.sha);
        let base = self.target_branch.unwrap_or(self.base.name);
        PullRequest {
            number: self.number,
            title: self.title,
            updated_at: self.updated_at,
            body: self.body,
            state: self.state,
            author: self.user.map(Into::into),
            url: self.html_url,
            head,
            head_sha,
            base,
            draft,
            merged,
            mergeability,
            ci_status: None,
            checks: None,
            skipped_names: None,
            skipped_names_truncated: None,
            test_report: self.test_report,
            behind,
        }
    }
}

fn is_wip_title(title: &str) -> bool {
    let title = title.trim_start().to_ascii_lowercase();
    title.starts_with("wip:") || title.starts_with("[wip]")
}

/// El título sin el prefijo de borrador de Gitea (`WIP:` o `[WIP]`), o `None` si no lo tiene.
pub(crate) fn strip_wip(title: &str) -> Option<String> {
    if !is_wip_title(title) {
        return None;
    }
    let rest = title.trim_start();
    // Los dos prefijos son ASCII de 4 y 5 bytes.
    let cut = if rest.as_bytes()[0] == b'[' { 5 } else { 4 };
    Some(rest[cut..].trim_start().to_owned())
}

/// Envía una revisión (`payload` lleva el texto y, si hay, el commit y los comentarios en
/// línea; aquí se añade el veredicto).
async fn post_review(
    http: &Http,
    repo: &RepoRef,
    number: u64,
    action: ReviewAction,
    mut payload: Value,
) -> Result<Review> {
    if http.kind == ForgeKind::GitLab {
        if action == ReviewAction::Approve {
            http.send(http.request(
                Method::POST,
                Some(repo),
                &["pulls", &number.to_string(), "approve"],
            ))
            .await?;
            return Ok(Review {
                id: number,
                action,
                author: None,
                body: None,
                url: String::new(),
                commit_id: payload["commit_id"].as_str().map(str::to_owned),
            });
        }
        let body = payload["body"].as_str().unwrap_or_default();
        let note: Value = http
            .json(
                http.request(
                    Method::POST,
                    Some(repo),
                    &["pulls", &number.to_string(), "comments"],
                )
                .json(&json!({ "body": body })),
            )
            .await?;
        return Ok(Review {
            id: note["id"].as_u64().unwrap_or_default(),
            action,
            author: note["author"]["username"].as_str().map(|login| Account {
                login: login.into(),
            }),
            body: note["body"].as_str().map(str::to_owned),
            url: note["web_url"].as_str().unwrap_or_default().into(),
            commit_id: payload["commit_id"].as_str().map(str::to_owned),
        });
    }
    let event = match (http.kind, action) {
        (ForgeKind::GitHub, ReviewAction::Approve) => "APPROVE",
        (ForgeKind::Gitea, ReviewAction::Approve) => "APPROVED",
        (ForgeKind::GitLab, ReviewAction::Approve) => "APPROVE",
        (_, ReviewAction::RequestChanges) => "REQUEST_CHANGES",
        (_, ReviewAction::Comment) => "COMMENT",
    };
    payload["event"] = json!(event);
    let data: ReviewData = http
        .json(
            http.request(
                Method::POST,
                Some(repo),
                &["pulls", &number.to_string(), "reviews"],
            )
            .json(&payload),
        )
        .await?;
    Ok(Review {
        id: data.id,
        action,
        author: data.user.map(Into::into),
        body: data.body,
        url: data.html_url,
        commit_id: data.commit_id.filter(|c| !c.is_empty()),
    })
}

#[derive(Deserialize)]
struct ReviewData {
    id: u64,
    user: Option<UserData>,
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    commit_id: Option<String>,
    /// Gitea y Forgejo: cuántos comentarios en línea lleva.
    #[serde(default)]
    comments_count: Option<u64>,
}

#[derive(Deserialize)]
struct MergeData {
    merged: bool,
}

#[derive(Deserialize)]
struct CombinedStatus {
    state: String,
    total_count: u64,
    /// Sin tipar: si viene raro, se pierde el recuento, no el estado combinado.
    #[serde(default)]
    statuses: Option<Value>,
}

impl CombinedStatus {
    /// Recuento de los estados, o `None` si no vienen todos (la respuesta va paginada).
    fn counts(&mut self) -> Option<(CheckCounts, Option<Vec<String>>, Option<bool>)> {
        let statuses: Option<Vec<SummaryStatusData>> =
            serde_json::from_value(self.statuses.take().unwrap_or(Value::Null)).ok()?;
        let names_complete = statuses
            .as_ref()
            .is_some_and(|statuses| statuses.len() as u64 == self.total_count);
        // Conserva el criterio de recuento que ya usaba la CI: se descarta solo si faltan
        // entradas. Que sobre alguna invalida la lista de nombres, no los recuentos.
        let statuses = match statuses {
            Some(statuses) if statuses.len() as u64 >= self.total_count => statuses,
            Some(_) => return None,
            None if self.total_count == 0 => Vec::new(),
            None => return None,
        };
        let mut counts = CheckCounts::default();
        let (mut skipped_names, mut skipped_names_truncated) = if names_complete {
            (Some(Vec::new()), Some(false))
        } else {
            (None, None)
        };
        for s in statuses {
            let state = status_state(&s.state.or(s.status).unwrap_or_default());
            counts.add(state);
            let name = s
                .context
                .as_str()
                .filter(|context| !context.is_empty())
                .map(str::to_owned);
            if name.is_none() {
                skipped_names = None;
                skipped_names_truncated = None;
            }
            if state == CheckState::Skipped {
                record_skipped_name(&mut skipped_names, &mut skipped_names_truncated, name);
            }
        }
        Some((counts, skipped_names, skipped_names_truncated))
    }
}

#[derive(Deserialize)]
struct CheckRuns {
    /// Total en todas las páginas: sin él no se sabe si el recuento está completo. Sin tipar: si
    /// viene raro, se pierde el recuento, no los check runs ni la CI combinada.
    #[serde(default)]
    total_count: Value,
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    name: Option<String>,
    status: String,
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    details_url: Option<String>,
    #[serde(default)]
    app: Option<AppData>,
    #[serde(default)]
    started_at: Option<String>,
}

#[derive(Deserialize)]
struct AppData {
    #[serde(default)]
    slug: Option<String>,
}

/// Estados de commit de `commits/<sha>/status`.
#[derive(Deserialize)]
struct StatusList {
    sha: Option<String>,
    #[serde(default)]
    statuses: Vec<StatusData>,
    #[serde(default)]
    total_count: Option<u64>,
}

impl StatusList {
    fn into_ci_evidence(self, sha: &str, kind: ForgeKind) -> Option<Vec<CiEvidence>> {
        if self.sha.as_deref().is_some_and(|found| found != sha)
            || self.total_count != Some(self.statuses.len() as u64)
        {
            return None;
        }
        Some(
            self.statuses
                .into_iter()
                .map(|status| status_evidence(status, kind))
                .collect(),
        )
    }
}

#[cfg(test)]
#[test]
fn gitea_ci_evidence_identifies_the_run_and_rejects_another_sha() {
    let response = || {
        serde_json::from_value::<StatusList>(json!({
            "sha": "cabecera",
            "total_count": 1,
            "statuses": [{
                "context": "Convenciones",
                "status": "pending",
                "target_url": "/equipo/proyecto/actions/runs/65/jobs/79",
            }],
        }))
        .unwrap()
    };
    let evidence = response()
        .into_ci_evidence("cabecera", ForgeKind::Gitea)
        .unwrap();
    assert_eq!(evidence[0].gitea_job, Some((65, 79)));
    assert_eq!(evidence[0].state, CheckState::Pending);
    assert!(
        response()
            .into_ci_evidence("otro-sha", ForgeKind::Gitea)
            .is_none()
    );
}

#[derive(Deserialize)]
struct StatusData {
    #[serde(default)]
    context: String,
    /// GitHub.
    #[serde(default)]
    state: Option<String>,
    /// Gitea y Forgejo.
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    target_url: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

/// Campos mínimos del estado combinado para el resumen: un nombre malformado no invalida los
/// recuentos, pero sí impide afirmar el detalle de omitidos.
#[derive(Deserialize)]
struct SummaryStatusData {
    #[serde(default)]
    context: Value,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

/// Check runs del resumen; `name` se conserva sin tipar para no perder sus recuentos.
#[derive(Deserialize)]
struct SummaryCheckRuns {
    #[serde(default)]
    total_count: Value,
    check_runs: Vec<SummaryCheckRun>,
}

#[derive(Deserialize)]
struct SummaryCheckRun {
    #[serde(default)]
    name: Value,
    status: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
struct JobData {
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    conclusion: Value,
    #[serde(default)]
    status: Value,
}

#[derive(Deserialize)]
struct CommentData {
    id: u64,
    #[serde(default)]
    pull_request_review_id: Option<u64>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    user: Option<UserData>,
    #[serde(default)]
    commit_id: Option<String>,
    #[serde(default)]
    html_url: String,
    /// GitHub: línea del fichero (nula si el comentario se ha quedado obsoleto).
    #[serde(default)]
    line: Option<u64>,
    /// GitHub: posición en el diff (nula si obsoleto). Gitea: línea en la versión nueva.
    #[serde(default)]
    position: Option<u64>,
    /// Gitea: línea en la versión anterior.
    #[serde(default)]
    original_position: Option<u64>,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    /// Gitea: quién lo ha marcado como resuelto.
    #[serde(default)]
    resolver: Option<Value>,
}

impl CommentData {
    fn into_domain(self, outdated: bool) -> ReviewComment {
        let line = self
            .line
            .or(self.position.filter(|p| *p > 0))
            .or(self.original_position.filter(|p| *p > 0));
        ReviewComment {
            id: self.id,
            review_id: self.pull_request_review_id,
            path: self.path,
            line,
            body: self.body,
            author: self.user.map(Into::into),
            commit_id: self.commit_id.filter(|c| !c.is_empty()),
            url: self.html_url,
            in_reply_to: self.in_reply_to_id,
            resolved: self.resolver.is_some_and(|r| !r.is_null()),
            outdated,
        }
    }
}

/// Añade un check o, si ya hay uno con ese nombre, se queda con el peor de los dos.
fn push_check(checks: &mut Vec<Check>, check: Check) {
    match checks.iter_mut().find(|c| c.name == check.name) {
        Some(prev) if rank(check.state) > rank(prev.state) => *prev = check,
        Some(_) => {}
        None => checks.push(check),
    }
}

fn rank(state: CheckState) -> u8 {
    match state {
        CheckState::Skipped => 0,
        CheckState::Success => 1,
        CheckState::Unknown => 2,
        CheckState::Pending => 3,
        CheckState::Failure => 4,
    }
}

/// Estado de un estado de commit (GitHub `state`, Gitea `status`).
fn status_state(state: &str) -> CheckState {
    match state {
        "failure" | "error" | "failed" | "canceled" | "cancelled" => CheckState::Failure,
        "pending" | "running" | "waiting" | "queued" | "created" | "preparing" => {
            CheckState::Pending
        }
        "success" | "warning" => CheckState::Success,
        "skipped" => CheckState::Skipped,
        _ => CheckState::Unknown,
    }
}

/// Estado de un check run de GitHub.
fn run_state(status: &str, conclusion: Option<&str>) -> CheckState {
    match (status, conclusion) {
        ("completed", Some("success")) => CheckState::Success,
        ("completed", Some("neutral" | "skipped")) => CheckState::Skipped,
        (
            "completed",
            Some(
                "failure" | "timed_out" | "cancelled" | "action_required" | "stale"
                | "startup_failure",
            ),
        ) => CheckState::Failure,
        ("completed", _) => CheckState::Unknown,
        _ => CheckState::Pending,
    }
}

fn gitlab_pipeline_state(state: &str) -> CiStatus {
    match state {
        "success" => CiStatus::Success,
        "failed" | "canceled" | "skipped" => CiStatus::Failure,
        "created" | "waiting_for_resource" | "preparing" | "pending" | "running" | "scheduled" => {
            CiStatus::Pending
        }
        _ => CiStatus::Unknown,
    }
}

/// Id del job en la URL de un estado de Gitea Actions (`…/actions/runs/<run>/jobs/<job>`).
pub(crate) fn gitea_job_id(url: &str) -> Option<u64> {
    let path = url.split(['?', '#']).next()?;
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    let n = parts.len();
    (n >= 5 && parts[n - 5] == "actions" && parts[n - 4] == "runs" && parts[n - 2] == "jobs")
        .then(|| parts[n - 1].parse().ok())
        .flatten()
}

fn gitea_run_job(url: &str) -> Option<(u64, u64)> {
    let path = url.split(['?', '#']).next()?.trim_end_matches('/');
    let (run, _) = path.rsplit_once("/jobs/")?;
    Some((run.rsplit('/').next()?.parse().ok()?, gitea_job_id(url)?))
}

async fn promote_draft(
    http: &Http,
    repo: &RepoRef,
    current: &PullRequest,
    node_id: Option<String>,
) -> Result<Option<PullRequest>> {
    let number = &current.number.to_string();
    match http.kind {
        ForgeKind::GitHub => {
            let id = node_id.ok_or(ForgeError::Api {
                status: 200,
                message: "el PR no trae node_id".into(),
            })?;
            let reply: Value = http
                .json(http.graphql().json(&json!({
                    "query": "mutation($id: ID!) { markPullRequestReadyForReview(input: {pullRequestId: $id}) { pullRequest { isDraft } } }",
                    "variables": { "id": id },
                })))
                .await?;
            if let Some(message) = reply
                .get("errors")
                .and_then(Value::as_array)
                .and_then(|errors| errors.first())
                .map(|e| e.get("message").and_then(Value::as_str).unwrap_or("error"))
            {
                return Err(ForgeError::Api {
                    status: 200,
                    message: format!("GraphQL: {message}"),
                });
            }
            if reply
                .pointer("/data/markPullRequestReadyForReview/pullRequest/isDraft")
                .and_then(Value::as_bool)
                != Some(false)
            {
                return Err(ForgeError::Api {
                    status: 200,
                    message: "GraphQL no confirmó la promoción".into(),
                });
            }
            let data: PullData = http
                .json(http.request(Method::GET, Some(repo), &["pulls", number]))
                .await?;
            Ok(Some(data.into_domain(http.kind)))
        }
        ForgeKind::Gitea => {
            let Some(title) = strip_wip(&current.title) else {
                return Ok(None);
            };
            let data: PullData = http
                .json(
                    http.request(Method::PATCH, Some(repo), &["pulls", number])
                        .json(&json!({ "title": title })),
                )
                .await?;
            Ok(Some(data.into_domain(http.kind)))
        }
        ForgeKind::GitLab => {
            let data: PullData = http
                .json(
                    http.request(Method::PUT, Some(repo), &["pulls", number])
                        .json(&json!({ "draft": false })),
                )
                .await?;
            Ok(Some(data.into_domain(http.kind)))
        }
    }
}

/// CI combinada de un commit y, de las mismas respuestas, cuántos trabajos hay en cada estado.
async fn ci_status(
    http: &Http,
    repo: &RepoRef,
    sha: &str,
) -> Result<(
    CiStatus,
    Option<CheckCounts>,
    Option<Vec<String>>,
    Option<bool>,
)> {
    if sha.is_empty() {
        return Ok((CiStatus::Unknown, None, None, None));
    }
    if http.kind == ForgeKind::GitLab {
        let pipelines: Vec<Value> = http
            .pages(
                Some(repo),
                &["pipelines"],
                &[("sha", sha), ("order_by", "id"), ("sort", "desc")],
            )
            .await?;
        let status = pipelines
            .first()
            .and_then(|pipeline| pipeline["status"].as_str())
            .map(gitlab_pipeline_state)
            .unwrap_or(CiStatus::NoChecks);
        return Ok((status, None, None, None));
    }
    let mut data: CombinedStatus = http
        .json(http.request(Method::GET, Some(repo), &["commits", sha, "status"]))
        .await?;
    let (mut counts, mut skipped_names, mut skipped_names_truncated) = match data.counts() {
        Some((counts, names, truncated)) => (Some(counts), names, truncated),
        None => (None, None, None),
    };
    let mut status = combined_ci_status(&data);

    if http.kind == ForgeKind::GitHub {
        let mut received = 0_u64;
        for page in 1_u64.. {
            let (data, more): (SummaryCheckRuns, bool) = http
                .json_page(
                    http.request(Method::GET, Some(repo), &["commits", sha, "check-runs"])
                        .query(&[("page", page), ("per_page", 100)]),
                )
                .await?;
            received += data.check_runs.len() as u64;
            // El recuento solo vale si han llegado todos los que declara el endpoint; que no haya
            // enlace a otra página no lo demuestra. La CI combinada no depende de esto.
            if !more && data.total_count.as_u64() != Some(received) {
                counts = None;
                skipped_names = None;
                skipped_names_truncated = None;
            }
            for run in data.check_runs {
                add_check_run(
                    run,
                    &mut status,
                    &mut counts,
                    &mut skipped_names,
                    &mut skipped_names_truncated,
                );
            }
            if !more {
                break;
            }
        }
    }

    Ok((status, counts, skipped_names, skipped_names_truncated))
}

fn record_skipped_name(
    names: &mut Option<Vec<String>>,
    truncated: &mut Option<bool>,
    name: Option<String>,
) {
    if names.is_none() {
        return;
    }
    let Some(name) = name else {
        *names = None;
        *truncated = None;
        return;
    };
    if names.as_ref().is_some_and(|names| names.contains(&name)) {
        return;
    }
    if names
        .as_ref()
        .is_some_and(|names| names.len() < MAX_SKIPPED_NAMES)
    {
        if let Some(names) = names {
            names.push(name);
        }
    } else {
        *truncated = Some(true);
    }
}

fn combine_ci(left: CiStatus, right: CiStatus) -> CiStatus {
    match (left, right) {
        (CiStatus::Failure, _) | (_, CiStatus::Failure) => CiStatus::Failure,
        (CiStatus::Pending, _) | (_, CiStatus::Pending) => CiStatus::Pending,
        (CiStatus::Unknown, _) | (_, CiStatus::Unknown) => CiStatus::Unknown,
        (CiStatus::Success, _) | (_, CiStatus::Success) => CiStatus::Success,
        _ => CiStatus::NoChecks,
    }
}

fn combined_ci_status(data: &CombinedStatus) -> CiStatus {
    match (data.total_count, data.state.as_str()) {
        (0, _) => CiStatus::NoChecks,
        (_, "failure" | "error") => CiStatus::Failure,
        (_, "pending" | "running" | "waiting") => CiStatus::Pending,
        (_, "success" | "skipped" | "warning") => CiStatus::Success,
        _ => CiStatus::Unknown,
    }
}

fn run_ci_status(run: &SummaryCheckRun) -> CiStatus {
    match (run.status.as_str(), run.conclusion.as_deref()) {
        ("completed", Some("success" | "neutral" | "skipped")) => CiStatus::Success,
        (
            "completed",
            Some(
                "failure" | "timed_out" | "cancelled" | "action_required" | "stale"
                | "startup_failure",
            ),
        ) => CiStatus::Failure,
        ("completed", _) => CiStatus::Unknown,
        _ => CiStatus::Pending,
    }
}

fn add_check_run(
    run: SummaryCheckRun,
    status: &mut CiStatus,
    counts: &mut Option<CheckCounts>,
    skipped_names: &mut Option<Vec<String>>,
    skipped_names_truncated: &mut Option<bool>,
) {
    *status = combine_ci(*status, run_ci_status(&run));
    let state = run_state(&run.status, run.conclusion.as_deref());
    if let Some(counts) = counts {
        counts.add(state);
    }
    let name = run
        .name
        .as_str()
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    if name.is_none() {
        *skipped_names = None;
        *skipped_names_truncated = None;
    }
    if state == CheckState::Skipped {
        record_skipped_name(skipped_names, skipped_names_truncated, name);
    }
}

fn status_evidence(status: StatusData, kind: ForgeKind) -> CiEvidence {
    CiEvidence {
        name: status.context,
        state: match status.state.or(status.status).as_deref() {
            Some("success") => CheckState::Success,
            Some("warning") => CheckState::Unknown,
            Some(state) => status_state(state),
            None => CheckState::Unknown,
        },
        started_at: status.created_at,
        gitea_job: if kind == ForgeKind::Gitea {
            status.target_url.as_deref().and_then(gitea_run_job)
        } else {
            None
        },
    }
}

fn check_run_evidence(run: CheckRun) -> CiEvidence {
    CiEvidence {
        name: run.name.unwrap_or_default(),
        state: run_state(&run.status, run.conclusion.as_deref()),
        started_at: run.started_at,
        gitea_job: None,
    }
}

#[cfg(test)]
mod ci_detail_tests {
    use super::*;

    #[test]
    fn account_requires_a_non_empty_login_or_username() {
        for value in [
            json!({}),
            json!({ "login": null, "username": null }),
            json!({ "login": "", "username": "" }),
            json!({ "login": "  ", "username": "\t" }),
            json!({ "login": null }),
            json!({ "username": "" }),
        ] {
            assert!(serde_json::from_value::<UserData>(value).is_err());
        }

        let account: Account = serde_json::from_value::<UserData>(json!({
            "login": "preferido",
            "username": "alternativo"
        }))
        .unwrap()
        .into();
        assert_eq!(account.login, "preferido");

        let account: Account = serde_json::from_value::<UserData>(json!({
            "login": null,
            "username": "alternativo"
        }))
        .unwrap()
        .into();
        assert_eq!(account.login, "alternativo");
    }

    #[test]
    fn pull_candidate_uses_public_number_and_both_repositories() {
        let mut data = json!({
            "id": 9876, "number": 7, "title": "Cambio", "state": "open",
            "html_url": "https://forja.example/equipo/proyecto/pulls/7",
            "head": {"ref":"rama", "sha":"abc", "repo":{"full_name":"fork/proyecto"}},
            "base": {"ref":"main", "sha":"def", "repo":{"full_name":"equipo/proyecto"}}
        });
        for kind in [ForgeKind::Gitea, ForgeKind::GitHub] {
            let pr: PullData = serde_json::from_value(data.clone()).unwrap();
            let candidate = pr.into_candidate(kind);
            assert_eq!(candidate.pr.number, 7);
            assert_eq!(candidate.head_repo, Some("fork/proyecto".parse().unwrap()));
            assert_eq!(
                candidate.base_repo,
                Some("equipo/proyecto".parse().unwrap())
            );
        }
        data["head"]["repo"] = Value::Null;
        let pr: PullData = serde_json::from_value(data).unwrap();
        assert_eq!(pr.into_candidate(ForgeKind::Gitea).head_repo, None);
    }

    #[test]
    fn simulated_pull_data_keeps_structured_test_report_without_network() {
        let data: PullData = serde_json::from_value(json!({
            "number": 7,
            "title": "Cambio",
            "state": "open",
            "html_url": "https://forja.example/equipo/proyecto/pulls/7",
            "head": {"ref": "trabajo", "sha": "sha-actual"},
            "base": {"ref": "main", "sha": "sha-base"},
            "test_report": {
                "head_sha": "sha-actual",
                "attempt": 2,
                "state": "passed",
                "passed": 9,
                "failed": 0,
                "omitted": 6,
                "unreported_jobs": ["núcleo"],
                "omitted_cases": (1..=6).map(|n| json!({
                    "name": format!("navegador {n}"),
                    "reason": "falta navegador Chromium",
                })).collect::<Vec<_>>(),
                "artifacts": [{
                    "id": "signed_token_123",
                    "name": "captura.png",
                    "provenance": "CI escritorio",
                    "state": "available",
                }],
            }
        }))
        .unwrap();
        let pull = data.into_domain(ForgeKind::Gitea);
        let report = pull.test_report.unwrap();
        assert_eq!(report.head_sha, "sha-actual");
        assert_eq!(report.attempt, 2);
        assert_eq!((report.passed, report.failed, report.omitted), (9, 0, 6));
        assert_eq!(report.unknown, None);
        assert_eq!(report.unreported_jobs, vec!["núcleo".to_owned()]);
        assert_eq!(report.omitted_cases.len(), 6);
        assert!(
            report
                .omitted_cases
                .iter()
                .all(|case| case.reason == "falta navegador Chromium")
        );
        assert_eq!(report.artifacts.len(), 1);
        assert!(!format!("{:?}", report.artifacts).contains("signed_token_123"));
    }

    type CombinedSummary = (
        CiStatus,
        Option<CheckCounts>,
        Option<Vec<String>>,
        Option<bool>,
    );

    fn combined(value: Value) -> Option<CombinedSummary> {
        let mut data = serde_json::from_value::<CombinedStatus>(value).ok()?;
        let status = combined_ci_status(&data);
        let (counts, names, truncated) = data
            .counts()
            .map(|(counts, names, truncated)| (Some(counts), names, truncated))
            .unwrap_or((None, None, None));
        Some((status, counts, names, truncated))
    }

    #[test]
    fn gitea_ci_counts_and_status_do_not_depend_on_valid_skip_names() {
        let expected_missing_detail =
            (CiStatus::NoChecks, Some(CheckCounts::default()), None, None);
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 0 })),
            Some(expected_missing_detail.clone())
        );
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 0, "statuses": null })),
            Some(expected_missing_detail)
        );
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 1, "statuses": [
                { "context": "build", "status": "success" }
            ] })),
            Some((
                CiStatus::Success,
                Some(CheckCounts {
                    total: 1,
                    success: 1,
                    pending: 0,
                    failure: 0
                }),
                Some(vec![]),
                Some(false),
            ))
        );
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 2, "statuses": [
                    { "context": "build", "status": "success" },
                    { "context": "docs", "status": "skipped" }
                ] })),
            Some((
                CiStatus::Success,
                Some(CheckCounts {
                    total: 1,
                    success: 1,
                    pending: 0,
                    failure: 0
                }),
                Some(vec!["docs".into()]),
                Some(false),
            ))
        );
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 1, "statuses": [
                { "context": 7, "status": "skipped" }
            ] })),
            Some((CiStatus::Success, Some(CheckCounts::default()), None, None))
        );
        // Una lista de estados con más filas de las declaradas se sigue contando como antes,
        // pero no sirve para afirmar que conocemos toda la lista de omitidos.
        assert_eq!(
            combined(json!({ "state": "success", "total_count": 0, "statuses": [
                { "context": "docs", "status": "skipped" }
            ] })),
            Some((CiStatus::NoChecks, Some(CheckCounts::default()), None, None))
        );
    }

    #[test]
    fn github_check_runs_keep_counts_and_ci_when_names_are_missing_or_invalid() {
        let mut combined = serde_json::from_value::<CombinedStatus>(json!({
            "state": "success",
            "total_count": 1,
            "statuses": [{ "context": "legacy", "state": "success" }]
        }))
        .unwrap();
        let mut status = combined_ci_status(&combined);
        let (counts, mut names, mut truncated) = combined.counts().unwrap();
        assert_eq!(
            counts,
            CheckCounts {
                total: 1,
                success: 1,
                pending: 0,
                failure: 0
            }
        );
        let skipped: SummaryCheckRun = serde_json::from_value(json!({
            "name": "docs",
            "status": "completed",
            "conclusion": "neutral"
        }))
        .unwrap();
        let mut counts = Some(counts);
        add_check_run(
            skipped,
            &mut status,
            &mut counts,
            &mut names,
            &mut truncated,
        );
        assert_eq!(status, CiStatus::Success);
        assert_eq!(
            counts.unwrap(),
            CheckCounts {
                total: 1,
                success: 1,
                pending: 0,
                failure: 0
            }
        );
        assert_eq!(names, Some(vec!["docs".into()]));
        assert_eq!(truncated, Some(false));

        let mut combined = serde_json::from_value::<CombinedStatus>(json!({
            "state": "success",
            "total_count": 1,
            "statuses": [{ "context": "legacy", "state": "success" }]
        }))
        .unwrap();
        let mut status = combined_ci_status(&combined);
        let (counts, mut names, mut truncated) = combined.counts().unwrap();
        let mut counts = Some(counts);
        let all_green: SummaryCheckRun = serde_json::from_value(json!({
            "name": "build",
            "status": "completed",
            "conclusion": "success"
        }))
        .unwrap();
        add_check_run(
            all_green,
            &mut status,
            &mut counts,
            &mut names,
            &mut truncated,
        );
        assert_eq!(status, CiStatus::Success);
        assert_eq!(
            counts.unwrap(),
            CheckCounts {
                total: 2,
                success: 2,
                pending: 0,
                failure: 0
            }
        );
        assert_eq!(names, Some(vec![]));
        assert_eq!(truncated, Some(false));

        let mut combined = serde_json::from_value::<CombinedStatus>(json!({
            "state": "success", "total_count": 0, "statuses": null
        }))
        .unwrap();
        let mut status = combined_ci_status(&combined);
        let (counts, mut names, mut truncated) = combined.counts().unwrap();
        assert_eq!(counts, CheckCounts::default());
        assert_eq!((names.clone(), truncated), (None, None));

        let all_green: SummaryCheckRuns = serde_json::from_value(json!({
            "total_count": 1,
            "check_runs": [{ "name": "build", "status": "completed", "conclusion": "success" }]
        }))
        .unwrap();
        let mut counts = Some(counts);
        for run in all_green.check_runs {
            add_check_run(run, &mut status, &mut counts, &mut names, &mut truncated);
        }
        assert_eq!(status, CiStatus::Success);
        assert_eq!(
            counts.unwrap(),
            CheckCounts {
                total: 1,
                success: 1,
                pending: 0,
                failure: 0
            }
        );
        assert_eq!((names, truncated), (None, None));

        let mut status = CiStatus::NoChecks;
        let mut counts = Some(CheckCounts::default());
        let mut names = Some(vec![]);
        let mut truncated = Some(false);
        let skipped: SummaryCheckRun = serde_json::from_value(json!({
            "name": 42, "status": "completed", "conclusion": "neutral"
        }))
        .unwrap();
        add_check_run(
            skipped,
            &mut status,
            &mut counts,
            &mut names,
            &mut truncated,
        );
        assert_eq!(status, CiStatus::Success);
        assert_eq!(counts, Some(CheckCounts::default()));
        assert_eq!((names, truncated), (None, None));
    }

    #[test]
    fn gitea_keeps_summary_counts_but_rejects_anonymous_gate_evidence() {
        let value = json!({
            "state": "success",
            "total_count": 1,
            "statuses": [{ "context": 7, "status": "success" }]
        });
        let mut combined = serde_json::from_value::<CombinedStatus>(value.clone()).unwrap();
        assert_eq!(combined_ci_status(&combined), CiStatus::Success);
        // El resumen tolerante mantiene el recuento y desconoce el detalle; la fila
        // estricta usada por `ci_evidence` da error con el nombre no textual.
        let (counts, names, truncated) = combined.counts().unwrap();
        assert_eq!(
            counts,
            CheckCounts {
                total: 1,
                success: 1,
                pending: 0,
                failure: 0
            }
        );
        assert_eq!((names, truncated), (None, None));
        assert!(serde_json::from_value::<StatusData>(value["statuses"][0].clone()).is_err());
    }

    #[test]
    fn github_keeps_summary_counts_but_rejects_anonymous_gate_evidence() {
        let mut combined = serde_json::from_value::<CombinedStatus>(json!({
            "state": "success", "total_count": 0, "statuses": null
        }))
        .unwrap();
        let mut status = combined_ci_status(&combined);
        let (base_counts, mut names, mut truncated) = combined.counts().unwrap();
        let mut counts = Some(base_counts);
        let run: SummaryCheckRun = serde_json::from_value(json!({
            "name": 42, "status": "completed", "conclusion": "success"
        }))
        .unwrap();
        add_check_run(run, &mut status, &mut counts, &mut names, &mut truncated);
        assert_eq!(status, CiStatus::Success);
        assert_eq!(
            counts,
            Some(CheckCounts {
                total: 1,
                success: 1,
                pending: 0,
                failure: 0
            })
        );
        assert_eq!((names, truncated), (None, None));
        // El resumen conserva el éxito; el tipo estricto que lee `ci_evidence` falla.
        assert!(
            serde_json::from_value::<CheckRun>(json!({
                "name": 42, "status": "completed", "conclusion": "success"
            }))
            .is_err()
        );
    }

    #[test]
    fn strict_evidence_preserves_main_defaults_for_absent_names() {
        let status: StatusData = serde_json::from_value(json!({ "status": "success" })).unwrap();
        assert_eq!(status_evidence(status, ForgeKind::Gitea).name, "");

        let run: CheckRun = serde_json::from_value(json!({
            "status": "completed", "conclusion": "success"
        }))
        .unwrap();
        assert_eq!(check_run_evidence(run).name, "");
    }

    #[test]
    fn skipped_names_are_deduplicated_and_capped_without_changing_counts() {
        let mut names = Some(Vec::new());
        let mut truncated = Some(false);
        for _ in 0..MAX_SKIPPED_NAMES {
            record_skipped_name(&mut names, &mut truncated, Some("docs".into()));
        }
        assert_eq!(names, Some(vec!["docs".into()]));
        assert_eq!(truncated, Some(false));
        for index in 0..MAX_SKIPPED_NAMES - 1 {
            record_skipped_name(&mut names, &mut truncated, Some(format!("job-{index}")));
        }
        assert_eq!(names.as_ref().map(Vec::len), Some(MAX_SKIPPED_NAMES));
        assert_eq!(truncated, Some(false));
        record_skipped_name(&mut names, &mut truncated, Some("extra".into()));
        assert_eq!(names.as_ref().map(Vec::len), Some(MAX_SKIPPED_NAMES));
        assert_eq!(truncated, Some(true));
        assert_eq!(names.as_ref().unwrap()[0], "docs");
    }
}
