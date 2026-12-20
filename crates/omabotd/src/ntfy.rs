//! Avisos móviles opcionales por ntfy. El mensaje es deliberadamente genérico: no incluye
//! pregunta, tarea, bot, repositorio, identificadores ni enlaces.

use std::time::Duration;

const SERVER_ENV: &str = "OMABOT_NTFY_SERVER";
const TOPIC_ENV: &str = "OMABOT_NTFY_TOPIC";

#[derive(Clone, Debug)]
struct Settings {
    server: String,
    topic: String,
}

impl Settings {
    fn from_env() -> Option<Self> {
        let server = std::env::var(SERVER_ENV).ok()?;
        let topic = std::env::var(TOPIC_ENV).ok()?;
        let server = server.trim().trim_end_matches('/');
        let topic = topic.trim();
        let url = reqwest::Url::parse(server).ok()?;
        if !Self::valid_server(&url) || !Self::valid_topic(topic) {
            tracing::warn!("configuración ntfy inválida; se omiten avisos móviles");
            return None;
        }
        Some(Self {
            server: server.to_owned(),
            topic: topic.to_owned(),
        })
    }

    fn valid_topic(topic: &str) -> bool {
        !topic.is_empty()
            && topic.len() <= 128
            && topic
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }

    fn valid_server(url: &reqwest::Url) -> bool {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
    }
}

#[derive(Clone, Copy)]
enum Notice {
    Approval,
    PullRequest,
}

impl Notice {
    fn text(self) -> &'static str {
        match self {
            Self::Approval => "Hay una aprobación pendiente en omaBOT.",
            Self::PullRequest => "Hay un PR listo en omaBOT.",
        }
    }
}

fn notify(notice: Notice) {
    let Some(settings) = Settings::from_env() else {
        return;
    };
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            if let Err(error) = send(&settings, notice).await {
                tracing::warn!("no se pudo enviar aviso ntfy: {error}");
            }
        });
    }
}

pub(crate) fn approval_pending() {
    notify(Notice::Approval);
}

pub(crate) fn pull_request_ready() {
    notify(Notice::PullRequest);
}

async fn send(settings: &Settings, notice: Notice) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .connect_timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.without_url().to_string())?;
    let url = format!("{}/{}", settings.server, settings.topic);
    client
        .post(url)
        .header("Title", "omaBOT")
        .body(notice.text())
        .send()
        .await
        .map_err(|error| error.without_url().to_string())?
        .error_for_status()
        .map_err(|error| error.without_url().to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        Mock, MockServer,
        matchers::{body_string, method, path},
    };

    #[tokio::test]
    async fn publica_texto_generico_sin_datos_de_la_aprobacion_ni_del_pr() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/avisos"))
            .and(body_string("Hay una aprobación pendiente en omaBOT."))
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/avisos"))
            .and(body_string("Hay un PR listo en omaBOT."))
            .respond_with(wiremock::ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let settings = Settings {
            server: server.uri(),
            topic: "avisos".into(),
        };
        send(&settings, Notice::Approval).await.unwrap();
        send(&settings, Notice::PullRequest).await.unwrap();
        server.verify().await;
    }

    #[test]
    fn acepta_temas_simples_y_rechaza_rutas_o_vacios() {
        assert!(Settings::valid_topic("mi-tema_1"));
        assert!(!Settings::valid_topic("../secreto"));
        assert!(!Settings::valid_topic(""));
    }

    #[test]
    fn rechaza_servidores_con_credenciales_o_parametros_de_consulta() {
        for server in [
            "https://usuario:secreto@ntfy.example",
            "https://usuario@ntfy.example",
            "https://ntfy.example?token=secreto",
            "https://ntfy.example/?auth=secreto",
        ] {
            let url = reqwest::Url::parse(server).unwrap();
            assert!(!Settings::valid_server(&url), "servidor aceptado: {server}");
        }
        let safe = reqwest::Url::parse("https://ntfy.example").unwrap();
        assert!(Settings::valid_server(&safe));
    }
}
