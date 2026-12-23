use std::fmt::Debug;

use serde_json::{Value, json};
use wiremock::{
    Mock, MockBuilder, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

use super::*;

const HEAD_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

trait Client: Forge + Debug {}

impl<T: Forge + Debug> Client for T {}

struct Fixture {
    server: MockServer,
    forge: Box<dyn Client>,
    repo: RepoRef,
    credential: String,
}

impl Fixture {
    async fn new(kind: ForgeKind) -> Self {
        let server = MockServer::start().await;
        let credential = format!("{}-{}", "simulacion-local", server.address().port());
        let forge: Box<dyn Client> = match kind {
            ForgeKind::GitHub => Box::new(
                GitHub::with_base_url(&format!("{}/api/v3/", server.uri()), &credential).unwrap(),
            ),
            ForgeKind::Gitea => {
                Box::new(Gitea::new(&format!("{}/forja/", server.uri()), &credential).unwrap())
            }
            ForgeKind::GitLab => Box::new(GitLab::new(&server.uri(), &credential).unwrap()),
        };
        assert_eq!(forge.kind(), kind);
        Self {
            server,
            forge,
            repo: "equipo/proyecto".parse().unwrap(),
            credential,
        }
    }

    fn request(&self, verb: &str, suffix: &str) -> MockBuilder {
        let (prefix, scheme) = match self.forge.kind() {
            ForgeKind::GitHub => ("/api/v3", "Bearer"),
            ForgeKind::Gitea => ("/forja/api/v1", "token"),
            ForgeKind::GitLab => ("/api/v4", ""),
        };
        let request = Mock::given(method(verb))
            .and(path(format!("{prefix}{suffix}")))
            .and(if self.forge.kind() == ForgeKind::GitLab {
                header("private-token", self.credential.clone())
            } else {
                header("authorization", format!("{scheme} {}", self.credential))
            });
        match self.forge.kind() {
            ForgeKind::GitHub => request
                .and(header("accept", "application/vnd.github+json"))
                .and(header("x-github-api-version", "2022-11-28")),
            ForgeKind::Gitea => request.and(header("accept", "application/json")),
            ForgeKind::GitLab => request.and(header("accept", "application/json")),
        }
    }

    fn repo_request(&self, verb: &str, suffix: &str) -> MockBuilder {
        self.request(verb, &format!("/repos/{}{suffix}", self.repo))
    }
}

fn issue_data(number: u64) -> Value {
    json!({
        "number": number,
        "updated_at": "2026-12-18T15:00:00Z",
        "title": "Preparar entrega",
        "body": "Detalles",
        "state": "open",
        "user": { "login": "bot-dev", "username": "bot-dev" },
        "assignees": [{ "login": "bot-dev" }],
        "labels": [{ "name": "mejora" }],
        "html_url": "https://forja.example/equipo/proyecto/issues/8",
    })
}

fn pull_data(title: &str) -> Value {
    json!({
        "number": 12,
        "title": title,
        "body": "Detalles",
        "state": "open",
        "user": { "login": "bot-dev" },
        "html_url": "https://forja.example/equipo/proyecto/pulls/12",
        "head": { "ref": "trabajo/cambio", "sha": HEAD_SHA },
        "base": { "ref": "main", "sha": "abc" },
    })
}

async fn issues(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let repo = &fixture.repo;

    fixture
        .request("GET", "/user")
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "login": "bot-dev", "username": "bot-dev" })),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(forge.whoami().await.unwrap().login, "bot-dev");
    assert!(!format!("{:?}", fixture.forge).contains(&fixture.credential));

    fixture
        .repo_request("POST", "/issues")
        .and(body_json(
            json!({ "title": "Preparar entrega", "body": "Detalles" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_data(8)))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let created = forge
        .create_issue(repo, "Preparar entrega", "Detalles")
        .await
        .unwrap();
    assert_eq!(created.number, 8);
    assert_eq!(created.author.unwrap().login, "bot-dev");
    assert_eq!(created.labels, ["mejora"]);

    fixture
        .repo_request("GET", "/issues/8")
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_data(8)))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(
        forge.get_issue(repo, 8).await.unwrap().state,
        ResourceState::Open
    );

    let mut updated = issue_data(8);
    updated["body"] = json!("Detalles\n\nCriterios");
    updated["milestone"] = json!({"id": 5, "title": "Entrega"});
    fixture
        .repo_request("PATCH", "/issues/8")
        .and(body_json(json!({ "body": "Detalles\n\nCriterios" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(updated))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let changed = forge
        .update_issue(repo, 8, Some("Detalles\n\nCriterios"))
        .await
        .unwrap();
    assert_eq!(changed.body.as_deref(), Some("Detalles\n\nCriterios"));
    assert_eq!(changed.revision.as_deref(), Some("2026-12-18T15:00:00Z"));

    let size_key = if kind == ForgeKind::GitHub {
        "per_page"
    } else {
        "limit"
    };
    for (page, response) in [
        (
            "1",
            ResponseTemplate::new(200)
                .insert_header("link", "<http://127.0.0.1:1/otra-ruta>; rel=\"next\"")
                .set_body_json(
                    json!([{"id": 31, "body": "Primero", "user": {"login": "bot-dev"}}]),
                ),
        ),
        (
            "2",
            ResponseTemplate::new(200)
                .set_body_json(json!([{"id": 32, "body": "Segundo", "user": null}])),
        ),
    ] {
        fixture
            .repo_request("GET", "/issues/8/comments")
            .and(query_param(size_key, "50"))
            .and(query_param("page", page))
            .respond_with(response)
            .expect(1)
            .mount(&fixture.server)
            .await;
    }
    let comments = forge.list_issue_comments(repo, 8).await.unwrap();
    assert_eq!(
        comments,
        [
            IssueComment {
                id: 31,
                body: "Primero".into(),
                author: Some(Account {
                    login: "bot-dev".into()
                })
            },
            IssueComment {
                id: 32,
                body: "Segundo".into(),
                author: None
            },
        ]
    );

    let mut pr_as_issue = issue_data(12);
    pr_as_issue["pull_request"] = json!({});
    let mut different_label = issue_data(11);
    different_label["labels"] = json!([{ "name": "otro" }]);
    let mut no_assignee = issue_data(10);
    no_assignee["assignees"] = Value::Null;
    let (assignee, size) = match kind {
        ForgeKind::GitHub => ("assignee", "per_page"),
        ForgeKind::Gitea => ("assigned_by", "limit"),
        ForgeKind::GitLab => unreachable!(),
    };
    for (page, response) in [
        (
            "1",
            ResponseTemplate::new(200)
                .insert_header("link", "<http://127.0.0.1:1/otra-ruta>; rel=\"next\"")
                .set_body_json(json!([pr_as_issue, different_label, no_assignee])),
        ),
        (
            "2",
            ResponseTemplate::new(200).set_body_json(json!([issue_data(8)])),
        ),
    ] {
        let mut mock = fixture
            .repo_request("GET", "/issues")
            .and(query_param("state", "open"))
            .and(query_param("labels", "mejora"))
            .and(query_param(assignee, "bot-dev"))
            .and(query_param(size, "50"))
            .and(query_param("page", page));
        if kind == ForgeKind::Gitea {
            mock = mock.and(query_param("type", "issues"));
        }
        mock.respond_with(response)
            .expect(1)
            .mount(&fixture.server)
            .await;
    }
    let filter = IssueFilter {
        state: Some(ResourceState::Open),
        labels: vec!["mejora".into()],
        assignee: Some("bot-dev".into()),
    };
    let list = forge.list_issues(repo, &filter).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].number, 8);

    fixture
        .repo_request("POST", "/issues/8/comments")
        .and(body_json(json!({ "body": "En curso" })))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&fixture.server)
        .await;
    forge.comment_issue(repo, 8, "En curso").await.unwrap();

    let mut closed = issue_data(8);
    closed["state"] = json!("closed");
    fixture
        .repo_request("PATCH", "/issues/8")
        .and(body_json(json!({ "state": "closed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(closed))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(
        forge.close_issue(repo, 8).await.unwrap().state,
        ResourceState::Closed
    );
}

#[tokio::test]
async fn github_issues() {
    issues(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_issues() {
    issues(ForgeKind::Gitea).await;
}

#[tokio::test]
async fn gitea_issue_body_patch_sends_content_version_and_surfaces_stale_version() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let mut response = issue_data(8);
    response["content_version"] = json!(12);
    fixture
        .repo_request("PATCH", "/issues/8")
        .and(body_json(
            json!({"body":"Criterios nuevos", "content_version":12}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(response))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .forge
        .update_issue_body_if_version(&fixture.repo, 8, "Criterios nuevos", 12)
        .await
        .unwrap();

    fixture
        .repo_request("PATCH", "/issues/8")
        .and(body_json(
            json!({"body":"Criterios nuevos", "content_version":11}),
        ))
        .respond_with(
            ResponseTemplate::new(409).set_body_json(json!({"message":"content version conflict"})),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;
    let error = fixture
        .forge
        .update_issue_body_if_version(&fixture.repo, 8, "Criterios nuevos", 11)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ForgeError::Conflict(_) | ForgeError::Api { status: 409, .. }
    ));
}

async fn pulls(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge = &fixture.forge;
    let repo = &fixture.repo;
    let request = NewPullRequest {
        head: "trabajo/cambio".into(),
        base: "main".into(),
        title: "Preparar entrega".into(),
        body: "Detalles".into(),
        draft: true,
    };
    let mut payload = serde_json::to_value(&request).unwrap();
    let mut created = pull_data(&request.title);
    if kind == ForgeKind::GitHub {
        created["draft"] = json!(true);
    } else {
        payload.as_object_mut().unwrap().remove("draft");
        payload["title"] = json!("WIP: Preparar entrega");
        // Las versiones antiguas de Gitea indican el borrador mediante el título.
        created["title"] = payload["title"].clone();
    }
    fixture
        .repo_request("POST", "/pulls")
        .and(body_json(payload))
        .respond_with(ResponseTemplate::new(201).set_body_json(created))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let pull = forge.create_pull_request(repo, &request).await.unwrap();
    assert_eq!(pull.number, 12);
    assert_eq!(pull.head, "trabajo/cambio");
    assert!(pull.draft);
    assert_eq!(pull.mergeability, Mergeability::Draft);
    assert_eq!(pull.ci_status, None);

    let mut detail = pull_data(&request.title);
    match kind {
        ForgeKind::GitHub => {
            detail["mergeable"] = json!(true);
            detail["mergeable_state"] = json!("behind");
        }
        ForgeKind::Gitea => detail["mergeable"] = json!(true),
        ForgeKind::GitLab => unreachable!(),
    }
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(&detail))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", &format!("/commits/{HEAD_SHA}/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "success",
            "total_count": 1,
            "statuses": [{ "context": "ci/compilar", "state": "success" }],
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    if kind == ForgeKind::GitHub {
        fixture
            .repo_request("GET", &format!("/commits/{HEAD_SHA}/check-runs"))
            .and(query_param("page", "1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", "</ruta>; rel=\"next\"")
                    .set_body_json(
                        json!({ "check_runs": [{ "status": "in_progress", "conclusion": null }] }),
                    ),
            )
            .expect(1)
            .mount(&fixture.server)
            .await;
        fixture
            .repo_request("GET", &format!("/commits/{HEAD_SHA}/check-runs"))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "check_runs": [{ "status": "completed", "conclusion": "failure" }] }),
            ))
            .expect(1)
            .mount(&fixture.server)
            .await;
    }
    let pull = forge.get_pull_request(repo, 12).await.unwrap();
    assert_eq!(pull.head_sha, HEAD_SHA);
    match kind {
        ForgeKind::GitHub => {
            assert_eq!(pull.mergeability, Mergeability::Behind);
            assert_eq!(pull.ci_status, Some(CiStatus::Failure));
        }
        ForgeKind::Gitea => {
            assert_eq!(pull.mergeability, Mergeability::Mergeable);
            assert_eq!(pull.ci_status, Some(CiStatus::Success));
        }
        ForgeKind::GitLab => unreachable!(),
    }

    let mut merged = detail;
    merged["state"] = json!("closed");
    merged["merged_at"] = json!("2026-01-01T00:00:00Z");
    fixture
        .repo_request("GET", "/pulls")
        .and(query_param("state", "closed"))
        .respond_with(ResponseTemplate::new(200).set_body_json([merged]))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let list = forge
        .list_pull_requests(repo, Some(ResourceState::Closed))
        .await
        .unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].merged);
    assert_eq!(list[0].ci_status, None);

    fixture
        .repo_request("POST", "/issues/12/comments")
        .and(body_json(json!({ "body": "Listo para revisar" })))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&fixture.server)
        .await;
    forge
        .comment_pull_request(repo, 12, "Listo para revisar")
        .await
        .unwrap();
}

/// Cuántas peticiones ha recibido la forja falsa.
async fn requests(fixture: &Fixture) -> usize {
    fixture.server.received_requests().await.unwrap().len()
}

/// Datos informativos de la tarjeta «PR listo» (#537): recuento de trabajos y si va por detrás,
/// con las respuestas `statuses` y, en GitHub, una por página de `runs` (con `Link` entre ellas).
async fn pr_extras(
    kind: ForgeKind,
    detail: Value,
    total_count: u64,
    statuses: Value,
    runs: &[Value],
) -> (PullRequest, Fixture) {
    let fixture = Fixture::new(kind).await;
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(detail))
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", &format!("/commits/{HEAD_SHA}/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "success", "total_count": total_count, "statuses": statuses,
        })))
        .mount(&fixture.server)
        .await;
    for (i, body) in runs.iter().enumerate() {
        let mut response = ResponseTemplate::new(200).set_body_json(body);
        if i + 1 < runs.len() {
            response = response.insert_header("link", "</ruta>; rel=\"next\"");
        }
        fixture
            .repo_request("GET", &format!("/commits/{HEAD_SHA}/check-runs"))
            .and(query_param("page", (i + 1).to_string()))
            .respond_with(response)
            .mount(&fixture.server)
            .await;
    }
    let pull = forge_pull(&fixture).await;
    // Los mismos GET de siempre: el PR, su estado combinado y, en GitHub, los check runs.
    assert_eq!(requests(&fixture).await, 2 + runs.len());
    (pull, fixture)
}

async fn forge_pull(fixture: &Fixture) -> PullRequest {
    fixture
        .forge
        .get_pull_request(&fixture.repo, 12)
        .await
        .unwrap()
}

#[tokio::test]
async fn gitea_counts_jobs_and_knows_if_behind_without_extra_requests() {
    let gitea = ForgeKind::Gitea;
    let statuses = json!([
        { "context": "fmt", "status": "success" },
        { "context": "tests", "status": "failure" },
        { "context": "app", "status": "pending" },
        { "context": "docs", "status": "skipped" },
        { "context": "docs", "status": "skipped" },
        { "context": "raro", "status": "otra-cosa" },
    ]);
    let mut detail = pull_data("Entrega");
    detail["merge_base"] = json!("abc");
    let (pull, fixture) = pr_extras(gitea, detail.clone(), 6, statuses, &[]).await;
    assert_eq!(
        pull.checks,
        Some(CheckCounts {
            total: 4,
            success: 1,
            pending: 1,
            failure: 1,
        })
    );
    assert_eq!(pull.skipped_names, Some(vec!["docs".into()]));
    assert_eq!(pull.skipped_names_truncated, Some(false));
    assert_eq!(pull.behind, Some(false));
    // Los commits que faltan no se piden: la comparación de Gitea los devuelve todos.
    let before = requests(&fixture).await;
    let behind = fixture
        .forge
        .commits_behind(&fixture.repo, "main", HEAD_SHA)
        .await;
    assert_eq!(behind.unwrap(), None);
    assert_eq!(requests(&fixture).await, before);

    detail["merge_base"] = json!("antigua");
    let (pull, _) = pr_extras(gitea, detail.clone(), 0, json!(null), &[]).await;
    assert_eq!(pull.behind, Some(true));
    assert_eq!(pull.checks, Some(CheckCounts::default()));
    assert_eq!(pull.skipped_names, None);
    assert_eq!(pull.skipped_names_truncated, None);

    // Parcial o ilegible: sin recuento, pero el resto del PR sigue valiendo.
    for (total, statuses) in [
        (40, json!([{ "context": "fmt", "status": "success" }])),
        (1, json!(null)),
        (1, json!({ "inesperado": true })),
    ] {
        let (pull, _) = pr_extras(gitea, pull_data("Entrega"), total, statuses, &[]).await;
        assert_eq!(pull.checks, None);
        assert_eq!(pull.behind, None);
        assert_eq!(pull.ci_status, Some(CiStatus::Success));
    }

    // `merge_base` malformado: no se sabe si va por detrás, pero el PR y su CI se leen igual.
    for odd in [json!(7), json!({ "sha": "abc" }), json!(null), json!("")] {
        let mut detail = pull_data("Entrega");
        detail["merge_base"] = odd;
        let (pull, _) = pr_extras(gitea, detail, 1, json!([{ "status": "success" }]), &[]).await;
        assert_eq!(pull.behind, None);
        assert_eq!(pull.ci_status, Some(CiStatus::Success));
    }

    // Cerrado: ya no importa.
    detail["state"] = json!("closed");
    let (pull, _) = pr_extras(gitea, detail, 0, json!([]), &[]).await;
    assert_eq!(pull.behind, None);
}

#[tokio::test]
async fn github_counts_jobs_and_compares_with_one_request() {
    let runs = json!([
        { "name": "clippy", "status": "completed", "conclusion": "success" },
        { "name": "tests", "status": "in_progress", "conclusion": null },
        { "name": "docs", "status": "completed", "conclusion": "neutral" },
    ]);
    let statuses = json!([{ "context": "externo", "state": "success" }]);
    // `base.sha` no es la punta de la base en GitHub: no se deduce nada de ella.
    let mut detail = pull_data("Entrega");
    detail["merge_base"] = json!("abc");
    let github = ForgeKind::GitHub;
    let all = json!({ "total_count": 3, "check_runs": runs.clone() });
    let pages = [all.clone()];
    let (pull, fixture) = pr_extras(github, detail, 1, statuses.clone(), &pages).await;
    assert_eq!(
        pull.checks,
        Some(CheckCounts {
            total: 3,
            success: 2,
            pending: 1,
            failure: 0,
        })
    );
    assert_eq!(pull.skipped_names, Some(vec!["docs".into()]));
    assert_eq!(pull.skipped_names_truncated, Some(false));
    assert_eq!(pull.behind, None);

    // Los recuentos se mantienen aunque falte el nombre de un check neutral.
    let runs = json!([{ "status": "completed", "conclusion": "neutral" }]);
    let (pull, _) = pr_extras(
        github,
        pull_data("Entrega"),
        0,
        json!([]),
        &[json!({ "total_count": 1, "check_runs": runs })],
    )
    .await;
    assert_eq!(
        pull.checks.as_ref().map(|c| (c.total, c.success)),
        Some((0, 0))
    );
    assert_eq!(pull.skipped_names, None);
    assert_eq!(pull.skipped_names_truncated, None);

    // Los estados combinados ausentes no eliminan el recuento: los check runs verdes se suman,
    // mientras los nombres de omitidos siguen siendo desconocidos.
    let runs = json!([{ "name": "build", "status": "completed", "conclusion": "success" }]);
    let (pull, _) = pr_extras(
        github,
        pull_data("Entrega"),
        0,
        json!(null),
        &[json!({ "total_count": 1, "check_runs": runs })],
    )
    .await;
    assert_eq!(
        pull.checks,
        Some(CheckCounts {
            total: 1,
            success: 1,
            pending: 0,
            failure: 0,
        })
    );
    assert_eq!(pull.skipped_names, None);
    assert_eq!(pull.skipped_names_truncated, None);

    fixture
        .repo_request("GET", &format!("/compare/main...{HEAD_SHA}"))
        .and(query_param("per_page", "1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "behind_by": 3, "ahead_by": 1 })),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;
    let before = requests(&fixture).await;
    let forge = &fixture.forge;
    let behind = forge.commits_behind(&fixture.repo, "main", HEAD_SHA).await;
    assert_eq!(behind.unwrap(), Some(3));
    assert_eq!(requests(&fixture).await, before + 1);
    // Sin respuesta para esa base: error, no un número inventado.
    let missing = forge.commits_behind(&fixture.repo, "otra", HEAD_SHA).await;
    assert!(matches!(missing, Err(ForgeError::NotFound)));

    // Estados de commit a medias: tampoco se cuentan solo los check runs.
    let (pull, _) = pr_extras(github, pull_data("Entrega"), 40, statuses, &[all]).await;
    assert_eq!(pull.checks, None);
    assert_eq!(pull.ci_status, Some(CiStatus::Pending));
}

/// Que no haya `Link` a otra página no demuestra que estén todos los check runs: manda el total
/// que declara el endpoint. La CI combinada, la que decide, no cambia.
#[tokio::test]
async fn github_counts_check_runs_only_when_all_have_arrived() {
    let ok = json!({ "status": "completed", "conclusion": "success" });
    let page =
        |total: Value, n: usize| json!({ "total_count": total, "check_runs": vec![ok.clone(); n] });
    for (pages, total) in [
        // Completa, en una y en dos páginas.
        (vec![page(json!(3), 3)], Some(3)),
        (vec![page(json!(5), 3), page(json!(5), 2)], Some(5)),
        // Parcial sin `Link`, en la primera o en la última página, o sin total.
        (vec![page(json!(7), 3)], None),
        (vec![page(json!(7), 3), page(json!(7), 2)], None),
        (vec![page(json!(null), 3)], None),
        (vec![json!({ "check_runs": [ok.clone()] })], None),
        // Total malformado: se pierde el recuento, no la página.
        (vec![page(json!("3"), 3)], None),
        (vec![page(json!(-3), 3)], None),
        (vec![page(json!({ "raro": 3 }), 3)], None),
        (vec![page(json!([]), 3), page(json!([]), 2)], None),
    ] {
        let github = ForgeKind::GitHub;
        let (pull, _) = pr_extras(github, pull_data("Entrega"), 0, json!([]), &pages).await;
        assert_eq!(pull.checks.map(|c| c.total), total, "{pages:?}");
        assert_eq!(pull.ci_status, Some(CiStatus::Success));
    }
}

/// #71: colaboradores del repositorio (la lista de autores de confianza por defecto).
async fn collaborators(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    fixture
        .repo_request("GET", "/collaborators")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "login": "persona", "username": "persona" },
            { "login": "bot-dev" }
        ])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let logins: Vec<String> = fixture
        .forge
        .list_collaborators(&fixture.repo)
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.login)
        .collect();
    assert_eq!(logins, ["persona", "bot-dev"]);
}

#[tokio::test]
async fn github_collaborators() {
    collaborators(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_collaborators() {
    collaborators(ForgeKind::Gitea).await;
}

#[tokio::test]
async fn github_pull_requests() {
    pulls(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_pull_requests() {
    pulls(ForgeKind::Gitea).await;
}

async fn reviews(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let approval_event = match kind {
        ForgeKind::GitHub => "APPROVE",
        ForgeKind::Gitea => "APPROVED",
        ForgeKind::GitLab => unreachable!(),
    };
    for (action, event) in [
        (ReviewAction::Approve, approval_event),
        (ReviewAction::RequestChanges, "REQUEST_CHANGES"),
        (ReviewAction::Comment, "COMMENT"),
    ] {
        fixture
            .repo_request("POST", "/pulls/12/reviews")
            .and(body_json(json!({ "event": event, "body": "Revisión" })))
            .respond_with(
                ResponseTemplate::new(if kind == ForgeKind::GitHub { 200 } else { 201 })
                    .set_body_json(json!({
                        "id": 13,
                        "user": { "login": "bot-revisor" },
                        "body": "Revisión",
                        "html_url": "https://forja.example/equipo/proyecto/pulls/12#review-13",
                    })),
            )
            .expect(1)
            .mount(&fixture.server)
            .await;
        let review = fixture
            .forge
            .review_pull_request(&fixture.repo, 12, action, "Revisión")
            .await
            .unwrap();
        assert_eq!(review.action, action);
        assert_eq!(review.author.unwrap().login, "bot-revisor");
        assert_eq!(review.body.as_deref(), Some("Revisión"));
    }
}

async fn labels_and_review_list(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let labels = vec!["tipo:feature".to_owned(), "prio:p0".to_owned()];
    // Gitea y Forgejo reciben ids: el adaptador resuelve los nombres.
    let payload = match kind {
        ForgeKind::GitHub => json!({ "labels": labels }),
        ForgeKind::Gitea => {
            mount_gitea_labels(&fixture).await;
            json!({ "labels": [2, 3] })
        }
        ForgeKind::GitLab => unreachable!(),
    };
    fixture
        .repo_request("POST", "/issues/8/labels")
        .and(body_json(payload))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 1, "name": "mejora" },
            { "id": 2, "name": "tipo:feature" },
            { "id": 3, "name": "prio:p0" },
        ])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(
        fixture
            .forge
            .add_labels(&fixture.repo, 8, &labels)
            .await
            .unwrap(),
        ["mejora", "tipo:feature", "prio:p0"]
    );

    let (changes, comment) = match kind {
        ForgeKind::GitHub => ("CHANGES_REQUESTED", "COMMENTED"),
        ForgeKind::Gitea => ("REQUEST_CHANGES", "COMMENT"),
        ForgeKind::GitLab => unreachable!(),
    };
    fixture
        .repo_request("GET", "/pulls/12/reviews")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 1, "user": { "login": "rev" }, "body": "", "state": changes,
              "html_url": "https://forja.example/r/1", "commit_id": "abc123" },
            { "id": 2, "user": { "login": "rev" }, "body": "", "state": "PENDING" },
            { "id": 3, "user": { "login": "otra" }, "body": "Nota", "state": comment },
            { "id": 4, "user": { "login": "rev" }, "body": "Bien", "state": "APPROVED" },
            { "id": 5, "user": { "login": "rev" }, "state": "DISMISSED" },
        ])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let reviews = fixture.forge.list_reviews(&fixture.repo, 12).await.unwrap();
    let summary: Vec<_> = reviews
        .iter()
        .map(|r| (r.id, r.action, r.body.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            (1, ReviewAction::RequestChanges, None),
            (3, ReviewAction::Comment, Some("Nota")),
            (4, ReviewAction::Approve, Some("Bien")),
        ]
    );
    assert_eq!(reviews[0].url, "https://forja.example/r/1");
    assert_eq!(reviews[0].commit_id.as_deref(), Some("abc123"));
    assert_eq!(reviews[1].commit_id, None);
}

/// Etiquetas de Gitea: dos del repositorio (en dos páginas) y una de la organización.
async fn mount_gitea_labels(fixture: &Fixture) {
    for (page, response) in [
        (
            "1",
            ResponseTemplate::new(200)
                .insert_header("link", "<http://127.0.0.1:1/otra>; rel=\"next\"")
                .set_body_json(
                    json!([{ "id": 1, "name": "mejora" }, { "id": 2, "name": "tipo:feature" }]),
                ),
        ),
        (
            "2",
            ResponseTemplate::new(200).set_body_json(json!([{ "id": 4, "name": "en-curso" }])),
        ),
    ] {
        fixture
            .repo_request("GET", "/labels")
            .and(query_param("page", page))
            .respond_with(response)
            .mount(&fixture.server)
            .await;
    }
    fixture
        .request("GET", "/orgs/equipo/labels")
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{ "id": 3, "name": "prio:p0" }])),
        )
        .mount(&fixture.server)
        .await;
}

async fn label_removal_and_assignees(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let repo = &fixture.repo;

    // Quitar etiquetas: por nombre en GitHub, por id en Gitea. Si no la tiene, no pasa nada.
    match kind {
        ForgeKind::GitHub => {
            fixture
                .repo_request("DELETE", "/issues/8/labels/en-curso")
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .expect(1)
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("DELETE", "/issues/8/labels/prio:p0")
                .respond_with(
                    ResponseTemplate::new(404)
                        .set_body_json(json!({"message": "Label does not exist"})),
                )
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::Gitea => {
            mount_gitea_labels(&fixture).await;
            fixture
                .repo_request("DELETE", "/issues/8/labels/4")
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("DELETE", "/issues/8/labels/3")
                .respond_with(ResponseTemplate::new(404))
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::GitLab => unreachable!(),
    }
    forge.remove_label(repo, 8, "en-curso").await.unwrap();
    forge.remove_label(repo, 8, "prio:p0").await.unwrap();
    if kind == ForgeKind::Gitea {
        // No existe en el repositorio: ni se intenta.
        forge.remove_label(repo, 8, "no-existe").await.unwrap();
        let e = forge
            .add_labels(repo, 8, &["en-curso".into(), "fantasma".into()])
            .await
            .unwrap_err();
        assert!(
            matches!(&e, ForgeError::UnknownLabels(l) if l == &["fantasma"]),
            "{e:?}"
        );
    }

    // Asignar y desasignar.
    let mut both = issue_data(8);
    both["assignees"] = json!([{ "login": "bot-dev" }, { "login": "pixel" }]);
    let mut none = issue_data(8);
    none["assignees"] = json!([]);
    match kind {
        ForgeKind::GitHub => {
            fixture
                .repo_request("POST", "/issues/8/assignees")
                .and(body_json(json!({ "assignees": ["pixel"] })))
                .respond_with(ResponseTemplate::new(201).set_body_json(both.clone()))
                .expect(1)
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("DELETE", "/issues/8/assignees")
                .and(body_json(json!({ "assignees": ["pixel", "bot-dev"] })))
                .respond_with(ResponseTemplate::new(200).set_body_json(none.clone()))
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::Gitea => {
            // Gitea sustituye la lista: se lee la issue y se manda la unión o la resta.
            fixture
                .repo_request("GET", "/issues/8")
                .respond_with(ResponseTemplate::new(200).set_body_json(issue_data(8)))
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("PATCH", "/issues/8")
                .and(body_json(json!({ "assignees": ["bot-dev", "pixel"] })))
                .respond_with(ResponseTemplate::new(201).set_body_json(both.clone()))
                .expect(1)
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("PATCH", "/issues/8")
                .and(body_json(json!({ "assignees": [] })))
                .respond_with(ResponseTemplate::new(201).set_body_json(none.clone()))
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::GitLab => unreachable!(),
    }
    let issue = forge
        .assign_issue(repo, 8, &["pixel".into()])
        .await
        .unwrap();
    assert_eq!(issue.assignees_logins(), ["bot-dev", "pixel"]);
    let issue = forge
        .unassign_issue(repo, 8, &["pixel".into(), "bot-dev".into()])
        .await
        .unwrap();
    assert!(issue.assignees.is_empty());
}

#[tokio::test]
async fn github_label_removal_and_assignees() {
    label_removal_and_assignees(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_label_removal_and_assignees() {
    label_removal_and_assignees(ForgeKind::Gitea).await;
}

/// Varias etiquetas: se piden juntas a la forja y se exigen todas en local.
async fn issues_with_several_labels(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let mut ready = issue_data(3);
    ready["labels"] = json!([{ "name": "bot-ready" }, { "name": "prio:p0" }]);
    let mut only_one = issue_data(4);
    only_one["labels"] = json!([{ "name": "bot-ready" }]);
    fixture
        .repo_request("GET", "/issues")
        .and(query_param("state", "open"))
        .and(query_param("labels", "bot-ready,prio:p0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([ready, only_one])))
        .expect(2)
        .mount(&fixture.server)
        .await;
    let filter = IssueFilter {
        state: Some(ResourceState::Open),
        labels: vec!["bot-ready".into(), "prio:p0".into(), "a,b".into()],
        assignee: None,
    };
    // «a,b» no se manda (la coma separa etiquetas) y ninguna issue la tiene.
    assert!(
        fixture
            .forge
            .list_issues(&fixture.repo, &filter)
            .await
            .unwrap()
            .is_empty()
    );
    let filter = IssueFilter {
        labels: vec!["bot-ready".into(), "prio:p0".into()],
        ..filter
    };
    let list = fixture
        .forge
        .list_issues(&fixture.repo, &filter)
        .await
        .unwrap();
    assert_eq!(list.iter().map(|i| i.number).collect::<Vec<_>>(), [3]);
    assert!(list[0].has_label("PRIO:P0"));
}

#[tokio::test]
async fn github_issues_with_several_labels() {
    issues_with_several_labels(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_issues_with_several_labels() {
    issues_with_several_labels(ForgeKind::Gitea).await;
}

#[tokio::test]
async fn github_labels_and_review_list() {
    labels_and_review_list(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_labels_and_review_list() {
    labels_and_review_list(ForgeKind::Gitea).await;
}

#[tokio::test]
async fn github_reviews() {
    reviews(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_reviews() {
    reviews(ForgeKind::Gitea).await;
}

/// Revisión entera con comentarios en línea (#51): un solo POST con el veredicto, el commit y
/// los comentarios en el formato de cada forja.
async fn review_with_inline_comments(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let comment = match kind {
        ForgeKind::GitHub => json!({
            "path": "src/lib.rs", "line": 7, "side": "RIGHT", "body": "[grave] Falta el caso vacío"
        }),
        ForgeKind::Gitea => json!({
            "path": "src/lib.rs", "new_position": 7, "old_position": 0,
            "body": "[grave] Falta el caso vacío"
        }),
        ForgeKind::GitLab => unreachable!(),
    };
    fixture
        .repo_request("POST", "/pulls/12/reviews")
        .and(body_json(json!({
            "event": "REQUEST_CHANGES",
            "body": "Dos cosas antes de fusionar.",
            "commit_id": HEAD_SHA,
            "comments": [comment],
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 21,
            "user": { "login": "bot-revisor" },
            "body": "Dos cosas antes de fusionar.",
            "state": "REQUEST_CHANGES",
            "commit_id": HEAD_SHA,
            "html_url": "https://forja.example/equipo/proyecto/pulls/12#review-21",
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let review = fixture
        .forge
        .submit_review(
            &fixture.repo,
            12,
            &NewReview {
                action: ReviewAction::RequestChanges,
                body: "Dos cosas antes de fusionar.".into(),
                comments: vec![NewReviewComment {
                    path: "src/lib.rs".into(),
                    line: 7,
                    body: "[grave] Falta el caso vacío".into(),
                }],
                commit_id: Some(HEAD_SHA.into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(review.id, 21);
    assert_eq!(review.action, ReviewAction::RequestChanges);
    assert_eq!(review.commit_id.as_deref(), Some(HEAD_SHA));
    assert_eq!(review.author.unwrap().login, "bot-revisor");
}

#[tokio::test]
async fn github_review_with_inline_comments() {
    review_with_inline_comments(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_review_with_inline_comments() {
    review_with_inline_comments(ForgeKind::Gitea).await;
}

#[test]
fn inline_comments_fold_into_the_body() {
    let review = NewReview {
        action: ReviewAction::Comment,
        body: "Resumen.\n".into(),
        comments: vec![NewReviewComment {
            path: "a.rs".into(),
            line: 3,
            body: " Sobra el clone ".into(),
        }],
        commit_id: None,
    };
    assert_eq!(
        review.body_with_comments(),
        "Resumen.\n\n- `a.rs:3`: Sobra el clone\n"
    );
    let plain = NewReview {
        comments: vec![],
        ..review
    };
    assert_eq!(plain.body_with_comments(), "Resumen.\n");
}

async fn merge(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let (verb, payload, response) = match kind {
        ForgeKind::GitHub => (
            "PUT",
            json!({ "sha": HEAD_SHA, "merge_method": "squash" }),
            ResponseTemplate::new(200).set_body_json(json!({ "merged": true })),
        ),
        ForgeKind::Gitea => (
            "POST",
            json!({ "Do": "squash", "head_commit_id": HEAD_SHA }),
            ResponseTemplate::new(204),
        ),
        ForgeKind::GitLab => unreachable!(),
    };
    fixture
        .repo_request(verb, "/pulls/12/merge")
        .and(body_json(&payload))
        .respond_with(response)
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture
            .forge
            .merge_pull_request(&fixture.repo, 12, "", MergeMethod::Squash)
            .await,
        Err(ForgeError::MissingHeadSha)
    ));
    assert_eq!(
        fixture
            .forge
            .merge_pull_request(&fixture.repo, 12, HEAD_SHA, MergeMethod::Squash)
            .await
            .unwrap(),
        MergeOutcome::Merged
    );

    fixture
        .repo_request(verb, "/pulls/13/merge")
        .and(body_json(payload))
        .respond_with(
            ResponseTemplate::new(409).set_body_json(json!({ "message": "Cambió la cabecera" })),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture.forge.merge_pull_request(&fixture.repo, 13, HEAD_SHA, MergeMethod::Squash).await,
        Err(ForgeError::Conflict(message)) if message == "la forja no pudo completar la solicitud; comprueba la configuración y vuelve a intentarlo"
    ));
}

#[tokio::test]
async fn github_merge() {
    merge(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_merge() {
    merge(ForgeKind::Gitea).await;
}

/// Gitea reciente fusiona y responde 200 (sin cuerpo útil): eso es fusionado, no un error.
#[tokio::test]
async fn gitea_merge_answering_ok_is_merged() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    fixture
        .repo_request("POST", "/pulls/14/merge")
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(
        fixture
            .forge
            .merge_pull_request(&fixture.repo, 14, HEAD_SHA, MergeMethod::Merge)
            .await
            .unwrap(),
        MergeOutcome::Merged
    );
}

async fn errors(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    fixture
        .request("GET", "/user")
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture.forge.whoami().await,
        Err(ForgeError::Unauthorized)
    ));

    fixture
        .repo_request("GET", "/issues/1")
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture.forge.get_issue(&fixture.repo, 1).await,
        Err(ForgeError::NotFound)
    ));

    fixture
        .repo_request("GET", "/issues/2")
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "message": format!("credencial rechazada: {}", fixture.credential),
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture.forge.get_issue(&fixture.repo, 2).await,
        Err(ForgeError::Api { status: 422, message }) if message == "la solicitud no es válida; revisa los datos y los permisos del token"
    ));

    fixture
        .repo_request("GET", "/issues/4")
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": format!("permiso denegado; Authorization: Bearer {}", fixture.credential),
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let error = fixture.forge.get_issue(&fixture.repo, 4).await.unwrap_err();
    let visible = error.to_string();
    assert!(visible.contains("permisos insuficientes"));
    assert!(!visible.contains(&fixture.credential));
    assert!(!visible.contains("Authorization"));
    assert!(matches!(error, ForgeError::Api { status: 403, .. }));

    fixture
        .repo_request("GET", "/issues/5")
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": format!("rate limit exceeded; token={}", fixture.credential),
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let error = fixture.forge.get_issue(&fixture.repo, 5).await.unwrap_err();
    assert!(matches!(error, ForgeError::RateLimited { .. }));
    assert!(!error.to_string().contains(&fixture.credential));

    let status = if kind == ForgeKind::GitHub { 403 } else { 429 };
    fixture
        .repo_request("GET", "/issues/3")
        .respond_with(ResponseTemplate::new(status).insert_header("retry-after", "20"))
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert!(matches!(
        fixture.forge.get_issue(&fixture.repo, 3).await,
        Err(ForgeError::RateLimited {
            retry_after: Some(20)
        })
    ));
}

#[tokio::test]
async fn github_errors() {
    errors(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_errors() {
    errors(ForgeKind::Gitea).await;
}

#[test]
fn repository_reference_serialization() {
    let repo: RepoRef = serde_json::from_str("\"equipo/proyecto\"").unwrap();
    assert_eq!(repo.owner(), "equipo");
    assert_eq!(repo.name(), "proyecto");
    assert_eq!(serde_json::to_string(&repo).unwrap(), "\"equipo/proyecto\"");
    for invalid in ["equipo", "equipo/../otro", "./proyecto", "equipo/"] {
        assert!(invalid.parse::<RepoRef>().is_err());
    }
}

/// Token de Gitea sin `read:organization`: las etiquetas de la organización dan 403 y se
/// sigue solo con las del repositorio.
#[tokio::test]
async fn gitea_labels_without_org_permission() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    fixture
        .repo_request("GET", "/labels")
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{ "id": 4, "name": "en-curso" }])),
        )
        .mount(&fixture.server)
        .await;
    fixture
        .request("GET", "/orgs/equipo/labels")
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": "token does not have at least one of required scope(s), required=[read:organization]"
        })))
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("POST", "/issues/8/labels")
        .and(body_json(json!({ "labels": [4] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    forge
        .add_labels(&fixture.repo, 8, &["en-curso".to_string()])
        .await
        .unwrap();
}

#[tokio::test]
async fn github_marks_draft_ready_with_graphql() {
    let fixture = Fixture::new(ForgeKind::GitHub).await;
    let mut draft = pull_data("Preparar entrega");
    draft["draft"] = json!(true);
    draft["node_id"] = json!("PR_nodo12");
    let mut ready = draft.clone();
    ready["draft"] = json!(false);
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(draft))
        .up_to_n_times(1)
        .expect(1)
        .mount(&fixture.server)
        .await;
    // GitHub Enterprise Server: la raíz REST es /api/v3 y GraphQL va en /api/graphql.
    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .and(header(
            "authorization",
            format!("Bearer {}", fixture.credential),
        ))
        .and(wiremock::matchers::body_partial_json(
            json!({ "variables": { "id": "PR_nodo12" } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "markPullRequestReadyForReview": { "pullRequest": { "isDraft": false } } }
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(ready))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let pull = fixture
        .forge
        .mark_pull_request_ready(&fixture.repo, 12)
        .await
        .unwrap();
    assert!(!pull.draft);
    assert_ne!(pull.mergeability, Mergeability::Draft);
}

#[tokio::test]
async fn github_graphql_errors_are_reported() {
    let fixture = Fixture::new(ForgeKind::GitHub).await;
    let mut draft = pull_data("Preparar entrega");
    draft["draft"] = json!(true);
    draft["node_id"] = json!("PR_nodo12");
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(draft))
        .mount(&fixture.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{ "message": "Resource not accessible by integration" }]
        })))
        .mount(&fixture.server)
        .await;
    let err = fixture
        .forge
        .mark_pull_request_ready(&fixture.repo, 12)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Resource not accessible"), "{err}");
}

#[tokio::test]
async fn gitea_marks_draft_ready_by_dropping_wip() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(pull_data("WIP:  Preparar entrega")))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("PATCH", "/pulls/12")
        .and(body_json(json!({ "title": "Preparar entrega" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pull_data("Preparar entrega")))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let pull = fixture
        .forge
        .mark_pull_request_ready(&fixture.repo, 12)
        .await
        .unwrap();
    assert!(!pull.draft);
    assert_eq!(pull.title, "Preparar entrega");
}

#[tokio::test]
async fn managed_promotion_does_not_mutate_a_changed_head() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let original = pull_data("WIP: Preparar entrega");
    let mut changed = original.clone();
    changed["head"]["sha"] = json!("nueva-cabecera");
    fixture
        .repo_request("GET", "/pulls")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([original])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(changed))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let observed = fixture
        .forge
        .list_pull_requests(&fixture.repo, None)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(observed.draft);
    assert!(matches!(
        fixture
            .forge
            .change_managed_draft(&fixture.repo, &observed)
            .await
            .unwrap(),
        DraftChange::Stale
    ));
}

#[tokio::test]
async fn managed_promotion_does_not_patch_changed_metadata() {
    for (title, edited_title) in [
        ("WIP: Preparar entrega", "WIP: Título corregido"),
        ("Preparar entrega", "Título corregido"),
    ] {
        for (field, value) in [
            ("/title", edited_title),
            ("/body", "Descripción corregida"),
            ("/base/ref", "otra-base"),
        ] {
            changed_metadata_does_not_patch(title, field, value).await;
        }
    }
}

async fn changed_metadata_does_not_patch(title: &str, field: &str, value: &str) {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let original = pull_data(title);
    let mut changed = original.clone();
    *changed.pointer_mut(field).unwrap() = json!(value);
    fixture
        .repo_request("GET", "/pulls")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([original])))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/pulls/12")
        .respond_with(ResponseTemplate::new(200).set_body_json(changed))
        .expect(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("PATCH", "/pulls/12")
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&fixture.server)
        .await;
    let observed = fixture
        .forge
        .list_pull_requests(&fixture.repo, None)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let result = fixture
        .forge
        .change_managed_draft(&fixture.repo, &observed)
        .await
        .unwrap();
    assert!(matches!(result, DraftChange::Stale), "cambio de {field}");
}

#[tokio::test]
async fn managed_promotion_patches_only_the_title_once_in_either_direction() {
    for (title, next) in [
        ("WIP: Preparar entrega", "Preparar entrega"),
        ("Preparar entrega", "WIP: Preparar entrega"),
    ] {
        let fixture = Fixture::new(ForgeKind::Gitea).await;
        fixture
            .repo_request("GET", "/pulls")
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([pull_data(title)])))
            .expect(1)
            .mount(&fixture.server)
            .await;
        fixture
            .repo_request("GET", "/pulls/12")
            .respond_with(ResponseTemplate::new(200).set_body_json(pull_data(title)))
            .expect(1)
            .mount(&fixture.server)
            .await;
        fixture
            .repo_request("PATCH", "/pulls/12")
            .and(body_json(json!({"title": next})))
            .respond_with(ResponseTemplate::new(200).set_body_json(pull_data(next)))
            .expect(1)
            .mount(&fixture.server)
            .await;
        let observed = fixture
            .forge
            .list_pull_requests(&fixture.repo, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let changed = fixture
            .forge
            .change_managed_draft(&fixture.repo, &observed)
            .await
            .unwrap();
        assert!(matches!(changed, DraftChange::Applied(pr) if pr.title == next));
    }
}

#[tokio::test]
async fn pr_updates_only_send_title_and_body_and_keep_draft() {
    for kind in [ForgeKind::Gitea, ForgeKind::GitHub] {
        let fixture = Fixture::new(kind).await;
        let want = if kind == ForgeKind::Gitea {
            "WIP: Título nuevo"
        } else {
            "Título nuevo"
        };
        let mut response = pull_data(want);
        if kind == ForgeKind::GitHub {
            response["draft"] = json!(true);
        }
        response["body"] = json!("Descripción nueva");
        fixture
            .repo_request("PATCH", "/pulls/12")
            .and(body_json(
                json!({"title": want, "body": "Descripción nueva"}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(response))
            .expect(1)
            .mount(&fixture.server)
            .await;
        let title = if kind == ForgeKind::Gitea {
            "[WIP] WIP: Título nuevo"
        } else {
            want
        };
        let pr = fixture
            .forge
            .update_pull_request(
                &fixture.repo,
                12,
                Some(title),
                Some("Descripción nueva"),
                true,
            )
            .await
            .unwrap();
        assert!(pr.draft);
        assert_eq!(pr.title, want);
        assert_eq!(pr.body.as_deref(), Some("Descripción nueva"));
    }
}

#[tokio::test]
async fn ready_pull_requests_are_left_alone() {
    for kind in [ForgeKind::GitHub, ForgeKind::Gitea] {
        let fixture = Fixture::new(kind).await;
        fixture
            .repo_request("GET", "/pulls/12")
            .respond_with(ResponseTemplate::new(200).set_body_json(pull_data("Preparar entrega")))
            .expect(1)
            .mount(&fixture.server)
            .await;
        let pull = fixture
            .forge
            .mark_pull_request_ready(&fixture.repo, 12)
            .await
            .unwrap();
        assert!(!pull.draft);
    }
}

#[test]
fn wip_prefixes_are_stripped() {
    assert_eq!(adapter::strip_wip("[WIP] Algo"), Some("Algo".into()));
    assert_eq!(adapter::strip_wip(" wip: Algo"), Some("Algo".into()));
    assert_eq!(adapter::strip_wip("Algo WIP:"), None);
}

#[test]
fn log_tail_keeps_the_last_clean_lines() {
    let log = "2026-12-03T18:37:29.0440464Z \u{1b}[31merror\u{1b}[0m: uno\n\n\
               2026-12-03T18:37:29.0440464Z dos\r\ntres\n";
    assert_eq!(log_tail(log, 150), "error: uno\ndos\ntres");
    assert_eq!(log_tail(log, 2), "dos\ntres");
    assert_eq!(log_tail("", 5), "");
}

#[test]
fn gitea_job_ids_come_from_the_status_url() {
    use crate::adapter::gitea_job_id;
    assert_eq!(
        gitea_job_id("https://forja.example/equipo/proyecto/actions/runs/65/jobs/79"),
        Some(79)
    );
    assert_eq!(gitea_job_id("/a/b/actions/runs/1/jobs/2/"), Some(2));
    assert_eq!(gitea_job_id("https://ci.example/build/3"), None);
    assert_eq!(gitea_job_id("/a/b/actions/runs/1/jobs/x"), None);
}

async fn checks(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let repo = &fixture.repo;
    let state_key = match kind {
        ForgeKind::GitHub => "state",
        ForgeKind::Gitea => "status",
        ForgeKind::GitLab => unreachable!(),
    };
    fixture
        .repo_request("GET", &format!("/commits/{HEAD_SHA}/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "failure",
            "total_count": 3,
            "statuses": [
                { "context": "CI / tests", state_key: "failure",
                  "target_url": "/equipo/proyecto/actions/runs/65/jobs/79" },
                { "context": "CI / fmt", state_key: "success", "target_url": "" },
                { "context": "externo", state_key: "pending",
                  "target_url": "https://ci.example/build/3" },
            ],
        })))
        .expect(1)
        .mount(&fixture.server)
        .await;
    if kind == ForgeKind::GitHub {
        fixture
            .repo_request("GET", &format!("/commits/{HEAD_SHA}/check-runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "check_runs": [
                { "id": 501, "name": "clippy", "status": "completed", "conclusion": "failure",
                  "html_url": "https://github.example/run/501", "app": { "slug": "github-actions" } },
                { "id": 502, "name": "otra app", "status": "completed", "conclusion": "timed_out",
                  "details_url": "https://ci.example/502", "app": { "slug": "otra" } },
                { "id": 503, "name": "docs", "status": "completed", "conclusion": "skipped" },
            ] })))
            .expect(1)
            .mount(&fixture.server)
            .await;
    }
    let checks = forge.list_checks(repo, HEAD_SHA).await.unwrap();
    let base = fixture.server.uri();
    let tests = &checks[0];
    assert_eq!(tests.name, "CI / tests");
    assert_eq!(tests.state, CheckState::Failure);
    assert_eq!(
        tests.url.as_deref(),
        Some(format!("{base}/equipo/proyecto/actions/runs/65/jobs/79").as_str())
    );
    assert_eq!(checks[1].state, CheckState::Success);
    assert_eq!(checks[1].url, None);
    assert_eq!(checks[2].state, CheckState::Pending);
    assert_eq!(checks[2].job_id, None);
    match kind {
        ForgeKind::Gitea => {
            assert_eq!(tests.job_id, Some(79));
            assert_eq!(checks.len(), 3);
        }
        ForgeKind::GitHub => {
            assert_eq!(tests.job_id, None);
            let summary: Vec<_> = checks[3..]
                .iter()
                .map(|c| (c.name.as_str(), c.state, c.job_id))
                .collect();
            assert_eq!(
                summary,
                [
                    ("clippy", CheckState::Failure, Some(501)),
                    ("otra app", CheckState::Failure, None),
                    ("docs", CheckState::Skipped, None),
                ]
            );
        }
        ForgeKind::GitLab => unreachable!(),
    }
    assert!(forge.list_checks(repo, "").await.unwrap().is_empty());
}

#[tokio::test]
async fn github_checks() {
    checks(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_checks() {
    checks(ForgeKind::Gitea).await;
}

fn long_log() -> String {
    (1..=400)
        .map(|i| format!("2026-12-03T18:37:29.0440464Z línea {i}\n"))
        .collect()
}

#[tokio::test]
async fn github_log_tail_follows_the_redirect() {
    let fixture = Fixture::new(ForgeKind::GitHub).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let blob = format!("{}/blob/log-501", fixture.server.uri());
    fixture
        .repo_request("GET", "/actions/jobs/501/logs")
        .respond_with(ResponseTemplate::new(302).insert_header("location", blob.as_str()))
        .expect(1)
        .mount(&fixture.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/blob/log-501"))
        .respond_with(ResponseTemplate::new(200).set_body_string(long_log()))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let check = Check {
        name: "clippy".into(),
        state: CheckState::Failure,
        url: None,
        job_id: Some(501),
    };
    let tail = forge
        .check_log_tail(&fixture.repo, &check, 150)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tail.lines().count(), 150);
    assert!(
        tail.starts_with("línea 251\n") && tail.ends_with("línea 400"),
        "{tail}"
    );

    // Sin job no se pide nada; un log que ya no existe es `None`.
    let none = Check {
        job_id: None,
        ..check.clone()
    };
    assert_eq!(
        forge
            .check_log_tail(&fixture.repo, &none, 150)
            .await
            .unwrap(),
        None
    );
    fixture
        .repo_request("GET", "/actions/jobs/9/logs")
        .respond_with(ResponseTemplate::new(410))
        .mount(&fixture.server)
        .await;
    let gone = Check {
        job_id: Some(9),
        ..check
    };
    assert_eq!(
        forge
            .check_log_tail(&fixture.repo, &gone, 150)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn github_log_redirect_to_plain_http_elsewhere_is_refused() {
    let fixture = Fixture::new(ForgeKind::GitHub).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    fixture
        .repo_request("GET", "/actions/jobs/7/logs")
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://otro.invalid/log"),
        )
        .expect(1)
        .mount(&fixture.server)
        .await;
    let check = Check {
        name: "x".into(),
        state: CheckState::Failure,
        url: None,
        job_id: Some(7),
    };
    assert_eq!(
        forge
            .check_log_tail(&fixture.repo, &check, 10)
            .await
            .unwrap(),
        None
    );
}

/// Dos servicios en el mismo servidor: la credencial solo va al de la API (#625).
#[tokio::test]
async fn log_redirect_only_authorizes_inside_the_api() {
    let server = MockServer::start().await;
    let forge = GitHub::with_base_url(&format!("{}/api/v3", server.uri()), "ficticio").unwrap();
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    for (job, target, authorized) in [
        (1_u64, "/api/v3/blob/1", true),
        (2, "/otro/2", false),
        (3, "/api/v3bis/3", false),
        (4, "/api/v3/../../otro/4", false),
        // Rutas que un proxy y el servicio pueden entender de otra forma.
        (5, "/api/v3/..%2F..%2Fotro/5", false),
        (6, "/api/v3/..%252F..%252Fotro/6", false),
        (7, "/api/v3/%252e%252e/%252e%252e/otro/7", false),
        (8, "/api/v3/..%5C..%5Cotro/8", false),
        (9, "/api/v3/..;/..;/otro/9", false),
        (10, "/api/v3//otro/10", false),
        (11, "/api/v3/..%c0%af..%c0%afotro/11", false),
        (12, "/api/v3/%62lob/12", false),
        (13, "/api%2Fv3/blob/13", false),
        // La consulta no cambia de servicio.
        (
            14,
            "/api/v3/repos/equipo/mi-proyecto_2.x/14?firma=a%2Fb",
            true,
        ),
    ] {
        server.reset().await;
        let logs = format!("/api/v3/repos/equipo/proyecto/actions/jobs/{job}/logs");
        Mock::given(path(logs.as_str()))
            .respond_with(ResponseTemplate::new(302).insert_header("location", target))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("línea\n"))
            .mount(&server)
            .await;
        let check = Check {
            name: "x".into(),
            state: CheckState::Failure,
            url: None,
            job_id: Some(job),
        };
        let tail = forge.check_log_tail(&repo, &check, 10).await.unwrap();
        assert!(tail.is_some(), "{target}");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2, "{target}");
        assert!(requests[0].headers.contains_key("authorization"));
        assert_eq!(
            requests[1].headers.contains_key("authorization"),
            authorized,
            "{target}"
        );
    }
}

#[tokio::test]
async fn gitea_credentials_follow_the_api_under_a_subpath() {
    let server = MockServer::start().await;
    Mock::given(path("/forja/api/v1/user"))
        .and(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "equipo"})))
        .expect(2)
        .mount(&server)
        .await;
    for suffix in ["/forja", "/forja/api/v1/"] {
        let forge = Gitea::new(&format!("{}{suffix}", server.uri()), "ficticio").unwrap();
        forge.whoami().await.unwrap();
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.headers.contains_key("authorization"))
    );
}

#[tokio::test]
async fn log_redirect_does_not_follow_a_second_redirect_to_another_service() {
    let server = MockServer::start().await;
    let forge = GitHub::with_base_url(&format!("{}/api/v3", server.uri()), "ficticio").unwrap();
    let repo = "equipo/proyecto".parse().unwrap();
    for (source, target) in [
        (
            "/api/v3/repos/equipo/proyecto/actions/jobs/1/logs",
            "/api/v3/temporal",
        ),
        ("/api/v3/temporal", "/otro-servicio"),
    ] {
        Mock::given(path(source))
            .respond_with(ResponseTemplate::new(302).insert_header("location", target))
            .mount(&server)
            .await;
    }
    Mock::given(path("/otro-servicio"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let check = Check {
        name: "x".into(),
        state: CheckState::Failure,
        url: None,
        job_id: Some(1),
    };
    assert!(forge.check_log_tail(&repo, &check, 10).await.is_err());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].url.path(), "/api/v3/temporal");
    assert!(requests[1].headers.contains_key("authorization"));
}

#[tokio::test]
async fn gitea_log_tail_checks_the_job_first() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let url = format!(
        "{}/equipo/proyecto/actions/runs/65/jobs/79",
        fixture.server.uri()
    );
    fixture
        .repo_request("GET", "/actions/jobs/79")
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "id": 79, "html_url": url })),
        )
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/actions/jobs/79/logs")
        .respond_with(ResponseTemplate::new(200).set_body_string(long_log()))
        .expect(1)
        .mount(&fixture.server)
        .await;
    let check = Check {
        name: "CI / tests".into(),
        state: CheckState::Failure,
        url: Some(url.clone()),
        job_id: Some(79),
    };
    let tail = forge
        .check_log_tail(&fixture.repo, &check, 3)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tail, "línea 398\nlínea 399\nlínea 400");

    // El id de la URL es de otro job (Gitea antiguo, que pone el índice): no se lee.
    let other = Check {
        url: Some(format!(
            "{}/equipo/proyecto/actions/runs/3/jobs/79",
            fixture.server.uri()
        )),
        ..check
    };
    assert_eq!(
        forge
            .check_log_tail(&fixture.repo, &other, 3)
            .await
            .unwrap(),
        None
    );
}

async fn review_comments(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    match kind {
        ForgeKind::GitHub => {
            fixture
                .repo_request("GET", "/pulls/12/comments")
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    { "id": 31, "pull_request_review_id": 3, "path": "src/b.rs", "line": null,
                      "position": null, "body": "Viejo", "user": { "login": "rev" },
                      "commit_id": "abc", "html_url": "https://forja.example/c/31" },
                    { "id": 30, "pull_request_review_id": 3, "path": "src/a.rs", "line": 7,
                      "position": 4, "body": "Renombra esto", "user": { "login": "rev" },
                      "commit_id": HEAD_SHA, "html_url": "https://forja.example/c/30",
                      "in_reply_to_id": 29 },
                ])))
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::Gitea => {
            fixture
                .repo_request("GET", "/pulls/12/reviews")
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    { "id": 3, "state": "REQUEST_CHANGES", "comments_count": 2 },
                    { "id": 4, "state": "APPROVED", "comments_count": 0 },
                ])))
                .expect(1)
                .mount(&fixture.server)
                .await;
            fixture
                .repo_request("GET", "/pulls/12/reviews/3/comments")
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    { "id": 31, "path": "src/b.rs", "position": 0, "original_position": 2,
                      "body": "Viejo", "user": { "login": "rev" }, "commit_id": "abc",
                      "html_url": "https://forja.example/c/31",
                      "resolver": { "login": "persona" } },
                    { "id": 30, "path": "src/a.rs", "position": 7, "original_position": 0,
                      "body": "Renombra esto", "user": { "login": "rev" },
                      "commit_id": HEAD_SHA, "html_url": "https://forja.example/c/30",
                      "resolver": null },
                ])))
                .expect(1)
                .mount(&fixture.server)
                .await;
        }
        ForgeKind::GitLab => unreachable!(),
    }
    let comments = forge.list_review_comments(&fixture.repo, 12).await.unwrap();
    assert_eq!(comments.len(), 2);
    let first = &comments[0];
    assert_eq!(
        (
            first.id,
            first.path.as_str(),
            first.line,
            first.body.as_str()
        ),
        (30, "src/a.rs", Some(7), "Renombra esto")
    );
    assert_eq!(first.review_id, Some(3));
    assert_eq!(first.author.as_ref().map(|a| a.login.as_str()), Some("rev"));
    assert_eq!(first.commit_id.as_deref(), Some(HEAD_SHA));
    assert!(!first.resolved && !first.outdated);
    let second = &comments[1];
    match kind {
        ForgeKind::GitHub => {
            assert_eq!(first.in_reply_to, Some(29));
            assert!(second.outdated && !second.resolved);
            assert_eq!(second.line, None);
        }
        ForgeKind::Gitea => {
            assert!(second.resolved && !second.outdated);
            assert_eq!(second.line, Some(2));
        }
        ForgeKind::GitLab => unreachable!(),
    }
}

#[tokio::test]
async fn github_review_comments() {
    review_comments(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_review_comments() {
    review_comments(ForgeKind::Gitea).await;
}

/// Peticiones condicionales (#390): la segunda lectura sin cambios manda el validador, recibe
/// 304 y devuelve lo guardado; si la forja dice que ha cambiado, se usa lo nuevo.
async fn conditional_requests(kind: ForgeKind) {
    let fixture = Fixture::new(kind).await;
    let forge: &dyn Forge = fixture.forge.as_ref();
    let repo = &fixture.repo;
    let before = cache_stats();

    // ETag: 200 con validador, después 304.
    fixture
        .repo_request("GET", "/issues/8")
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .up_to_n_times(1)
        .expect(1)
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/issues/8")
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v1\"")
                .set_body_json(issue_data(8)),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&fixture.server)
        .await;
    let first = forge.get_issue(repo, 8).await.unwrap();
    let second = forge.get_issue(repo, 8).await.unwrap();
    assert_eq!(first.title, "Preparar entrega");
    assert_eq!(second.title, first.title);
    assert_eq!(second.number, 8);

    // Ha cambiado: 200 con otro ETag y otro cuerpo; el siguiente pregunta por el nuevo.
    let mut changed = issue_data(8);
    changed["title"] = json!("Entrega revisada");
    fixture
        .repo_request("GET", "/issues/8")
        .and(header("if-none-match", "\"v1\""))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v2\"")
                .set_body_json(changed),
        )
        .up_to_n_times(1)
        .expect(1)
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/issues/8")
        .and(header("if-none-match", "\"v2\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(
        forge.get_issue(repo, 8).await.unwrap().title,
        "Entrega revisada"
    );
    assert_eq!(
        forge.get_issue(repo, 8).await.unwrap().title,
        "Entrega revisada"
    );

    // Last-Modified sin ETag: se pregunta con If-Modified-Since.
    let date = "Wed, 02 Dec 2026 10:00:00 GMT";
    fixture
        .repo_request("GET", "/issues/9")
        // `header` parte el valor por las comas de la fecha: se compara entero.
        .and(move |request: &wiremock::Request| {
            request
                .headers
                .get("if-modified-since")
                .is_some_and(|v| v.as_bytes() == date.as_bytes())
        })
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .with_priority(1)
        .mount(&fixture.server)
        .await;
    fixture
        .repo_request("GET", "/issues/9")
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("last-modified", date)
                .set_body_json(issue_data(9)),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&fixture.server)
        .await;
    assert_eq!(forge.get_issue(repo, 9).await.unwrap().number, 9);
    assert_eq!(forge.get_issue(repo, 9).await.unwrap().number, 9);

    // Listas paginadas: el 304 no trae `Link`, la página siguiente sale de lo guardado.
    for (page, etag, body) in [
        ("1", "\"p1\"", json!([{ "login": "persona" }])),
        ("2", "\"p2\"", json!([{ "login": "bot-dev" }])),
    ] {
        fixture
            .repo_request("GET", "/collaborators")
            .and(query_param("page", page))
            .and(header("if-none-match", etag))
            .respond_with(ResponseTemplate::new(304))
            .expect(1)
            .with_priority(1)
            .mount(&fixture.server)
            .await;
        let mut first = ResponseTemplate::new(200)
            .insert_header("etag", etag)
            .set_body_json(body);
        if page == "1" {
            first = first.insert_header("link", "<http://127.0.0.1:1/otra>; rel=\"next\"");
        }
        fixture
            .repo_request("GET", "/collaborators")
            .and(query_param("page", page))
            .respond_with(first)
            .up_to_n_times(1)
            .expect(1)
            .mount(&fixture.server)
            .await;
    }
    for _ in 0..2 {
        let logins: Vec<String> = forge
            .list_collaborators(repo)
            .await
            .unwrap()
            .into_iter()
            .map(|a| a.login)
            .collect();
        assert_eq!(logins, ["persona", "bot-dev"]);
    }

    // Una escritura no se hace condicional ni pasa por la caché.
    fixture
        .repo_request("POST", "/issues/8/comments")
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&fixture.server)
        .await;
    forge.comment_issue(repo, 8, "Visto").await.unwrap();

    let after = cache_stats();
    // Otros tests corren a la vez y comparten la caché del proceso: como mínimo, los nuestros.
    assert!(after.not_modified >= before.not_modified + 5);
    assert!(after.conditional >= before.conditional + 6);
    fixture.server.verify().await;
}

#[tokio::test]
async fn github_conditional_requests() {
    conditional_requests(ForgeKind::GitHub).await;
}

#[tokio::test]
async fn gitea_conditional_requests() {
    conditional_requests(ForgeKind::Gitea).await;
}

/// Un token distinto no reutiliza lo guardado con otro: la segunda forja no manda validador.
#[tokio::test]
async fn conditional_cache_is_per_token() {
    let server = MockServer::start().await;
    let one = Gitea::new(&server.uri(), concat!("uno-", "simulado")).unwrap();
    let two = Gitea::new(&server.uri(), concat!("dos-", "simulado")).unwrap();
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/equipo/proyecto/issues/8"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(0)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/equipo/proyecto/issues/8"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v1\"")
                .set_body_json(issue_data(8)),
        )
        .expect(2)
        .mount(&server)
        .await;
    one.get_issue(&repo, 8).await.unwrap();
    two.get_issue(&repo, 8).await.unwrap();
}

#[test]
fn gitea_required_check_names_decodes_protection_without_network() {
    let cases = [
        (json!({"protected": false}), Some(vec![])),
        (
            json!({"protected": true, "enable_status_check": false}),
            Some(vec![]),
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["Prueba aislada", "Rust", "Prueba aislada"]
            }),
            Some(vec!["Prueba aislada".to_owned(), "Rust".to_owned()]),
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": []
            }),
            None,
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/[ab]"]
            }),
            None,
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/*"]
            }),
            None,
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["Rust", "ci/[ab]"]
            }),
            None,
        ),
        (json!({}), None),
        (json!({"protected": "false"}), None),
        (json!({"protected": true}), None),
        (json!({"protected": true, "enable_status_check": 0}), None),
        (
            json!({"protected": true, "enable_status_check": true}),
            None,
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": "ci/build"
            }),
            None,
        ),
        (
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/build", 7]
            }),
            None,
        ),
    ];

    for (response, expected) in cases {
        assert_eq!(
            super::adapter::gitea_required_check_names(&response),
            expected
        );
    }

    for metacharacter in ['*', '?', '[', ']', '{', '}', '\\'] {
        let response = json!({
            "protected": true,
            "enable_status_check": true,
            "status_check_contexts": [format!("ci/{metacharacter}")]
        });
        assert_eq!(
            super::adapter::gitea_required_check_names(&response),
            None,
            "metacarácter: {metacharacter}"
        );
    }
}

#[tokio::test]
async fn gitea_required_ci_checks_uses_branch_endpoint_and_validates_protection() {
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    let cases = [
        ("sin proteger", json!({"protected": false}), Some(vec![])),
        (
            "protección sin controles",
            json!({"protected": true, "enable_status_check": false}),
            Some(vec![]),
        ),
        (
            "controles habilitados",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["Prueba aislada", "Rust", "Prueba aislada"]
            }),
            Some(vec!["Prueba aislada".to_owned(), "Rust".to_owned()]),
        ),
        (
            "controles habilitados sin contextos",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": []
            }),
            None,
        ),
        (
            "contexto con clase glob",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/[ab]"]
            }),
            None,
        ),
        (
            "contexto con comodín glob",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/*"]
            }),
            None,
        ),
        ("protección ausente", json!({}), None),
        ("protección inválida", json!({"protected": "false"}), None),
        (
            "opción de controles ausente",
            json!({"protected": true}),
            None,
        ),
        (
            "opción de controles inválida",
            json!({"protected": true, "enable_status_check": 0}),
            None,
        ),
        (
            "lista ausente",
            json!({"protected": true, "enable_status_check": true}),
            None,
        ),
        (
            "lista inválida",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": "ci/build"
            }),
            None,
        ),
        (
            "elemento inválido",
            json!({
                "protected": true,
                "enable_status_check": true,
                "status_check_contexts": ["ci/build", 7]
            }),
            None,
        ),
    ];

    for (index, (case, body, expected)) in cases.into_iter().enumerate() {
        let fixture = Fixture::new(ForgeKind::Gitea).await;
        let branch = if index == 0 { "release/v1" } else { "main" };
        let encoded_branch = branch.replace('/', "%2F");
        fixture
            .repo_request("GET", &format!("/branches/{encoded_branch}"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&fixture.server)
            .await;

        let actual = fixture
            .forge
            .required_ci_checks(&repo, branch)
            .await
            .unwrap();
        assert_eq!(actual, expected, "caso: {case}");
        fixture.server.verify().await;
    }
}

#[tokio::test]
async fn gitea_required_ci_checks_maps_expected_http_errors_to_unknown() {
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    for status in [401, 403, 404] {
        let fixture = Fixture::new(ForgeKind::Gitea).await;
        fixture
            .repo_request("GET", "/branches/main")
            .respond_with(ResponseTemplate::new(status))
            .expect(1)
            .mount(&fixture.server)
            .await;
        assert_eq!(
            fixture
                .forge
                .required_ci_checks(&repo, "main")
                .await
                .unwrap(),
            None,
            "estado HTTP: {status}"
        );
        fixture.server.verify().await;
    }
}

#[tokio::test]
async fn gitea_required_ci_checks_propagates_other_http_errors() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    fixture
        .repo_request("GET", "/branches/main")
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.forge.required_ci_checks(&repo, "main").await,
        Err(ForgeError::Api { status: 500, .. })
    ));
    fixture.server.verify().await;
}

#[tokio::test]
async fn gitea_required_ci_checks_propagates_non_json_responses() {
    let fixture = Fixture::new(ForgeKind::Gitea).await;
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    fixture
        .repo_request("GET", "/branches/main")
        .respond_with(ResponseTemplate::new(200).set_body_string("not-json"))
        .expect(1)
        .mount(&fixture.server)
        .await;

    assert!(matches!(
        fixture.forge.required_ci_checks(&repo, "main").await,
        Err(ForgeError::Api { status: 200, .. })
    ));
    fixture.server.verify().await;
}

#[tokio::test]
async fn gitea_required_ci_checks_propagates_connection_failures() {
    let forge = Gitea::new("http://127.0.0.1:1", "token-simulado").unwrap();
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();

    assert!(matches!(
        forge.required_ci_checks(&repo, "main").await,
        Err(ForgeError::Transport(_))
    ));
}

#[tokio::test]
async fn review_diff_uses_the_authenticated_api_of_each_forge() {
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1 @@\n+Hola\n";
    for kind in [ForgeKind::Gitea, ForgeKind::GitHub, ForgeKind::GitLab] {
        let f = Fixture::new(kind).await;
        let mock = match kind {
            ForgeKind::Gitea => f.repo_request("GET", "/pulls/7.diff"),
            ForgeKind::GitHub => Mock::given(method("GET"))
                .and(path("/api/v3/repos/equipo/proyecto/pulls/7"))
                .and(header("authorization", format!("Bearer {}", f.credential)))
                .and(header("accept", "application/vnd.github.diff")),
            ForgeKind::GitLab => f.request(
                "GET",
                "/projects/equipo%2Fproyecto/merge_requests/7/raw_diffs",
            ),
        };
        mock.respond_with(ResponseTemplate::new(200).set_body_string(patch))
            .expect(1)
            .mount(&f.server)
            .await;
        assert_eq!(f.forge.pull_request_diff(&f.repo, 7).await.unwrap(), patch);
    }
}

#[tokio::test]
async fn review_diff_rejects_redirects_invalid_bodies_and_oversized_patches() {
    let f = Fixture::new(ForgeKind::Gitea).await;
    let other = MockServer::start().await;
    for (number, response) in [
        (
            1,
            ResponseTemplate::new(302).insert_header("location", other.uri().as_str()),
        ),
        (
            2,
            ResponseTemplate::new(200).set_body_string("<html>MARCADOR</html>"),
        ),
        (
            3,
            ResponseTemplate::new(200)
                .set_body_string(format!("diff --git a/a b/a\n{}", "x".repeat(512 * 1024))),
        ),
    ] {
        f.repo_request("GET", &format!("/pulls/{number}.diff"))
            .respond_with(response)
            .expect(1)
            .mount(&f.server)
            .await;
        let error = f
            .forge
            .pull_request_diff(&f.repo, number)
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("MARCADOR"));
    }
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn gitlab_v4_reads_recorded_issue_response() {
    let server = MockServer::start().await;
    let forge = GitLab::new(&server.uri(), "token-ficticio").unwrap();
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/equipo%2Fproyecto/issues/17"))
        .and(header("private-token", "token-ficticio"))
        .and(header("accept", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iid": 17,
            "title": "Incidencia grabada",
            "description": "Respuesta local de prueba",
            "state": "opened",
            "author": { "id": 3, "username": "cuenta-ficticia" },
            "assignees": [],
            "labels": ["prioridad::alta"],
            "web_url": "https://gitlab.invalid/equipo/proyecto/-/issues/17"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let issue = forge.get_issue(&repo, 17).await.unwrap();
    assert_eq!(issue.number, 17);
    assert_eq!(issue.state, ResourceState::Open);
    assert_eq!(issue.author.unwrap().login, "cuenta-ficticia");
    assert_eq!(issue.labels, ["prioridad::alta"]);
    server.verify().await;
}

#[tokio::test]
async fn gitlab_v4_creates_merge_request_and_merges_with_expected_sha() {
    let server = MockServer::start().await;
    let forge = GitLab::new(&server.uri(), "token-ficticio").unwrap();
    let repo: RepoRef = "equipo/proyecto".parse().unwrap();
    let recorded_mr = json!({
        "iid": 9,
        "title": "Cambio grabado",
        "description": "Respuesta local de prueba",
        "state": "opened",
        "author": { "id": 3, "username": "cuenta-ficticia" },
        "web_url": "https://gitlab.invalid/equipo/proyecto/-/merge_requests/9",
        "source_branch": "feature",
        "target_branch": "main",
        "sha": HEAD_SHA,
        "draft": true,
        "mergeable": true
    });
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/equipo%2Fproyecto/merge_requests"))
        .and(body_json(json!({
            "source_branch": "feature",
            "target_branch": "main",
            "title": "Cambio grabado",
            "description": "Respuesta local de prueba",
            "draft": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(recorded_mr))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/api/v4/projects/equipo%2Fproyecto/merge_requests/9/merge",
        ))
        .and(body_json(json!({ "sha": HEAD_SHA, "squash": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "merged" })))
        .expect(1)
        .mount(&server)
        .await;

    let mr = forge
        .create_pull_request(
            &repo,
            &NewPullRequest {
                head: "feature".into(),
                base: "main".into(),
                title: "Cambio grabado".into(),
                body: "Respuesta local de prueba".into(),
                draft: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(mr.number, 9);
    assert_eq!(mr.head_sha, HEAD_SHA);
    assert_eq!(mr.base, "main");
    assert!(mr.draft);
    assert_eq!(
        forge
            .merge_pull_request(&repo, 9, HEAD_SHA, MergeMethod::Squash)
            .await
            .unwrap(),
        MergeOutcome::Merged
    );
    server.verify().await;
}
