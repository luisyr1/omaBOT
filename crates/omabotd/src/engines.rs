//! Catálogo de motores para las UIs: lo que detecta `omabot_engines::detect_engines` (guardado
//! en memoria hasta que se pide refrescar) más la configuración de cada motor de API y el
//! resultado de su última prueba de conexión.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_engines::{AcpConfig, EngineInfo, EngineKind, detect_engines, probe_slow_engine};
use omabot_proto::{
    ConnectionTest, EngineEntry, EngineInstallHint, EngineStatus, ModelEntry, now_ms,
};
use omabot_store::EngineConfig;
use reqwest::Url;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderValue};

/// Plazo de una prueba de conexión.
const TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Motores de API que el daemon sabe configurar: id, nombre, URL por defecto, ¿necesita clave?
/// Las URL coinciden con las de `omabot_engines::build_engine`.
pub const API_ENGINES: [(&str, &str, Option<&str>, bool); 6] = [
    ("ollama", "Ollama", Some("http://localhost:11434/v1"), false),
    (
        "lm-studio",
        "LM Studio",
        Some("http://localhost:1234/v1"),
        false,
    ),
    ("openai-compat", "Compatible con OpenAI", None, false),
    (
        "openrouter",
        "OpenRouter",
        Some("https://openrouter.ai/api/v1"),
        true,
    ),
    ("openai", "OpenAI", Some("https://api.openai.com/v1"), true),
    ("xai", "xAI API", Some("https://api.x.ai/v1"), true),
];

pub fn api_engine(id: &str) -> Option<(&'static str, Option<&'static str>, bool)> {
    API_ENGINES
        .iter()
        .find(|e| e.0 == id)
        .map(|e| (e.1, e.2, e.3))
}

/// Comprueba una URL base de API: HTTP(S), con host y sin credenciales, consulta ni fragmento.
pub fn validate_base_url(url: &str) -> Result<String, String> {
    // Sin repetir lo escrito: una URL mal formada también puede llevar credenciales (#625).
    let parsed =
        Url::parse(url.trim()).map_err(|_| "URL no válida: usa http(s)://host/…".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("la URL debe ser http(s)://host/… sin usuario, consulta ni fragmento".into());
    }
    Ok(url.trim().trim_end_matches('/').to_owned())
}

/// Motores y sondeo deben usar el mismo prefijo. No reinterpretamos bases ambiguas
/// antiguas: podrían pertenecer a un servicio distinto en el mismo servidor.
pub(crate) fn validate_engine_base_url(url: &str) -> Result<String, String> {
    validate_base_url(url)?;
    let parsed = Url::parse(url.trim()).map_err(|_| "URL de motor no válida".to_owned())?;
    if parsed.path().contains("//") || url.contains('\\') {
        return Err("la ruta de la URL del motor contiene separadores ambiguos".into());
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

/// El mismo origen y la misma ruta de API. Solo se quita un sufijo si lo añade el adaptador.
pub(crate) fn api_destination(url: &str, adapter_suffix: Option<&str>) -> Option<(String, String)> {
    let url = Url::parse(url).ok()?;
    let path = url.path().trim_end_matches('/');
    let path = adapter_suffix
        .and_then(|suffix| path.strip_suffix(suffix))
        .unwrap_or(path);
    Some((url.origin().ascii_serialization(), path.to_owned()))
}

pub(crate) fn same_api_destination(before: Option<&str>, after: Option<&str>) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(a), Some(b)) => matches!(
            (validate_engine_base_url(a), validate_engine_base_url(b)),
            (Ok(a), Ok(b)) if api_destination(&a, None) == api_destination(&b, None)
        ),
        _ => false,
    }
}

/// Resultado guardado de la última prueba de un motor (solo en memoria).
#[derive(Debug, Clone)]
struct Tested {
    ok: bool,
    detail: String,
    models: Vec<ModelEntry>,
}

type Detected = Option<(i64, Vec<EngineInfo>)>;

pub struct Catalog {
    claude_program: PathBuf,
    acp: Option<AcpConfig>,
    detected: Arc<tokio::sync::Mutex<Detected>>,
    /// Motores que no contestaron a tiempo y se están volviendo a comprobar.
    checking: Arc<Mutex<HashSet<String>>>,
    tested: Mutex<HashMap<String, Tested>>,
}

impl Catalog {
    pub fn new(claude_program: PathBuf, acp: Option<AcpConfig>) -> Self {
        Self {
            claude_program,
            acp,
            detected: Default::default(),
            checking: Default::default(),
            tested: Default::default(),
        }
    }

    /// Detección guardada, o una nueva si no hay o se pide `refresh`.
    pub async fn detected(&self, refresh: bool) -> (i64, Vec<EngineInfo>) {
        let mut guard = self.detected.lock().await;
        if refresh || guard.is_none() {
            let started = std::time::Instant::now();
            let engines = detect_engines(&self.claude_program, self.acp.as_ref()).await;
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                "motores detectados"
            );
            self.recheck_slow(&engines);
            *guard = Some((now_ms(), engines));
        }
        guard.clone().unwrap_or_default()
    }

    /// Da más tiempo, sin que nadie espere, a los motores instalados que no contestaron en el plazo
    /// corto de la detección (#1668). Cada uno se comprueba una vez a la vez, y uno tras otro para
    /// no ocupar las plazas de las sondas.
    fn recheck_slow(&self, engines: &[EngineInfo]) {
        let slow: Vec<EngineInfo> = {
            let mut checking = lock(&self.checking);
            engines
                .iter()
                .filter(|e| e.timed_out() && checking.insert(e.id.clone()))
                .cloned()
                .collect()
        };
        if slow.is_empty() {
            return;
        }
        let (detected, checking) = (self.detected.clone(), self.checking.clone());
        let claude_program = self.claude_program.clone();
        tokio::spawn(async move {
            for engine in slow {
                let found = probe_slow_engine(&engine, &claude_program).await;
                tracing::info!(engine = %engine.id, answered = !found.iter().any(EngineInfo::timed_out),
                    "motor lento: comprobado de nuevo");
                let mut guard = detected.lock().await;
                // Una detección posterior que sí obtuvo respuesta es más reciente: manda.
                if let Some((_, engines)) = guard.as_mut()
                    && engines.iter().any(|e| e.id == engine.id && e.timed_out())
                {
                    for info in found {
                        if let Some(old) = engines.iter_mut().find(|e| e.id == info.id) {
                            *old = info;
                        }
                    }
                }
                lock(&checking).remove(&engine.id);
            }
        });
    }

    fn tested(&self) -> std::sync::MutexGuard<'_, HashMap<String, Tested>> {
        self.tested.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn remember_test(&self, engine_id: &str, result: &ConnectionTest) {
        self.tested().insert(
            engine_id.to_owned(),
            Tested {
                ok: result.ok,
                detail: result.detail.clone(),
                models: result.models.clone(),
            },
        );
    }

    pub fn forget_test(&self, engine_id: &str) {
        self.tested().remove(engine_id);
    }

    /// Fichas para la UI: detección + configuración + pruebas.
    pub fn entries(&self, detected: &[EngineInfo], configs: &[EngineConfig]) -> Vec<EngineEntry> {
        let tested = self.tested();
        let mut out: Vec<EngineEntry> = detected.iter().map(entry_from_info).collect();
        // Motores de API que la detección no anuncia (no se sondean).
        for (id, name, _, _) in API_ENGINES {
            if !out.iter().any(|e| e.id == id) {
                out.push(EngineEntry {
                    id: id.into(),
                    display_name: name.into(),
                    kind: "api".into(),
                    available: false,
                    status: EngineStatus::Unchecked,
                    personal_session_only: false,
                    checking: false,
                    version: None,
                    models: Vec::new(),
                    detail: None,
                    next_step: None,
                    base_url: None,
                    default_base_url: None,
                    has_api_key: false,
                    needs_api_key: false,
                    install: None,
                });
            }
        }
        let checking = lock(&self.checking).clone();
        for e in &mut out {
            // `codex-app` es la misma CLI que `codex`.
            e.checking = checking.contains(e.id.strip_suffix("-app").unwrap_or(&e.id));
            let Some((_, default_url, needs_key)) = api_engine(&e.id) else {
                continue;
            };
            let cfg = configs.iter().find(|c| c.engine_id == e.id);
            e.kind = "api".into();
            e.base_url = cfg.and_then(|c| c.base_url.clone());
            e.default_base_url = default_url.map(str::to_owned);
            e.has_api_key = cfg.is_some_and(|c| c.secret_ref.is_some());
            e.needs_api_key = needs_key;
            let custom_url = e.base_url.is_some();
            if custom_url {
                e.models.clear();
            }
            if let Some(t) = tested.get(&e.id) {
                if t.ok {
                    e.status = EngineStatus::Ready;
                    e.detail = Some(t.detail.clone());
                    e.models = t.models.clone();
                } else {
                    e.status = EngineStatus::Broken {
                        detail: t.detail.clone(),
                    };
                    e.detail = Some(t.detail.clone());
                }
            } else if needs_key && !e.has_api_key {
                e.status = EngineStatus::NeedsApiKey;
                e.detail = Some("Añade una clave de API".into());
            } else if needs_key || custom_url || !matches!(e.id.as_str(), "ollama" | "lm-studio") {
                // Ollama y LM Studio ya vienen sondeados en sus URL por defecto.
                e.status = EngineStatus::Unchecked;
                e.detail = Some(if e.base_url.is_none() && default_url.is_none() {
                    "Falta la URL base".into()
                } else if e.has_api_key {
                    "Clave guardada en el llavero; sin probar".into()
                } else {
                    "Sin probar".into()
                });
            }
            e.available = e.status == EngineStatus::Ready;
        }
        out
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn entry_from_info(i: &EngineInfo) -> EngineEntry {
    let status = match &i.status {
        omabot_engines::EngineStatus::Ready => EngineStatus::Ready,
        omabot_engines::EngineStatus::NotInstalled => EngineStatus::NotInstalled,
        omabot_engines::EngineStatus::NeedsLogin => EngineStatus::NeedsLogin,
        omabot_engines::EngineStatus::Broken { detail } => EngineStatus::Broken {
            detail: detail.clone(),
        },
        omabot_engines::EngineStatus::NeedsApiKey => EngineStatus::NeedsApiKey,
        omabot_engines::EngineStatus::Unchecked => EngineStatus::Unchecked,
    };
    EngineEntry {
        id: i.id.clone(),
        display_name: i.display_name.clone(),
        kind: match i.kind {
            EngineKind::Cli => "cli",
            EngineKind::Api => "api",
        }
        .into(),
        available: i.available,
        status,
        personal_session_only: i.personal_session_only,
        checking: false,
        version: i.version.clone(),
        models: i
            .models
            .iter()
            .map(|m| ModelEntry {
                id: m.id.clone(),
                display_name: m.display_name.clone(),
            })
            .collect(),
        detail: i.detail.clone(),
        next_step: i.next_step.clone(),
        base_url: None,
        default_base_url: None,
        has_api_key: false,
        needs_api_key: false,
        install: i.install.as_ref().map(install_hint),
    }
}

/// Sugerencia de instalación para el protocolo (#230).
fn install_hint(h: &omabot_engines::InstallHint) -> EngineInstallHint {
    use omabot_engines::{InstallAction, InstallMethod};
    EngineInstallHint {
        action: match h.action {
            InstallAction::Install => "install",
            InstallAction::Update => "update",
        }
        .into(),
        method: match h.method {
            InstallMethod::Omarchy => "omarchy",
            InstallMethod::Npm => "npm",
            InstallMethod::Pacman => "pacman",
            InstallMethod::Official => "official",
        }
        .into(),
        command: h.command.clone(),
        note: h.note.clone(),
    }
}

/// Prueba una API compatible con OpenAI: `GET {base_url}/models` con la clave, si la hay.
/// No hace inferencia (no gasta tokens).
/// Ruta que comprueba la clave cuando `/models` es público (OpenRouter lista sin clave).
pub fn key_check_path(engine_id: &str) -> Option<&'static str> {
    (engine_id == "openrouter").then_some("/key")
}

/// `GET` con la clave (si hay) y los errores traducidos para la UI.
async fn get(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
) -> Result<reqwest::Response, String> {
    let mut req = client.get(url).header(ACCEPT, "application/json");
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {key}")) else {
            return Err("la clave tiene caracteres no válidos".into());
        };
        value.set_sensitive(true);
        req = req.header(AUTHORIZATION, value);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) if e.is_timeout() => return Err("el servidor no respondió a tiempo".into()),
        Err(e) if e.is_connect() => return Err("no se pudo conectar con el servidor".into()),
        Err(_) => return Err("fallo de comunicación con el servidor".into()),
    };
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(format!(
            "el servidor rechazó la clave ({})",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        return Err(format!("el servidor respondió {}", status.as_u16()));
    }
    Ok(resp)
}

/// Prueba una API compatible con OpenAI: `GET {base_url}/models` con la clave, si la hay, y
/// antes `key_path` si el proveedor tiene una ruta para validar la clave. No hace inferencia
/// (no gasta tokens).
pub async fn test_api(
    base_url: &str,
    api_key: Option<&str>,
    key_path: Option<&str>,
) -> ConnectionTest {
    let fail = |detail: String| ConnectionTest {
        ok: false,
        detail,
        identity: None,
        models: Vec::new(),
    };
    let base = match validate_engine_base_url(base_url) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TEST_TIMEOUT)
        .build()
    {
        Ok(c) => c,
        Err(_) => return fail("no se pudo crear el cliente HTTP".into()),
    };
    if let (Some(path), Some(_)) = (key_path, api_key)
        && let Err(e) = get(&client, &format!("{base}{path}"), api_key).await
    {
        return fail(e);
    }
    let resp = match get(&client, &format!("{base}/models"), api_key).await {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    #[derive(serde::Deserialize)]
    struct List {
        #[serde(default)]
        data: Vec<Model>,
    }
    #[derive(serde::Deserialize)]
    struct Model {
        id: String,
        #[serde(default)]
        name: Option<String>,
    }
    let list: List = match resp.json().await {
        Ok(l) => l,
        Err(_) => return fail("la respuesta de /models no es la esperada".into()),
    };
    let mut models: Vec<ModelEntry> = list
        .data
        .into_iter()
        .filter(|model| {
            !api_key.is_some_and(|key| {
                !key.is_empty()
                    && (model.id.contains(key)
                        || model.name.as_deref().is_some_and(|name| name.contains(key)))
            })
        })
        .map(|m| ModelEntry {
            display_name: m.name.unwrap_or_else(|| m.id.clone()),
            id: m.id,
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    ConnectionTest {
        ok: true,
        detail: match models.len() {
            1 => "Conexión correcta · 1 modelo".into(),
            n => format!("Conexión correcta · {n} modelos"),
        },
        identity: None,
        models,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Una CLI más lenta que el plazo de la detección se vuelve a comprobar sola (#1668).
    #[tokio::test]
    async fn a_slow_cli_is_checked_again_in_the_background() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        std::fs::write(
            &program,
            "#!/bin/sh\nsleep 1\n[ \"$1\" = auth ] && echo '{\"loggedIn\":true}' || echo '2.1.0 (Claude Code)'\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let slow = EngineInfo {
            id: "claude".into(),
            display_name: "Claude Code".into(),
            kind: EngineKind::Cli,
            available: false,
            status: omabot_engines::EngineStatus::Unchecked,
            personal_session_only: false,
            version: None,
            models: Vec::new(),
            detail: Some("El motor no respondió a tiempo.".into()),
            next_step: None,
            install: None,
        };
        let catalog = Catalog::new(program, None);
        *catalog.detected.lock().await = Some((1, vec![slow.clone()]));
        catalog.recheck_slow(std::slice::from_ref(&slow));
        // Pedirlo otra vez mientras tanto no lanza otra sonda ni espera.
        catalog.recheck_slow(&[slow]);
        let claude = async || {
            let (_, detected) = catalog.detected(false).await;
            catalog
                .entries(&detected, &[])
                .into_iter()
                .find(|e| e.id == "claude")
                .unwrap()
        };
        let first = claude().await;
        assert!(first.checking, "{first:?}");
        assert_eq!(first.status, EngineStatus::Unchecked);
        let last = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let now = claude().await;
                if !now.checking {
                    break now;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(last.status, EngineStatus::Ready, "{last:?}");
        assert_eq!(last.version.as_deref(), Some("2.1.0"));
    }

    /// Contrato JSON del campo `install` (#230): opcional, se omite si no hay sugerencia y
    /// los clientes antiguos (sin el campo) siguen leyéndose.
    #[test]
    fn install_hint_is_optional_in_the_json_contract() {
        let mut info = EngineInfo {
            id: "claude".into(),
            display_name: "Claude Code".into(),
            kind: EngineKind::Cli,
            available: true,
            status: omabot_engines::EngineStatus::Ready,
            personal_session_only: true,
            version: Some("2.1.0".into()),
            models: Vec::new(),
            detail: None,
            next_step: None,
            install: None,
        };
        let json = serde_json::to_value(entry_from_info(&info)).unwrap();
        assert!(json.get("install").is_none(), "{json}");
        assert_eq!(json["personal_session_only"], true);

        info.install = Some(omabot_engines::InstallHint {
            action: omabot_engines::InstallAction::Update,
            method: omabot_engines::InstallMethod::Npm,
            command: "npm install -g -- @anthropic-ai/claude-code@latest".into(),
            note: None,
        });
        let json = serde_json::to_value(entry_from_info(&info)).unwrap();
        assert_eq!(
            json["install"],
            serde_json::json!({
                "action": "update",
                "method": "npm",
                "command": "npm install -g -- @anthropic-ai/claude-code@latest"
            })
        );

        // Una ficha sin el campo (daemon anterior) se lee igual.
        let mut old = json.clone();
        old.as_object_mut().unwrap().remove("install");
        let entry: EngineEntry = serde_json::from_value(old).unwrap();
        assert_eq!(entry.install, None);
        assert_eq!(entry.next_step, None);

        info.status = omabot_engines::EngineStatus::Unchecked;
        info.detail = Some("No se puede comprobar la sesión.".into());
        info.next_step = Some("Consulta el estado en la CLI.".into());
        let json = serde_json::to_value(entry_from_info(&info)).unwrap();
        let doctor = crate::doctor::engine_check(&info, false, false, str::to_owned);
        assert_eq!(json["status"]["state"], "unchecked");
        assert_eq!(json["next_step"].as_str(), doctor.suggestion.as_deref());
        assert!(doctor.detail.contains(json["detail"].as_str().unwrap()));

        info.status = omabot_engines::EngineStatus::Ready;
        let doctor = crate::doctor::engine_check(&info, false, true, str::to_owned);
        assert_eq!(doctor.status, omabot_proto::DoctorStatus::Ok);
        assert_eq!(doctor.suggestion, info.next_step);

        info.status = omabot_engines::EngineStatus::NeedsLogin;
        let doctor = crate::doctor::engine_check(&info, false, true, str::to_owned);
        assert_eq!(doctor.status, omabot_proto::DoctorStatus::Warning);

        info.personal_session_only = false;
        let doctor = crate::doctor::engine_check(&info, false, true, str::to_owned);
        assert_eq!(doctor.status, omabot_proto::DoctorStatus::Failed);
    }

    #[tokio::test]
    async fn api_test_lists_models_with_key() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer clave-de-prueba"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "b-model"}, {"id": "a-model", "name": "A"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let r = test_api(
            &format!("{}/v1/", server.uri()),
            Some("clave-de-prueba"),
            None,
        )
        .await;
        assert!(r.ok, "{r:?}");
        assert_eq!(r.models[0].id, "a-model");
        assert_eq!(r.models[0].display_name, "A");
        assert_eq!(r.detail, "Conexión correcta · 2 modelos");
    }

    #[tokio::test]
    async fn api_test_reports_rejected_key() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let r = test_api(&server.uri(), Some("mala"), None).await;
        assert!(!r.ok);
        assert!(r.detail.contains("401"), "{}", r.detail);
        assert!(!r.detail.contains("mala"));
    }

    #[tokio::test]
    async fn api_test_checks_the_key_when_models_is_public() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": []})))
            .mount(&server)
            .await;
        let r = test_api(&server.uri(), Some("falsa"), key_check_path("openrouter")).await;
        assert!(!r.ok, "{r:?}");
        assert!(r.detail.contains("401"));
    }

    #[test]
    fn base_url_validation() {
        assert_eq!(
            validate_base_url(" https://x.test/v1/ ").unwrap(),
            "https://x.test/v1"
        );
        assert!(validate_base_url("ftp://x.test").is_err());
        assert!(validate_base_url("https://u:p@x.test").is_err());
        assert!(validate_base_url("nada").is_err());
        // Ni bien ni mal formada: el error no repite las credenciales de la URL.
        for url in [
            "https://usuaria:ficticia@x.test",
            "https://usuaria:ficticia@x.test:puerto",
            "https://usuaria:ficticia@[x.test",
        ] {
            let error = validate_base_url(url).unwrap_err();
            assert!(
                !error.contains("usuaria") && !error.contains("ficticia"),
                "{error}"
            );
        }
    }

    #[test]
    fn entries_overlay_config_and_tests() {
        let cat = Catalog::new("claude".into(), None);
        let configs = vec![EngineConfig {
            engine_id: "openrouter".into(),
            base_url: None,
            secret_ref: Some("ref".into()),
        }];
        let e = cat.entries(&[], &configs);
        let or = e.iter().find(|e| e.id == "openrouter").unwrap();
        assert!(or.has_api_key && or.needs_api_key);
        assert_eq!(or.status, EngineStatus::Unchecked);
        let openai = e.iter().find(|e| e.id == "openai").unwrap();
        assert_eq!(openai.status, EngineStatus::NeedsApiKey);

        cat.remember_test(
            "openrouter",
            &ConnectionTest {
                ok: true,
                detail: "ok".into(),
                identity: None,
                models: vec![ModelEntry {
                    id: "m".into(),
                    display_name: "m".into(),
                }],
            },
        );
        let e = cat.entries(&[], &configs);
        let or = e.iter().find(|e| e.id == "openrouter").unwrap();
        assert!(or.available);
        assert_eq!(or.models.len(), 1);
    }
}
