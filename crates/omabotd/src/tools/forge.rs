//! Herramientas de forja: `issue_create` y `pr_status`. Las da la capacidad `coordination`,
//! pero actúan con el complemento de forja (`plugin:<id>`) que tenga el bot y con su
//! identidad (el token del complemento). `merge_pull_request` nunca es una herramienta.

use std::time::Duration;

use omabot_forge::{Forge, PullRequest, RepoRef, Review, ReviewAction};
use omabot_proto::Plugin;
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::drafts::{NewDraft, draft_notice};
use omabot_proto::DraftKind;

/// Plazo de cada llamada a la forja.
const FORGE_TIMEOUT: Duration = Duration::from_secs(30);

pub fn tools() -> Vec<Tool> {
    vec![issue_create(), pr_status()]
}

fn fail((_, message): (omabot_proto::ErrorCode, String)) -> String {
    message
}

/// Repositorio pedido o, si no, el predeterminado del complemento.
pub(crate) fn repo_for(requested: Option<String>, plugin: &Plugin) -> Result<RepoRef, String> {
    let repo = requested
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty())
        .or_else(|| plugin.config.default_repo.clone())
        .ok_or_else(|| {
            format!(
                "falta «repo» (propietario/nombre): el complemento {} no tiene repositorio por \
                 defecto",
                plugin.display_name
            )
        })?;
    repo.parse()
        .map_err(|_| format!("repositorio «{repo}»: usa el formato propietario/nombre"))
}

pub(crate) async fn with_timeout<T>(
    what: &str,
    f: impl Future<Output = omabot_forge::Result<T>>,
) -> Result<T, String> {
    match tokio::time::timeout(FORGE_TIMEOUT, f).await {
        Err(_) => Err(format!("{what}: la forja no respondió a tiempo")),
        Ok(Err(e)) => Err(format!("{what}: {e}")),
        Ok(Ok(v)) => Ok(v),
    }
}

// ───────────────────────────── issue_create ─────────────────────────────

/// Abre la issue y le pone las etiquetas (sin las vacías). Si las etiquetas fallan (p. ej. no
/// existen en Gitea), la issue queda creada y se devuelve el aviso.
pub(crate) async fn create_labeled_issue(
    forge: &dyn Forge,
    repo: &RepoRef,
    title: &str,
    body: &str,
    labels: Vec<String>,
) -> Result<(omabot_forge::Issue, Option<String>), String> {
    let labels: Vec<String> = labels
        .into_iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let mut issue = with_timeout(
        "no se pudo crear la issue",
        forge.create_issue(repo, title, body),
    )
    .await?;
    let mut warning = None;
    if !labels.is_empty() {
        match with_timeout(
            "no se pudieron poner las etiquetas",
            forge.add_labels(repo, issue.number, &labels),
        )
        .await
        {
            Ok(all) => issue.labels = all,
            Err(e) => warning = Some(e),
        }
    }
    Ok((issue, warning))
}

/// Texto o lista de puntos.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Items {
    One(String),
    Many(Vec<String>),
}

impl Items {
    pub(crate) fn into_vec(self) -> Vec<String> {
        let v = match self {
            Items::One(s) => s.lines().map(str::to_owned).collect(),
            Items::Many(v) => v,
        };
        v.into_iter()
            .map(|s| {
                s.trim()
                    .trim_start_matches("- [ ]")
                    .trim_start_matches(['-', '*'])
                    .trim()
                    .to_owned()
            })
            .filter(|s| !s.is_empty())
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueArgs {
    title: String,
    context: String,
    todo: Items,
    acceptance: Items,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    depends_on: Vec<u64>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    plugin: Option<String>,
}

/// Secciones de la plantilla de issues del equipo, en orden.
pub(crate) const ISSUE_SECTIONS: [&str; 3] = [
    "## Contexto",
    "## Qué hay que hacer",
    "## Criterios de aceptación",
];

/// Cabecera de la sección de dependencias (opcional). Sus líneas `- Depende de #N` son las que
/// lee el selector de `issue_next` (`crate::assign`).
pub(crate) const DEPENDENCIES_SECTION: &str = "## Dependencias";

/// Cuerpo de la issue según la plantilla: contexto, tareas, criterios (casillas), notas y
/// dependencias (`- Depende de #N`).
pub(crate) fn issue_body(
    context: &str,
    todo: &[String],
    acceptance: &[String],
    notes: Option<&str>,
    depends_on: &[u64],
    author: &str,
) -> String {
    let mut body = format!(
        "{}\n{}\n\n{}\n",
        ISSUE_SECTIONS[0],
        context.trim(),
        ISSUE_SECTIONS[1]
    );
    for t in todo {
        body.push_str(&format!("- {t}\n"));
    }
    body.push_str(&format!("\n{}\n", ISSUE_SECTIONS[2]));
    for a in acceptance {
        body.push_str(&format!("- [ ] {a}\n"));
    }
    if let Some(n) = notes.map(str::trim).filter(|n| !n.is_empty()) {
        body.push_str(&format!("\n## Notas\n{n}\n"));
    }
    if !depends_on.is_empty() {
        body.push_str(&format!("\n{DEPENDENCIES_SECTION}\n"));
        for n in depends_on {
            body.push_str(&format!("- Depende de #{n}\n"));
        }
    }
    body.push_str(&format!("\n<!-- creada por omaBOT ({author}) -->\n"));
    body
}

fn issue_create() -> Tool {
    Tool::new(
        "issue_create",
        "Abre una issue en la forja con tu identidad (tu complemento de forja) y la plantilla del \
         equipo: contexto, qué hay que hacer y criterios de aceptación. Añade las etiquetas \
         indicadas. Para seguirla en el tablero, crea después la tarea con task_create. Para \
         convertir una petición en varias issues enlazadas, usa plan_issues.",
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "context": {"type": "string", "description": "Por qué hace falta (Markdown)."},
                "todo": {
                    "description": "Qué hay que hacer: lista de puntos (o texto, uno por línea).",
                    "anyOf": [{"type": "array", "items": {"type": "string"}}, {"type": "string"}]
                },
                "acceptance": {
                    "description": "Criterios de aceptación comprobables (lista o texto, uno por línea).",
                    "anyOf": [{"type": "array", "items": {"type": "string"}}, {"type": "string"}]
                },
                "notes": {"type": "string", "description": "Pistas técnicas… (opcional)."},
                "depends_on": {
                    "type": "array", "items": {"type": "integer", "minimum": 1},
                    "description": "Issues de las que depende (se escriben como «- Depende de #N»)."
                },
                "labels": {"type": "array", "items": {"type": "string"}},
                "repo": {"type": "string", "description": "propietario/nombre (por defecto, el del complemento)."},
                "plugin": {"type": "string", "description": "Id del complemento de forja si tienes varios."}
            },
            "required": ["title", "context", "todo", "acceptance"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: IssueArgs = parse_args(args.clone())?;
            let title = a.title.trim().to_owned();
            if title.is_empty() || a.context.trim().is_empty() {
                return Err("la issue necesita título y contexto".into());
            }
            let (todo, acceptance) = (a.todo.into_vec(), a.acceptance.into_vec());
            if todo.is_empty() || acceptance.is_empty() {
                return Err(
                    "la plantilla pide al menos un punto en «todo» y otro en «acceptance»".into(),
                );
            }
            if a.depends_on.contains(&0) {
                return Err("los números de issue empiezan en 1".into());
            }
            let (forge, plugin) = ctx
                .hub
                .forge_for(&ctx.bot, a.plugin.as_deref())
                .await
                .map_err(fail)?;
            let repo = repo_for(a.repo, &plugin)?;
            // La tarjeta pudo esperar mientras cambiaba el complemento. La forja y el
            // repositorio de abajo ya proceden de esta misma configuración inmutable.
            ctx.hub
                .check_outflow_with_plugin(
                    &ctx.bot,
                    "issue_create",
                    &args,
                    ctx.round,
                    Some(&plugin),
                )
                .await?;
            ctx.hub
                .check_forge_destination(&ctx.bot, a.plugin.as_deref(), &plugin)?;
            let body = issue_body(
                &a.context,
                &todo,
                &acceptance,
                a.notes.as_deref(),
                &a.depends_on,
                &ctx.bot.name,
            );
            // #346: si no la ha pedido la persona (una rutina, un suceso…), queda como borrador.
            if ctx.hub.outward_draft_origin(ctx.bot.id).is_some() {
                let draft = ctx
                    .hub
                    .create_draft(
                        &ctx.bot,
                        NewDraft {
                            kind: DraftKind::Issue,
                            target: repo.to_string(),
                            title,
                            body,
                            payload: json!({
                                "repo": repo.to_string(),
                                "plugin": plugin.id,
                                "labels": a.labels,
                            }),
                        },
                    )
                    .map_err(fail)?;
                return Ok(
                    ToolOutput::text(draft_notice(&draft)).with_data(json!({ "draft": draft }))
                );
            }
            let (issue, warning) =
                create_labeled_issue(forge.as_ref(), &repo, &title, &body, a.labels).await?;
            tracing::info!(bot = %ctx.bot.id, %repo, number = issue.number, "issue creada");
            let mut text = format!("Issue #{} creada en {repo}: {}", issue.number, issue.url);
            if !issue.labels.is_empty() {
                text.push_str(&format!(" · etiquetas: {}", issue.labels.join(", ")));
            }
            if let Some(w) = &warning {
                text.push_str(&format!(". Aviso: {w}"));
            }
            Ok(ToolOutput::text(text).with_data(json!({
                "repo": repo,
                "plugin_id": plugin.id,
                "issue": issue,
                "warning": warning,
            })))
        },
    )
}

// ───────────────────────────── pr_status ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrArgs {
    number: u64,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    plugin: Option<String>,
}

fn review_label(r: &Review) -> String {
    let who = r
        .author
        .as_ref()
        .map(|a| format!("@{}", a.login))
        .unwrap_or_else(|| "alguien".into());
    let what = match r.action {
        ReviewAction::Approve => "aprobó",
        ReviewAction::RequestChanges => "pidió cambios",
        ReviewAction::Comment => "comentó",
    };
    format!("{who} {what}")
}

fn pr_summary(repo: &RepoRef, pr: &PullRequest, reviews: &[Review]) -> String {
    let state = match (pr.merged, pr.state) {
        (true, _) => "fusionado",
        (false, omabot_forge::ResourceState::Open) if pr.draft => "borrador",
        (false, omabot_forge::ResourceState::Open) => "abierto",
        (false, omabot_forge::ResourceState::Closed) => "cerrado",
    };
    let ci = pr
        .ci_status
        .map(|c| serde_json::to_value(c).unwrap_or_default())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "desconocido".into());
    let mergeable = serde_json::to_value(pr.mergeability)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let reviews = if reviews.is_empty() {
        "sin revisiones".to_owned()
    } else {
        reviews
            .iter()
            .map(review_label)
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "PR #{} de {repo} «{}» · {state} · {} → {} · SHA {} · CI: {ci} · fusión: {mergeable} · {reviews}. {}",
        pr.number, pr.title, pr.head, pr.base, pr.head_sha, pr.url
    )
}

fn pr_status() -> Tool {
    Tool::new(
        "pr_status",
        "Consulta un PR en la forja: estado, CI, revisiones, si se puede fusionar y el SHA de \
         cabecera. Solo lectura: la fusión la hace siempre una persona.",
        json!({
            "type": "object",
            "properties": {
                "number": {"type": "integer", "minimum": 1},
                "repo": {"type": "string", "description": "propietario/nombre (por defecto, el del complemento)."},
                "plugin": {"type": "string", "description": "Id del complemento de forja si tienes varios."}
            },
            "required": ["number"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: PrArgs = parse_args(args)?;
            let (forge, plugin) = ctx
                .hub
                .forge_for(&ctx.bot, a.plugin.as_deref())
                .await
                .map_err(fail)?;
            let repo = repo_for(a.repo, &plugin)?;
            let forge: &dyn Forge = forge.as_ref();
            let pr = with_timeout(
                "no se pudo leer el PR",
                forge.get_pull_request(&repo, a.number),
            )
            .await?;
            let reviews = with_timeout(
                "no se pudieron leer las revisiones",
                forge.list_reviews(&repo, a.number),
            )
            .await?;
            Ok(
                ToolOutput::text(pr_summary(&repo, &pr, &reviews)).with_data(json!({
                    "repo": repo,
                    "plugin_id": plugin.id,
                    "pull_request": pr,
                    "reviews": reviews,
                })),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use omabot_forge::{
        Account, CiStatus, ForgeError, ForgeKind, Issue, IssueFilter, MergeMethod, MergeOutcome,
        Mergeability, NewPullRequest, ResourceState,
    };
    use omabot_proto::{
        CAP_COORDINATION, PluginConfig, PluginKind, SecretString, plugin_capability,
    };

    use super::*;
    use crate::hub::Hub;
    use crate::plugins::ForgeFactory;
    use crate::tools::{err_result, ok_result};

    /// Lo que ha visto la forja falsa.
    #[derive(Default)]
    struct Seen {
        tokens: Vec<String>,
        issues: Vec<(String, String, String)>,
        labels: Vec<(u64, Vec<String>)>,
        merges: usize,
    }

    #[derive(Clone, Default)]
    struct FakeForges(Arc<Mutex<Seen>>);

    struct FakeForge(Arc<Mutex<Seen>>);

    impl ForgeFactory for FakeForges {
        fn build(
            &self,
            _: PluginKind,
            _: &PluginConfig,
            token: &str,
        ) -> omabot_forge::Result<Box<dyn Forge>> {
            self.0.lock().unwrap().tokens.push(token.to_owned());
            Ok(Box::new(FakeForge(self.0.clone())))
        }
    }

    fn account(login: &str) -> Option<Account> {
        Some(Account {
            login: login.into(),
        })
    }

    #[async_trait]
    impl Forge for FakeForge {
        fn kind(&self) -> ForgeKind {
            ForgeKind::Gitea
        }
        async fn whoami(&self) -> omabot_forge::Result<Account> {
            Ok(account("coordi-bot").unwrap())
        }
        async fn create_issue(
            &self,
            repo: &RepoRef,
            title: &str,
            body: &str,
        ) -> omabot_forge::Result<Issue> {
            let mut seen = self.0.lock().unwrap();
            seen.issues
                .push((repo.to_string(), title.to_owned(), body.to_owned()));
            Ok(Issue {
                number: 40 + seen.issues.len() as u64,
                revision: None,
                content_version: None,
                title: title.into(),
                body: Some(body.into()),
                state: ResourceState::Open,
                author: account("coordi-bot"),
                assignees: vec![],
                labels: vec![],
                url: format!("https://forja.example/{repo}/issues/41"),
            })
        }
        async fn get_issue(&self, _: &RepoRef, _: u64) -> omabot_forge::Result<Issue> {
            Err(ForgeError::NotFound)
        }
        async fn list_issues(
            &self,
            _: &RepoRef,
            _: &IssueFilter,
        ) -> omabot_forge::Result<Vec<Issue>> {
            Ok(vec![])
        }
        async fn list_issue_comments(
            &self,
            _: &RepoRef,
            _: u64,
        ) -> omabot_forge::Result<Vec<omabot_forge::IssueComment>> {
            Err(ForgeError::NotFound)
        }
        async fn comment_issue(&self, _: &RepoRef, _: u64, _: &str) -> omabot_forge::Result<()> {
            Ok(())
        }
        async fn close_issue(&self, _: &RepoRef, _: u64) -> omabot_forge::Result<Issue> {
            Err(ForgeError::NotFound)
        }
        async fn add_labels(
            &self,
            _: &RepoRef,
            number: u64,
            labels: &[String],
        ) -> omabot_forge::Result<Vec<String>> {
            if labels.iter().any(|l| l == "no-existe") {
                return Err(ForgeError::Api {
                    status: 422,
                    message: "etiqueta desconocida".into(),
                });
            }
            self.0
                .lock()
                .unwrap()
                .labels
                .push((number, labels.to_vec()));
            Ok(labels.to_vec())
        }
        async fn remove_label(&self, _: &RepoRef, _: u64, _: &str) -> omabot_forge::Result<()> {
            Ok(())
        }
        async fn assign_issue(
            &self,
            _: &RepoRef,
            _: u64,
            _: &[String],
        ) -> omabot_forge::Result<Issue> {
            Err(ForgeError::NotFound)
        }
        async fn unassign_issue(
            &self,
            _: &RepoRef,
            _: u64,
            _: &[String],
        ) -> omabot_forge::Result<Issue> {
            Err(ForgeError::NotFound)
        }
        async fn create_pull_request(
            &self,
            _: &RepoRef,
            _: &NewPullRequest,
        ) -> omabot_forge::Result<PullRequest> {
            Err(ForgeError::NotFound)
        }
        async fn get_pull_request(
            &self,
            _: &RepoRef,
            number: u64,
        ) -> omabot_forge::Result<PullRequest> {
            if number != 7 {
                return Err(ForgeError::NotFound);
            }
            Ok(PullRequest {
                number,
                title: "Soporte para Telegram".into(),
                body: None,
                state: ResourceState::Open,
                author: account("dev-bot"),
                url: "https://forja.example/equipo/proyecto/pulls/7".into(),
                head: "feat/telegram".into(),
                head_sha: "0123abcd".into(),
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
            })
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
            _: u64,
        ) -> omabot_forge::Result<PullRequest> {
            Err(ForgeError::NotFound)
        }
        async fn comment_pull_request(
            &self,
            _: &RepoRef,
            _: u64,
            _: &str,
        ) -> omabot_forge::Result<()> {
            Ok(())
        }
        async fn list_reviews(&self, _: &RepoRef, _: u64) -> omabot_forge::Result<Vec<Review>> {
            Ok(vec![
                Review {
                    id: 1,
                    action: ReviewAction::RequestChanges,
                    author: account("revi-bot"),
                    body: None,
                    url: String::new(),
                    commit_id: None,
                },
                Review {
                    id: 2,
                    action: ReviewAction::Approve,
                    author: account("revi-bot"),
                    body: Some("Bien".into()),
                    url: String::new(),
                    commit_id: None,
                },
            ])
        }
        async fn review_pull_request(
            &self,
            _: &RepoRef,
            _: u64,
            _: ReviewAction,
            _: &str,
        ) -> omabot_forge::Result<Review> {
            Err(ForgeError::NotFound)
        }
        async fn merge_pull_request(
            &self,
            _: &RepoRef,
            _: u64,
            _: &str,
            _: MergeMethod,
        ) -> omabot_forge::Result<MergeOutcome> {
            self.0.lock().unwrap().merges += 1;
            Ok(MergeOutcome::Merged)
        }
    }

    /// Hub con la forja falsa y un complemento Gitea con token y repositorio por defecto.
    async fn setup() -> (Arc<Hub>, FakeForges, String) {
        let hub = Hub::for_tests();
        let forges = FakeForges::default();
        hub.set_forge_factory(Arc::new(forges.clone()));
        let plugin = hub
            .test_save_plugin(
                PluginKind::Gitea,
                PluginConfig {
                    base_url: Some("https://forja.example".into()),
                    default_repo: Some("equipo/proyecto".into()),
                    login: None,
                },
                Some(SecretString::new("token-de-coordi")),
            )
            .await;
        (hub, forges, plugin.id)
    }

    #[tokio::test]
    async fn issue_create_asks_again_if_default_repo_changes_while_waiting() {
        let (hub, forges, plugin_id) = setup().await;
        let bot = hub.test_front();
        hub.test_set_caps(&bot, &[CAP_COORDINATION, &plugin_capability(&plugin_id)]);
        let bot = hub.test_front();
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let mut events = hub.subscribe();
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &bot,
                        "issue_create",
                        json!({
                            "title": "Prueba", "context": "Contexto",
                            "todo": "Paso", "acceptance": "Resultado"
                        }),
                    )
                    .await
            })
        };
        async fn next_question(events: &mut crate::hub::EventRx) -> omabot_proto::Question {
            loop {
                if let omabot_proto::Event::QuestionAsked { question } =
                    events.recv().await.unwrap()
                {
                    break question;
                }
            }
        }
        let first = tokio::time::timeout(Duration::from_secs(5), next_question(&mut events))
            .await
            .unwrap();
        assert!(first.question.contains("equipo/proyecto"));
        let mut stored = hub.db(|s| s.get_plugin(&plugin_id)).unwrap().unwrap();
        stored.plugin.config.default_repo = Some("otro/proyecto".into());
        hub.db(|s| s.upsert_plugin(&stored)).unwrap();
        hub.handle(omabot_proto::Request::AnswerQuestion {
            id: first.id,
            answer: "Permitir".into(),
            grant: None,
        })
        .await;
        let second = tokio::time::timeout(Duration::from_secs(5), next_question(&mut events))
            .await
            .unwrap();
        assert!(second.question.contains("otro/proyecto"));
        assert!(forges.0.lock().unwrap().issues.is_empty());
        hub.handle(omabot_proto::Request::AnswerQuestion {
            id: second.id,
            answer: "Denegar".into(),
            grant: None,
        })
        .await;
        assert!(err_result(call.await.unwrap()).contains("no ha permitido"));
        assert!(forges.0.lock().unwrap().issues.is_empty());
    }

    #[test]
    fn body_follows_the_template() {
        let body = issue_body(
            "Hace falta X.",
            &["Paso 1".into(), "Paso 2".into()],
            &["Test de X".into()],
            Some("Ver #12"),
            &[3, 4],
            "Coordi",
        );
        let mut last = 0;
        for section in ISSUE_SECTIONS {
            let at = body
                .find(section)
                .unwrap_or_else(|| panic!("falta {section}"));
            assert!(at >= last, "orden de {section}");
            last = at;
        }
        assert!(body.contains("- Paso 1\n- Paso 2\n"));
        assert!(body.contains("- [ ] Test de X\n"));
        assert!(body.contains("## Notas\nVer #12"));
        assert!(body.contains("## Dependencias\n- Depende de #3\n- Depende de #4\n"));
        assert_eq!(crate::assign::dependencies(&body), [3, 4]);
        let items = Items::One("- [ ] uno\n\n* dos\ntres".into()).into_vec();
        assert_eq!(items, ["uno", "dos", "tres"]);
    }

    #[tokio::test]
    async fn issue_create_uses_the_bots_plugin_and_template() {
        let (hub, forges, plugin_id) = setup().await;
        let coordi = hub.test_front();
        let args = json!({
            "title": "Soporte para Telegram",
            "context": "La persona quiere hablar con el equipo desde el móvil.",
            "todo": ["Canal de Telegram", "Enrutado al Coordinador"],
            "acceptance": "Test de ida y vuelta\nLa CLI lo muestra",
            "labels": ["tipo:feature", "prio:p1"],
        });

        // Sin complemento permitido: no puede.
        let e = err_result(
            hub.tools
                .call_as(&hub, &coordi, "issue_create", args.clone())
                .await,
        );
        assert!(e.contains("complemento de forja"), "{e}");
        assert!(forges.0.lock().unwrap().tokens.is_empty());

        hub.test_set_caps(&coordi, &[CAP_COORDINATION, &plugin_capability(&plugin_id)]);
        let coordi = hub.test_front();
        let (text, data) = ok_result(hub.tools.call_as(&hub, &coordi, "issue_create", args).await);
        assert!(
            text.contains("Issue #41 creada en equipo/proyecto"),
            "{text}"
        );
        assert!(text.contains("tipo:feature, prio:p1"), "{text}");
        assert_eq!(data["plugin_id"], plugin_id);
        {
            let seen = forges.0.lock().unwrap();
            assert_eq!(seen.tokens, ["token-de-coordi"]);
            let (repo, title, body) = &seen.issues[0];
            assert_eq!(
                (repo.as_str(), title.as_str()),
                ("equipo/proyecto", "Soporte para Telegram")
            );
            for section in ISSUE_SECTIONS {
                assert!(body.contains(section), "falta {section}: {body}");
            }
            assert!(
                body.contains("- [ ] Test de ida y vuelta\n- [ ] La CLI lo muestra"),
                "{body}"
            );
            assert_eq!(
                seen.labels,
                [(41, vec!["tipo:feature".to_owned(), "prio:p1".to_owned()])]
            );
        }

        // Otro repo, sin etiquetas que existan: la issue se crea igual, con aviso.
        let (text, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "issue_create",
                    json!({"title": "t", "context": "c", "todo": "a", "acceptance": "b",
                           "repo": "otro/repo", "labels": ["no-existe"]}),
                )
                .await,
        );
        assert!(
            text.contains("en otro/repo") && text.contains("Aviso"),
            "{text}"
        );
        assert!(
            data["warning"]
                .as_str()
                .unwrap()
                .contains("etiqueta desconocida")
        );

        // Faltan secciones de la plantilla.
        let e = err_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "issue_create",
                    json!({"title": "t", "context": "c", "todo": [], "acceptance": "b"}),
                )
                .await,
        );
        assert!(e.contains("plantilla"), "{e}");
        // Un complemento que no tiene permitido.
        let e = err_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "pr_status",
                    json!({"number": 7, "plugin": "otro"}),
                )
                .await,
        );
        assert!(
            e.contains("no tiene permiso para el complemento otro"),
            "{e}"
        );
    }

    /// Criterios de #346: una rutina que publica fuera crea un borrador en lugar de enviar, y
    /// enviar desde la bandeja usa exactamente el texto revisado.
    #[tokio::test]
    async fn a_routine_leaves_the_issue_as_a_draft_and_sending_uses_the_reviewed_text() {
        use omabot_proto::{AttentionKind, DraftState, ErrorCode, Reply, Request, TurnOrigin};
        let (hub, forges, plugin_id) = setup().await;
        let coordi = hub.test_front();
        hub.test_set_caps(&coordi, &[CAP_COORDINATION, &plugin_capability(&plugin_id)]);
        let coordi = hub.test_front();
        hub.fake_turn(&coordi, TurnOrigin::Routine);
        let (text, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "issue_create",
                    json!({"title": "Revisar dependencias", "context": "Lo dice la rutina.",
                           "todo": "Mirar", "acceptance": "Hecho", "labels": ["mantenimiento"]}),
                )
                .await,
        );
        assert!(text.contains("borrador"), "{text}");
        assert!(forges.0.lock().unwrap().issues.is_empty(), "no se publica");
        let id: uuid::Uuid = serde_json::from_value(data["draft"]["id"].clone()).unwrap();
        let draft = hub.db(|s| s.get_draft(id)).unwrap().unwrap();
        assert_eq!(draft.state, DraftState::Pending);
        assert_eq!(draft.origin, Some(TurnOrigin::Routine));
        assert_eq!(draft.target, "equipo/proyecto");
        assert!(draft.body.contains("Lo dice la rutina."));

        // En la bandeja, con Enviar y Descartar.
        let (items, _) = hub.attention().unwrap();
        let item = items
            .iter()
            .find(|i| i.kind == AttentionKind::Draft)
            .expect("borrador en la bandeja");
        assert_eq!(item.ref_id.as_deref(), Some(id.to_string().as_str()));
        assert!(
            item.title.contains("Revisar dependencias"),
            "{}",
            item.title
        );

        // La persona lo edita y lo envía: se publica exactamente lo revisado.
        let reviewed = "Texto revisado por la persona.\n\n- [ ] Hecho";
        let r = hub
            .handle(Request::SendDraft {
                id,
                title: "Revisar dependencias (marzo)".into(),
                body: reviewed.into(),
            })
            .await
            .0;
        let Reply::Draft { draft } = r else {
            panic!("{r:?}")
        };
        assert_eq!(draft.state, DraftState::Sent);
        assert_eq!(draft.body, reviewed);
        assert!(draft.result.as_deref().unwrap().contains("/issues/"));
        {
            let seen = forges.0.lock().unwrap();
            let (repo, title, body) = &seen.issues[0];
            assert_eq!(repo, "equipo/proyecto");
            assert_eq!(title, "Revisar dependencias (marzo)");
            assert_eq!(body, reviewed);
            assert_eq!(seen.labels[0].1, ["mantenimiento"]);
        }
        // No se envía dos veces.
        let r = hub
            .handle(Request::SendDraft {
                id,
                title: "x".into(),
                body: "y".into(),
            })
            .await
            .0;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::Conflict,
                    ..
                }
            ),
            "{r:?}"
        );
        assert!(
            !hub.attention()
                .unwrap()
                .0
                .iter()
                .any(|i| i.kind == AttentionKind::Draft)
        );

        // Descartar no publica nada.
        let (_, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "issue_create",
                    json!({"title": "Otra", "context": "c", "todo": "a", "acceptance": "b"}),
                )
                .await,
        );
        let id: uuid::Uuid = serde_json::from_value(data["draft"]["id"].clone()).unwrap();
        let r = hub.handle(Request::DiscardDraft { id }).await.0;
        assert!(
            matches!(&r, Reply::Draft { draft } if draft.state == DraftState::Discarded),
            "{r:?}"
        );
        assert_eq!(forges.0.lock().unwrap().issues.len(), 1);

        // En un turno de la persona, se publica directo.
        hub.fake_turn(&coordi, TurnOrigin::Person);
        let (text, _) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "issue_create",
                    json!({"title": "Directa", "context": "c", "todo": "a", "acceptance": "b"}),
                )
                .await,
        );
        assert!(text.contains("creada"), "{text}");
        assert_eq!(forges.0.lock().unwrap().issues.len(), 2);
    }

    #[tokio::test]
    async fn pr_status_reports_ci_reviews_and_sha_and_never_merges() {
        let (hub, forges, plugin_id) = setup().await;
        let coordi = hub.test_front();
        hub.test_set_caps(&coordi, &[CAP_COORDINATION, &plugin_capability(&plugin_id)]);
        let coordi = hub.test_front();
        let (text, data) = ok_result(
            hub.tools
                .call_as(&hub, &coordi, "pr_status", json!({"number": 7}))
                .await,
        );
        for part in [
            "PR #7 de equipo/proyecto",
            "abierto",
            "feat/telegram → main",
            "SHA 0123abcd",
            "CI: success",
            "fusión: mergeable",
            "@revi-bot pidió cambios, @revi-bot aprobó",
        ] {
            assert!(text.contains(part), "falta «{part}»: {text}");
        }
        assert_eq!(data["pull_request"]["head_sha"], "0123abcd");
        assert_eq!(data["reviews"].as_array().unwrap().len(), 2);
        let e = err_result(
            hub.tools
                .call_as(&hub, &coordi, "pr_status", json!({"number": 8}))
                .await,
        );
        assert!(e.contains("no se pudo leer el PR"), "{e}");
        assert_eq!(forges.0.lock().unwrap().merges, 0);
        // No hay herramienta de merge.
        assert!(
            hub.tools
                .registry_names()
                .iter()
                .all(|n| !n.contains("merge"))
        );
    }
}
