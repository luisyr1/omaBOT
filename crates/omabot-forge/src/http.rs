use std::{
    fmt,
    hash::BuildHasher,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::{
    Client, Method, RequestBuilder, Response, StatusCode, Url,
    header::{self, HeaderMap, HeaderValue},
};
use serde::de::DeserializeOwned;

use crate::{
    ForgeError, ForgeKind, RepoRef, Result,
    cache::{CacheKey, Cached, ResponseCache},
};

pub(crate) struct Http {
    pub kind: ForgeKind,
    base: Url,
    auth_header: header::HeaderName,
    authorization: HeaderValue,
    client: Client,
    /// Caché de respuestas condicionales (#390), compartida por todas las forjas del
    /// proceso: el daemon construye un adaptador por llamada.
    cache: Arc<ResponseCache>,
    /// Huella del token (con semilla aleatoria del proceso) para separar las entradas de
    /// cada credencial sin guardar la credencial.
    token_key: u64,
}

impl fmt::Debug for Http {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Http")
            .field("kind", &self.kind)
            .field("authorization", &"[oculto]")
            .finish_non_exhaustive()
    }
}

impl Http {
    pub fn new(kind: ForgeKind, base: &str, token: &str) -> Result<Self> {
        let mut base = Url::parse(base).map_err(|_| ForgeError::InvalidBaseUrl)?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(ForgeError::InvalidBaseUrl);
        }

        if kind == ForgeKind::GitLab && !base.path().trim_end_matches('/').ends_with("/api/v4") {
            base.path_segments_mut()
                .map_err(|_| ForgeError::InvalidBaseUrl)?
                .pop_if_empty()
                .extend(["api", "v4"]);
        }
        if kind == ForgeKind::Gitea && !base.path().trim_end_matches('/').ends_with("/api/v1") {
            base.path_segments_mut()
                .map_err(|_| ForgeError::InvalidBaseUrl)?
                .pop_if_empty()
                .extend(["api", "v1"]);
        }

        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ForgeError::InvalidToken);
        }
        let (auth_header, auth_value) = match kind {
            ForgeKind::GitHub => (header::AUTHORIZATION, format!("Bearer {token}")),
            ForgeKind::Gitea => (header::AUTHORIZATION, format!("token {token}")),
            ForgeKind::GitLab => (
                header::HeaderName::from_static("private-token"),
                token.into(),
            ),
        };
        let mut authorization =
            HeaderValue::from_str(&auth_value).map_err(|_| ForgeError::InvalidToken)?;
        authorization.set_sensitive(true);

        let mut headers = HeaderMap::new();
        let accept = match kind {
            ForgeKind::GitHub => "application/vnd.github+json",
            ForgeKind::Gitea | ForgeKind::GitLab => "application/json",
        };
        headers.insert(header::ACCEPT, HeaderValue::from_static(accept));
        if kind == ForgeKind::GitHub {
            headers.insert(
                "x-github-api-version",
                HeaderValue::from_static("2022-11-28"),
            );
        }
        let client = Client::builder()
            .user_agent(concat!("omabot-forge/", env!("CARGO_PKG_VERSION")))
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(transport)?;

        Ok(Self {
            kind,
            base,
            auth_header,
            token_key: ResponseCache::hasher().hash_one(token),
            authorization,
            client,
            cache: ResponseCache::shared(),
        })
    }

    pub fn request(&self, method: Method, repo: Option<&RepoRef>, path: &[&str]) -> RequestBuilder {
        let mut url = self.base.clone();
        let mut path = path.to_vec();
        if self.kind == ForgeKind::GitLab {
            if path.first() == Some(&"pulls") {
                path[0] = "merge_requests";
            }
            if path.len() >= 3 && path[0] == "issues" && path[2] == "comments" {
                path[2] = "notes";
            }
            if path.len() >= 3 && path[0] == "merge_requests" && path[2] == "comments" {
                path[2] = "notes";
            }
            if path.len() == 3 && path[0] == "merge_requests" && path[2] == "reviews" {
                path[2] = "approvals";
            }
        }
        {
            let mut segments = url
                .path_segments_mut()
                .expect("la URL base HTTP(S) admite segmentos");
            segments.pop_if_empty();
            if let Some(repo) = repo {
                match self.kind {
                    ForgeKind::GitLab => {
                        segments.extend(["projects", &format!("{}/{}", repo.owner(), repo.name())]);
                    }
                    ForgeKind::GitHub | ForgeKind::Gitea => {
                        segments.extend(["repos", repo.owner(), repo.name()]);
                    }
                }
            }
            segments.extend(path.iter().copied());
        }

        self.client
            .request(method, url)
            .header(self.auth_header.clone(), self.authorization.clone())
    }

    /// Petición a la API GraphQL de GitHub: `<raíz>/graphql` en github.com y
    /// `<instancia>/api/graphql` en GitHub Enterprise Server (cuya raíz REST es `/api/v3`).
    pub fn graphql(&self) -> RequestBuilder {
        let mut url = self.base.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .expect("la URL base HTTP(S) admite segmentos");
            segments.pop_if_empty();
        }
        if url.path().trim_end_matches('/').ends_with("/api/v3") {
            url.path_segments_mut()
                .expect("la URL base HTTP(S) admite segmentos")
                .pop();
        }
        url.path_segments_mut()
            .expect("la URL base HTTP(S) admite segmentos")
            .push("graphql");
        self.client
            .request(Method::POST, url)
            .header(header::AUTHORIZATION, self.authorization.clone())
    }

    pub async fn send(&self, request: RequestBuilder) -> Result<Response> {
        let response = request.send().await.map_err(transport)?;
        self.check(response).await
    }

    /// Convierte una respuesta que no es 2xx en el error que corresponde.
    async fn check(&self, mut response: Response) -> Result<Response> {
        if response.status().is_success() {
            return Ok(response);
        }

        let status = response.status();
        let headers = response.headers();
        let limited_by_headers = headers.contains_key(header::RETRY_AFTER)
            || header_text(headers, "x-ratelimit-remaining") == Some("0");
        let retry_after = retry_delay(headers);
        match status {
            StatusCode::NOT_FOUND => return Err(ForgeError::NotFound),
            StatusCode::UNAUTHORIZED => return Err(ForgeError::Unauthorized),
            StatusCode::TOO_MANY_REQUESTS => return Err(ForgeError::RateLimited { retry_after }),
            _ => {}
        }

        if status == StatusCode::FORBIDDEN && limited_by_headers {
            return Err(ForgeError::RateLimited { retry_after });
        }
        if status == StatusCode::FORBIDDEN && body_indicates_rate_limit(&mut response).await {
            return Err(ForgeError::RateLimited { retry_after });
        }
        let message = match status {
            StatusCode::FORBIDDEN => {
                "permisos insuficientes; concede al token acceso al repositorio y la operación solicitada"
            }
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                "la solicitud no es válida; revisa los datos y los permisos del token"
            }
            _ => {
                "la forja no pudo completar la solicitud; comprueba la configuración y vuelve a intentarlo"
            }
        };

        if matches!(
            status,
            StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED
        ) {
            return Err(ForgeError::Conflict(message.into()));
        }
        Err(ForgeError::Api {
            status: status.as_u16(),
            message: message.into(),
        })
    }

    /// URL absoluta para un enlace que da la forja (las de Gitea pueden ser rutas sin
    /// servidor, como `/equipo/proyecto/actions/runs/3/jobs/7`).
    pub fn absolute(&self, link: &str) -> Option<String> {
        let url = self.base.join(link).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.to_string())
    }

    /// ¿Está `url` sin duda dentro de la API configurada? Solo ahí puede ir la credencial: en
    /// otra ruta del mismo servidor puede haber otro servicio (#625). `Url` ya ha resuelto los
    /// `..`. Lo que cuelga de la base tiene que ser segmentos de letras, números y `-_.~`: con
    /// `%`, `;`, `//` o cualquier otra cosa, un proxy podría entender otra ruta.
    fn is_api(&self, url: &Url) -> bool {
        let plain = |segment: &str| {
            !segment.bytes().all(|b| b == b'.')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
        };
        url.origin() == self.base.origin()
            && url
                .path()
                .strip_prefix(self.base.path().trim_end_matches('/'))
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|rest| rest.split('/').all(plain))
    }

    /// Descarga acotada, sin seguir redirecciones ni aceptar HTML o metadatos como parche.
    pub async fn diff(&self, request: RequestBuilder) -> Result<String> {
        const MAX_BYTES: usize = 512 * 1024;
        let mut response = self.send(request).await?;
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if chunk.len() > MAX_BYTES - buf.len() {
                return Err(ForgeError::Api {
                    status: 413,
                    message: "el diff supera 512 KiB, revísalo en la forja".into(),
                });
            }
            buf.extend_from_slice(&chunk);
        }
        if !buf.starts_with(b"diff --git ") {
            return Err(ForgeError::Api {
                status: 422,
                message: "la forja no devolvió un parche de Git".into(),
            });
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Lee un texto (un log) del que solo interesa el final: como mucho los últimos
    /// `max_bytes`, cortando por el principio en un salto de línea. Sigue una redirección
    /// (GitHub manda los logs a una URL firmada de otro servidor), solo a HTTPS o al mismo
    /// origen que la API y **sin** autorización si sale de la API. `None` si no existe, no se
    /// permite leerlo (403/404/410) o la redirección no es válida.
    pub async fn text_tail(
        &self,
        request: RequestBuilder,
        max_bytes: usize,
    ) -> Result<Option<String>> {
        let mut response = request.send().await.map_err(transport)?;
        if response.status().is_redirection() {
            let Some(target) = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| response.url().join(v).ok())
            else {
                return Ok(None);
            };
            let same_origin = target.origin() == self.base.origin();
            if target.scheme() != "https" && !same_origin {
                return Ok(None);
            }
            let trusted = self.is_api(&target);
            let mut follow = self.client.get(target);
            if trusted {
                follow = follow.header(header::AUTHORIZATION, self.authorization.clone());
            }
            response = follow.send().await.map_err(transport)?;
        }
        match response.status() {
            StatusCode::NOT_FOUND | StatusCode::FORBIDDEN | StatusCode::GONE => return Ok(None),
            StatusCode::UNAUTHORIZED => return Err(ForgeError::Unauthorized),
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(ForgeError::RateLimited {
                    retry_after: retry_delay(response.headers()),
                });
            }
            status if !status.is_success() => {
                return Err(ForgeError::Api {
                    status: status.as_u16(),
                    message: "no se pudo leer el log".into(),
                });
            }
            _ => {}
        }
        let mut buf: Vec<u8> = Vec::new();
        let mut cut = false;
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            buf.extend_from_slice(&chunk);
            if buf.len() > max_bytes.saturating_mul(2) {
                buf.drain(..buf.len() - max_bytes);
                cut = true;
            }
        }
        if buf.len() > max_bytes {
            buf.drain(..buf.len() - max_bytes);
            cut = true;
        }
        let text = String::from_utf8_lossy(&buf);
        // Si se ha cortado por el principio, la primera línea va a medias: fuera.
        let text = match (cut, text.find('\n')) {
            (true, Some(i)) => text[i + 1..].to_owned(),
            _ => text.into_owned(),
        };
        Ok(Some(text))
    }

    pub async fn json<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let (client, built) = request.build_split();
        let request = built.map_err(transport)?;
        if request.method() != Method::GET {
            return decode(
                self.send(RequestBuilder::from_parts(client, request))
                    .await?,
            )
            .await;
        }
        let fetched = self.conditional_get(request).await?;
        parse(fetched.status, &fetched.body)
    }

    /// Una página de un GET condicional y si hay otra después (cabecera `Link`).
    pub async fn json_page<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> Result<(T, bool)> {
        let fetched = self
            .conditional_get(request.build().map_err(transport)?)
            .await?;
        Ok((parse(fetched.status, &fetched.body)?, fetched.next))
    }

    /// GET con petición condicional (#390): si ya hay una respuesta guardada para esta URL y
    /// este token, se manda `If-None-Match` (ETag) o `If-Modified-Since` (`Last-Modified`).
    /// Con un 304 se devuelve lo guardado: no se descarga de nuevo y, en GitHub, no gasta
    /// cuota. La forja decide siempre si ha cambiado, así que lo guardado nunca se sirve sin
    /// preguntar.
    async fn conditional_get(&self, mut request: reqwest::Request) -> Result<Cached> {
        let key = CacheKey {
            token: self.token_key,
            url: request.url().as_str().to_owned(),
        };
        let previous = self.cache.get(&key);
        if let Some(previous) = &previous {
            let headers = request.headers_mut();
            if let Some(etag) = previous
                .etag
                .as_deref()
                .and_then(|v| HeaderValue::from_str(v).ok())
            {
                headers.insert(header::IF_NONE_MATCH, etag);
            } else if let Some(date) = previous
                .last_modified
                .as_deref()
                .and_then(|v| HeaderValue::from_str(v).ok())
            {
                headers.insert(header::IF_MODIFIED_SINCE, date);
            }
        }
        let response = self.client.execute(request).await.map_err(transport)?;
        if response.status() == StatusCode::NOT_MODIFIED
            && let Some(previous) = previous
        {
            self.cache.note_not_modified();
            return Ok(previous);
        }
        let response = self.check(response).await?;
        let status = response.status().as_u16();
        let text = |name: header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let etag = text(header::ETAG);
        let last_modified = text(header::LAST_MODIFIED);
        let next = has_next(response.headers());
        let body = response.bytes().await.map_err(transport)?;
        let fetched = Cached {
            status,
            etag,
            last_modified,
            next,
            body: Arc::from(&body[..]),
        };
        self.cache.store(key, &fetched);
        Ok(fetched)
    }

    pub async fn pages<T: DeserializeOwned>(
        &self,
        repo: Option<&RepoRef>,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Vec<T>> {
        let size_key = match self.kind {
            ForgeKind::GitHub | ForgeKind::GitLab => "per_page",
            ForgeKind::Gitea => "limit",
        };
        let mut items = Vec::new();
        for page in 1_u64.. {
            let request = self
                .request(Method::GET, repo, path)
                .query(query)
                .query(&[("page", page), (size_key, 50)])
                .build()
                .map_err(transport)?;
            let fetched = self.conditional_get(request).await?;
            let batch: Vec<T> = parse(fetched.status, &fetched.body)?;
            items.extend(batch);
            if !fetched.next {
                break;
            }
        }
        Ok(items)
    }
}

/// Reconoce el marcador habitual de límite en respuestas 403 sin propagar su contenido.
async fn body_indicates_rate_limit(response: &mut Response) -> bool {
    const MAX_BODY_BYTES: usize = 8 * 1024;
    let mut body = Vec::with_capacity(MAX_BODY_BYTES);
    while body.len() < MAX_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_BODY_BYTES - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) | Err(_) => break,
        }
    }
    String::from_utf8_lossy(&body)
        .to_ascii_lowercase()
        .contains("rate limit")
}

pub(crate) async fn decode<T: DeserializeOwned>(response: Response) -> Result<T> {
    let status = response.status().as_u16();
    match response.json().await {
        Ok(value) => Ok(value),
        Err(error) if error.is_decode() => Err(ForgeError::Api {
            status,
            message: "JSON de respuesta inválido o inesperado".into(),
        }),
        Err(error) => Err(transport(error)),
    }
}

fn parse<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| ForgeError::Api {
        status,
        message: "JSON de respuesta inválido o inesperado".into(),
    })
}

pub(crate) fn has_next(headers: &HeaderMap) -> bool {
    // Solo se lee la relación. La siguiente URL se construye con la base configurada.
    headers.get_all(header::LINK).iter().any(|value| {
        value.to_str().is_ok_and(|links| {
            links.split(',').any(|link| {
                link.split_once('>').is_some_and(|(_, params)| {
                    params
                        .split(';')
                        .any(|param| matches!(param.trim(), "rel=\"next\"" | "rel=next"))
                })
            })
        })
    })
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn retry_delay(headers: &HeaderMap) -> Option<u64> {
    let now = SystemTime::now();
    if let Some(value) = header_text(headers, "retry-after") {
        if let Ok(seconds) = value.trim().parse() {
            return Some(seconds);
        }
        if let Ok(date) = httpdate::parse_http_date(value) {
            let delay = date.duration_since(now).unwrap_or_default();
            return Some(delay.as_secs() + u64::from(delay.subsec_nanos() > 0));
        }
    }

    let reset: u64 = header_text(headers, "x-ratelimit-reset")?.parse().ok()?;
    Some(reset.saturating_sub(now.duration_since(UNIX_EPOCH).ok()?.as_secs()))
}

fn transport(error: reqwest::Error) -> ForgeError {
    ForgeError::Transport(error.without_url())
}
