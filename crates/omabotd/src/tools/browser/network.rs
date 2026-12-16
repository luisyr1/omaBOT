//! Único transporte con salida: el daemon, con la misma validación y DNS que web_fetch.
//!
//! Solo se reenvía el documento que espera Page.navigate; no se reenvían solicitudes
//! espontáneas, subdocumentos, recursos ni tráfico de scripts.

use std::{collections::HashSet, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Client, Method, Url, header, redirect::Policy};
use serde_json::{Value, json};

use super::super::web::{PublicDns, parse_url};

const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const CSP: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; \
    img-src data:; form-action 'none'; base-uri 'none'; frame-src 'none'; \
    sandbox allow-same-origin";

pub(super) struct Network {
    client: Client,
    allowed: HashSet<String>,
    #[cfg(test)]
    pub mock_origin: Option<Url>,
}

impl Network {
    pub fn new(allowed: &str) -> Result<Self, String> {
        let allowed = allowed
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect::<HashSet<_>>();
        let client = Client::builder()
            .dns_resolver(Arc::new(PublicDns))
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .user_agent(concat!("omaBOT/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "no se pudo preparar el transporte del navegador")?;
        Ok(Self {
            client,
            allowed,
            #[cfg(test)]
            mock_origin: None,
        })
    }

    pub fn url(&self, raw: &str) -> Result<Url, String> {
        let url = parse_url(raw)?;
        if !url
            .host_str()
            .is_some_and(|host| self.allowed.contains(host))
        {
            return Err("dominio no permitido para el navegador (OMABOT_BROWSER_DOMAINS)".into());
        }
        Ok(url)
    }

    async fn fetch(
        &self,
        expected: &Visit,
        cookies: &str,
        hops: usize,
        submitted: bool,
    ) -> Result<(Value, Option<Url>), String> {
        let url = expected.url.clone();
        #[cfg(test)]
        let url = if let Some(origin) = &self.mock_origin {
            let mut local = origin.clone();
            local.set_path(url.path());
            local.set_query(url.query());
            local
        } else {
            url
        };

        let mut request = self.client.request(
            if expected.body.is_some() {
                Method::POST
            } else {
                Method::GET
            },
            url,
        );
        if let Some(body) = &expected.body {
            request = request
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(body.clone());
        }
        if !cookies.is_empty() {
            request = request.header(header::COOKIE, cookies);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| "destino inaccesible o bloqueado por la política de red del navegador")?;
        let status = response.status().as_u16();
        let mut headers = Vec::new();
        for value in response.headers().get_all(header::SET_COOKIE) {
            if let Ok(value) = value.to_str() {
                headers.push(json!({"name":"Set-Cookie","value":value}));
            }
        }
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hops >= MAX_REDIRECTS {
                return Err("se superó el límite de redirecciones del navegador".into());
            }
            // Un envío aprobado no puede volver a transmitir su cuerpo ni compartir
            // automáticamente el destino de un formulario con otro origen.
            if submitted && (matches!(status, 307 | 308) && expected.body.is_some()) {
                return Err("redirección que repetiría el envío del formulario bloqueada".into());
            }
            let target = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| expected.url.join(v).ok())
                .ok_or("redirección del navegador sin un destino válido")?;
            let next = self.url(target.as_str())?;
            if submitted && next.origin() != expected.url.origin() {
                return Err("redirección del formulario a otro origen bloqueada".into());
            }
            headers.push(json!({"name":"Location","value":next.as_str()}));
            return Ok((
                json!({"responseCode":status,"responseHeaders":headers,"body":""}),
                Some(next),
            ));
        }
        if response.headers().contains_key(header::CONTENT_DISPOSITION) {
            return Err("las descargas están bloqueadas en el navegador de omaBOT".into());
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("text/plain");
        let kind = content_type.split(';').next().unwrap_or_default().trim();
        if !matches!(
            kind.to_ascii_lowercase().as_str(),
            "text/html" | "text/plain" | "application/xhtml+xml"
        ) {
            return Err("solo se pueden abrir documentos HTML o texto en el navegador".into());
        }
        headers.extend([
            json!({"name":"Content-Type","value":content_type}),
            json!({"name":"Content-Security-Policy","value":CSP}),
            json!({"name":"Referrer-Policy","value":"no-referrer"}),
            json!({"name":"X-Content-Type-Options","value":"nosniff"}),
            json!({"name":"Cache-Control","value":"no-store"}),
        ]);
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BODY as u64)
        {
            return Err("documento demasiado grande para el navegador".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "no se pudo leer el documento del navegador")?
        {
            if chunk.len() > MAX_BODY - bytes.len() {
                return Err("documento demasiado grande para el navegador".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((
            json!({"responseCode":status,"responseHeaders":headers,"body":STANDARD.encode(bytes)}),
            None,
        ))
    }
}

pub(super) struct Visit {
    pub url: Url,
    pub body: Option<String>,
}

impl Visit {
    pub fn get(url: Url) -> Self {
        Self { url, body: None }
    }
}

pub(super) struct Navigation {
    expected: Option<Visit>,
    frame: String,
    hops: usize,
    submitted: bool,
    pub error: Option<String>,
    pub loaded: bool,
}

impl Navigation {
    pub fn new(visit: Visit, frame: String, submitted: bool) -> Self {
        Self {
            expected: Some(visit),
            frame,
            hops: 0,
            submitted,
            error: None,
            loaded: false,
        }
    }

    pub fn visit(&self) -> Option<&Visit> {
        self.expected.as_ref()
    }

    pub fn handles(&self, event: &Value) -> bool {
        event["frameId"] == self.frame
            && event["resourceType"] == "Document"
            && event["request"]["method"] == "GET"
            && self
                .expected
                .as_ref()
                .is_some_and(|visit| event["request"]["url"].as_str() == Some(visit.url.as_str()))
    }

    pub async fn respond(&mut self, network: &Network, cookies: &str) -> Option<Value> {
        let visit = self.expected.take()?;
        match network
            .fetch(&visit, cookies, self.hops, self.submitted)
            .await
        {
            Ok((params, next)) => {
                self.loaded = next.is_none();
                self.expected = next.map(Visit::get);
                self.hops += 1;
                Some(params)
            }
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
}
