//! Complementos: integraciones que el daemon configura y que los bots pueden tener permitidas.
//!
//! De momento hay dos tipos, ambos de forja (crate `omabot-forge`): `github` (github.com o
//! GitHub Enterprise) y `gitea` (Gitea/Forgejo). Aquí solo se valida la configuración y se
//! prueba la conexión (`whoami`). Los bots usan la forja con las herramientas `issue_create`
//! y `pr_status` (ver `crate::tools::forge`), con el complemento que tengan permitido.
//! `merge_pull_request` queda fuera de cualquier herramienta de bot: solo humano.

use std::time::Duration;

use omabot_forge::{Forge, ForgeError, GitHub, Gitea, RepoRef};
use omabot_proto::{ConnectionTest, PluginConfig, PluginKind};

use crate::engines::{api_destination, validate_base_url};

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Nombre del secreto con la credencial de una forja.
pub const TOKEN: &str = "token";

pub fn default_name(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Github => "GitHub",
        PluginKind::Gitea => "Gitea",
    }
}

/// Normaliza y valida la configuración no secreta.
pub fn validate_config(kind: PluginKind, mut config: PluginConfig) -> Result<PluginConfig, String> {
    config.base_url = config
        .base_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|u| validate_base_url(&u))
        .transpose()?;
    if kind == PluginKind::Gitea && config.base_url.is_none() {
        return Err("Gitea necesita la URL de la instancia".into());
    }
    config.default_repo = config
        .default_repo
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty());
    if let Some(repo) = &config.default_repo {
        repo.parse::<RepoRef>()
            .map_err(|_| format!("repositorio «{repo}»: usa el formato propietario/nombre"))?;
    }
    config.login = config
        .login
        .map(|l| l.trim().trim_start_matches('@').to_owned())
        .filter(|l| !l.is_empty());
    if let Some(login) = &config.login
        && !login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "cuenta «{login}»: solo letras, números, «-», «_» y «.»"
        ));
    }
    Ok(config)
}

/// ¿Van a la misma API las dos configuraciones? Si no, la credencial de una no vale para la
/// otra (#625). No cuentan mayúsculas del servidor, el puerto por defecto, la barra final ni
/// escribir o no lo que el adaptador ya pone (`api.github.com`, `/api/v1`). El tipo y el
/// resto de la ruta sí: detrás puede haber otro servicio. Ante la duda, no es el mismo.
pub fn same_destination(
    (kind, config): (PluginKind, &PluginConfig),
    (other_kind, other): (PluginKind, &PluginConfig),
) -> bool {
    destination_identity(kind, config).is_some()
        && destination_identity(kind, config) == destination_identity(other_kind, other)
}

/// Identidad normalizada de destino que se persiste junto a la observación de CI.
pub(crate) fn destination_identity(kind: PluginKind, config: &PluginConfig) -> Option<String> {
    let (origin, path) = destination(kind, config)?;
    Some(format!("{}|{origin}|{path}", kind.as_str()))
}

fn destination(kind: PluginKind, config: &PluginConfig) -> Option<(String, String)> {
    let url = match (kind, config.base_url.as_deref()) {
        (_, Some(url)) => url,
        (PluginKind::Github, None) => "https://api.github.com",
        (PluginKind::Gitea, None) => return None,
    };
    api_destination(url, (kind == PluginKind::Gitea).then_some("/api/v1"))
}

/// Construye el adaptador de forja de un complemento. Detrás de un trait para poder simular
/// la forja en los tests (ver [`crate::hub::Hub::set_forge_factory`]).
pub trait ForgeFactory: Send + Sync {
    fn build(
        &self,
        kind: PluginKind,
        config: &PluginConfig,
        token: &str,
    ) -> omabot_forge::Result<Box<dyn Forge>>;
}

/// La de verdad: GitHub o Gitea por HTTP.
pub struct HttpForges;

impl ForgeFactory for HttpForges {
    fn build(
        &self,
        kind: PluginKind,
        config: &PluginConfig,
        token: &str,
    ) -> omabot_forge::Result<Box<dyn Forge>> {
        build_forge(kind, config, token)
    }
}

pub(crate) fn build_forge(
    kind: PluginKind,
    config: &PluginConfig,
    token: &str,
) -> omabot_forge::Result<Box<dyn Forge>> {
    Ok(match (kind, config.base_url.as_deref()) {
        (PluginKind::Github, None) => Box::new(GitHub::new(token)?),
        (PluginKind::Github, Some(url)) => Box::new(GitHub::with_base_url(url, token)?),
        (PluginKind::Gitea, url) => Box::new(Gitea::new(url.unwrap_or_default(), token)?),
    })
}

/// «Probar conexión»: pregunta a la forja quién es el dueño del token. Lo que responde la forja
/// se enseña y la cuenta se guarda, así que se tapa el token si lo repite.
pub async fn test(kind: PluginKind, config: &PluginConfig, credential: &str) -> ConnectionTest {
    let mut result = probe(kind, config, credential).await;
    if !credential.is_empty() {
        let mark = crate::redact::MARK;
        result.detail = result.detail.replace(credential, mark);
        result.identity = result.identity.map(|who| who.replace(credential, mark));
    }
    result
}

async fn probe(kind: PluginKind, config: &PluginConfig, token: &str) -> ConnectionTest {
    let fail = |detail: String| ConnectionTest {
        ok: false,
        detail,
        identity: None,
        models: Vec::new(),
    };
    let forge = match build_forge(kind, config, token) {
        Ok(f) => f,
        Err(e) => return fail(e.to_string()),
    };
    match tokio::time::timeout(TEST_TIMEOUT, forge.whoami()).await {
        Err(_) => fail("la forja no respondió a tiempo".into()),
        // Token válido pero sin permiso para leer el usuario (en Gitea, `read:user`): basta
        // con que pueda leer el repositorio por defecto.
        Ok(Err(ForgeError::Api {
            status: 403,
            message,
        })) => {
            let Some(repo) = config.default_repo.as_deref() else {
                return fail(format!(
                    "el token no puede leer el usuario ({message}). Indica un repositorio por \
                     defecto para probar el acceso a él, o añade el permiso read:user"
                ));
            };
            let check = async {
                let repo: RepoRef = repo.parse()?;
                forge.check_repo_access(&repo).await
            };
            match tokio::time::timeout(TEST_TIMEOUT, check).await {
                Err(_) => fail("la forja no respondió a tiempo".into()),
                Ok(Err(ForgeError::NotFound)) => fail(format!(
                    "el token es válido, pero no ve el repositorio {repo}: revisa el nombre o \
                     que la cuenta del token tenga acceso"
                )),
                Ok(Err(e)) => fail(e.to_string()),
                Ok(Ok(())) => ConnectionTest {
                    ok: true,
                    detail: match config.login.as_deref() {
                        Some(login) => format!(
                            "Acceso correcto a {repo} (el token no tiene read:user; las issues \
                             se asignarán a @{login})"
                        ),
                        None => format!(
                            "Acceso correcto a {repo} (el token no tiene read:user; indica la \
                             cuenta para que se asignen las issues)"
                        ),
                    },
                    identity: None,
                    models: Vec::new(),
                },
            }
        }
        Ok(Err(e)) => fail(e.to_string()),
        Ok(Ok(account)) => ConnectionTest {
            ok: true,
            detail: format!("Conectado como @{}", account.login),
            identity: Some(account.login),
            models: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn config_validation() {
        let c = validate_config(
            PluginKind::Github,
            PluginConfig {
                base_url: Some("  ".into()),
                default_repo: Some(" duena/repo ".into()),
                login: Some(" @cuenta-bot ".into()),
            },
        )
        .unwrap();
        assert_eq!(c.base_url, None);
        assert_eq!(c.default_repo.as_deref(), Some("duena/repo"));
        assert_eq!(c.login.as_deref(), Some("cuenta-bot"));
        let blank = PluginConfig {
            login: Some("  ".into()),
            ..PluginConfig::default()
        };
        assert_eq!(
            validate_config(PluginKind::Github, blank).unwrap().login,
            None
        );
        let bad = PluginConfig {
            login: Some("dos palabras".into()),
            ..PluginConfig::default()
        };
        assert!(validate_config(PluginKind::Github, bad).is_err());
        assert!(
            validate_config(
                PluginKind::Github,
                PluginConfig {
                    default_repo: Some("sin-barra".into()),
                    ..PluginConfig::default()
                },
            )
            .is_err()
        );
        assert!(validate_config(PluginKind::Gitea, PluginConfig::default()).is_err());
    }

    #[test]
    fn destinations_are_compared_normalized() {
        use PluginKind::{Gitea, Github};
        let same = |a: (PluginKind, Option<&str>), b: (PluginKind, Option<&str>)| {
            let config = |url: Option<&str>| PluginConfig {
                base_url: url.map(Into::into),
                ..PluginConfig::default()
            };
            let equal = same_destination((a.0, &config(a.1)), (b.0, &config(b.1)));
            assert_eq!(
                equal,
                same_destination((b.0, &config(b.1)), (a.0, &config(a.1))),
                "{a:?} {b:?}"
            );
            equal
        };
        let base = (Gitea, Some("https://forja.example"));
        let subpath = (Gitea, Some("https://forja.example/equipo"));
        assert!(same(
            subpath,
            (Gitea, Some("https://forja.example/equipo/api/v1/"))
        ));
        assert!(!same(subpath, base));
        assert!(!same(
            subpath,
            (Gitea, Some("https://forja.example/otro/api/v1"))
        ));
        for url in [
            "https://forja.example",
            "https://forja.example/",
            "HTTPS://Forja.Example",
            "https://forja.example:443",
            "https://forja.example/api/v1",
        ] {
            assert!(same(base, (Gitea, Some(url))), "{url}");
        }
        for url in [
            "http://forja.example",
            "https://forja.example:8443",
            "https://otra.example",
            "https://forja.example.otra.example",
            "https://forja.example/subruta",
            "https://forja.example/API/v1",
            "nada",
        ] {
            assert!(!same(base, (Gitea, Some(url))), "{url}");
        }
        assert!(!same(base, (Github, base.1)), "otro tipo");
        assert!(!same((Gitea, None), (Gitea, None)), "sin destino");
        assert!(same(
            (Github, None),
            (Github, Some("https://api.github.com/"))
        ));
        assert!(!same((Github, None), (Github, Some("https://github.com"))));
    }

    #[tokio::test]
    async fn whoami_on_github_enterprise() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/user"))
            .and(header("authorization", "Bearer token-de-prueba"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "login": "omabot-dev"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let config = PluginConfig {
            base_url: Some(format!("{}/api/v3", server.uri())),
            ..PluginConfig::default()
        };
        let r = test(PluginKind::Github, &config, "token-de-prueba").await;
        assert!(r.ok, "{r:?}");
        assert_eq!(r.identity.as_deref(), Some("omabot-dev"));
    }

    #[tokio::test]
    async fn rejected_token() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let config = PluginConfig {
            base_url: Some(server.uri()),
            ..PluginConfig::default()
        };
        let r = test(PluginKind::Gitea, &config, "malo").await;
        assert!(!r.ok);
        assert_eq!(r.identity, None);
    }

    /// Token de Gitea con `write:repository` y `write:issue` pero sin `read:user`: la prueba
    /// pasa si puede leer el repositorio por defecto.
    #[tokio::test]
    async fn gitea_token_without_read_user_checks_the_repo() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/user"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "message": "token does not have at least one of required scope(s), required=[read:user]"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/repos/duena/repo"))
            .and(header("authorization", "token token-de-prueba"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(2)
            .mount(&server)
            .await;
        let mut config = PluginConfig {
            base_url: Some(server.uri()),
            default_repo: Some("duena/repo".into()),
            login: None,
        };
        let r = test(PluginKind::Gitea, &config, "token-de-prueba").await;
        assert!(r.ok, "{r:?}");
        assert!(r.detail.contains("duena/repo"), "{r:?}");
        // Con la cuenta configurada, la prueba dice a quién se asignarán las issues.
        config.login = Some("cuenta-bot".into());
        let r = test(PluginKind::Gitea, &config, "token-de-prueba").await;
        assert!(r.ok && r.detail.contains("@cuenta-bot"), "{r:?}");

        // Sin repositorio por defecto, el fallo explica qué hacer.
        config.default_repo = None;
        let r = test(PluginKind::Gitea, &config, "token-de-prueba").await;
        assert!(!r.ok);
        assert!(r.detail.contains("read:user"), "{r:?}");
    }
}
