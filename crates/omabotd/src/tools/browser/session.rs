use std::{collections::VecDeque, path::Path};

use reqwest::Url;
use serde_json::{Value, json};

use super::{
    cdp::Cdp,
    network::{Navigation, Network, Visit},
};

pub(super) struct Session {
    cdp: Cdp,
    pending: VecDeque<Value>,
    frame: String,
    current: Option<Url>,
    ready: VecDeque<String>,
}

impl Session {
    pub async fn start(program: &Path, profile: &Path) -> Result<Self, String> {
        let cdp = Cdp::start(program, profile, false).await?;
        let mut s = Self {
            cdp,
            pending: VecDeque::new(),
            frame: String::new(),
            current: None,
            ready: VecDeque::new(),
        };
        s.command("Browser.setDownloadBehavior", json!({"behavior":"deny"}))
            .await
            .map_err(|_| "no se pudo iniciar Chromium aislado; comprueba el ejecutable, unshare y el sandbox")?;
        let target = s
            .command("Target.createTarget", json!({"url":"about:blank"}))
            .await?;
        let attached = s
            .command(
                "Target.attachToTarget",
                json!({"targetId":target["targetId"],"flatten":true}),
            )
            .await?;
        s.cdp.session = Some(
            attached["sessionId"]
                .as_str()
                .ok_or("Chromium no abrió una sesión de página")?
                .to_owned(),
        );
        let tree = s.command("Page.getFrameTree", json!({})).await?;
        s.frame = tree["frameTree"]["frame"]["id"]
            .as_str()
            .ok_or("Chromium no devolvió el marco principal")?
            .to_owned();
        s.command("Page.enable", json!({})).await?;
        s.command("Page.setLifecycleEventsEnabled", json!({"enabled":true}))
            .await?;
        s.command("Network.enable", json!({})).await?;
        s.command("Network.setBypassServiceWorker", json!({"bypass":true}))
            .await?;
        s.command("Network.setCacheDisabled", json!({"cacheDisabled":true}))
            .await?;
        s.command(
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        )
        .await?;
        s.command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1000,"height":700,"deviceScaleFactor":1,"mobile":false}),
        )
        .await?;
        s.command("Fetch.enable", json!({})).await?;
        Ok(s)
    }

    pub async fn close(self) -> bool {
        self.cdp.close().await
    }

    async fn command(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.cdp.send(method, params).await?;
        self.response(method, id, None).await
    }

    async fn response(
        &mut self,
        method: &str,
        id: u64,
        mut navigation: Option<(&Network, &mut Navigation)>,
    ) -> Result<Value, String> {
        loop {
            let message = self.next().await?;
            if message["id"].as_u64() == Some(id) {
                return Cdp::result(message, method);
            }
            self.handle_event(
                &message,
                navigation.as_mut().map(|(n, nav)| (*n, &mut **nav)),
            )
            .await?;
        }
    }

    async fn next(&mut self) -> Result<Value, String> {
        if let Some(message) = self.pending.pop_front() {
            Ok(message)
        } else {
            self.cdp.next().await
        }
    }

    async fn handle_event(
        &mut self,
        message: &Value,
        navigation: Option<(&Network, &mut Navigation)>,
    ) -> Result<(), String> {
        if message["sessionId"].as_str() != self.cdp.session.as_deref() {
            return Ok(());
        }
        let event = &message["params"];
        if message["method"] == "Page.lifecycleEvent"
            && event["frameId"] == self.frame
            && event["name"] == "DOMContentLoaded"
            && let Some(loader) = event["loaderId"].as_str()
        {
            if self.ready.len() >= 16 {
                self.ready.pop_front();
            }
            self.ready.push_back(loader.to_owned());
        }
        if message["method"] != "Fetch.requestPaused" {
            return Ok(());
        }
        let mut answer = None;
        if let Some((network, nav)) = navigation
            && nav.handles(event)
        {
            let cookies = self.cookies(nav).await?;
            answer = nav.respond(network, &cookies).await;
        }
        if let Some(mut answer) = answer {
            answer["requestId"] = event["requestId"].clone();
            self.cdp.send("Fetch.fulfillRequest", answer).await?;
        } else {
            self.cdp
                .send(
                    "Fetch.failRequest",
                    json!({"requestId":event["requestId"],"errorReason":"BlockedByClient"}),
                )
                .await?;
        }
        Ok(())
    }

    async fn cookies(&mut self, nav: &Navigation) -> Result<String, String> {
        let visit = nav.visit().ok_or("navegación sin destino")?;
        let id = self
            .cdp
            .send("Network.getCookies", json!({"urls":[visit.url.as_str()]}))
            .await?;
        // La petición de documento sigue pausada. Conserva cualquier otro evento de Fetch
        // y la respuesta a Page.navigate para que el bucle exterior los procese.
        let result = loop {
            let msg = self.cdp.next().await?;
            if msg["id"].as_u64() == Some(id) {
                break Cdp::result(msg, "Network.getCookies")?;
            }
            if msg.get("id").is_some()
                || matches!(
                    msg["method"].as_str(),
                    Some("Fetch.requestPaused" | "Page.lifecycleEvent")
                )
            {
                if self.pending.len() >= 128 {
                    return Err("Chromium devolvió una respuesta demasiado grande".into());
                }
                self.pending.push_back(msg);
            }
        };
        let same_origin = self
            .current
            .as_ref()
            .is_some_and(|url| url.origin() == visit.url.origin());
        let Some(cookies) = result["cookies"].as_array() else {
            return Ok(String::new());
        };
        let mut header = String::new();
        for cookie in cookies {
            let Some(name) = cookie["name"].as_str() else {
                continue;
            };
            let Some(value) = cookie["value"].as_str() else {
                continue;
            };
            // No se exportan cookies particionadas; la continuidad es del perfil propio.
            if cookie.get("partitionKey").is_some()
                || cookie["partitionKeyOpaque"] == true
                || (!same_origin
                    && (cookie["sameSite"] == "Strict"
                        || (visit.body.is_some() && cookie["sameSite"] != "None")))
                || name.contains([';', '='])
                || value.contains(';')
            {
                continue;
            }
            if !header.is_empty() {
                header.push_str("; ");
            }
            header.push_str(name);
            header.push('=');
            header.push_str(value);
            if header.len() > 16 * 1024 {
                return Err("demasiadas cookies para el destino del navegador".into());
            }
        }
        Ok(header)
    }

    pub async fn navigate(
        &mut self,
        network: &Network,
        visit: Visit,
        submitted: bool,
    ) -> Result<(), String> {
        let address = visit.url.to_string();
        let mut nav = Navigation::new(visit, self.frame.clone(), submitted);
        let id = self
            .cdp
            .send("Page.navigate", json!({"url":address}))
            .await?;
        let result = self
            .response("Page.navigate", id, Some((network, &mut nav)))
            .await?;
        if let Some(error) = nav.error {
            self.current = None;
            return Err(error);
        }
        if !nav.loaded || result.get("errorText").is_some() || result["isDownload"] == true {
            self.current = None;
            return Err("Chromium no abrió el documento solicitado".into());
        }
        let loader = result["loaderId"]
            .as_str()
            .ok_or("Chromium no cargó un documento nuevo")?;
        while !self.ready.iter().any(|id| id == loader) {
            let message = self.next().await?;
            self.handle_event(&message, None).await?;
        }
        let address = self.eval("location.href".into()).await?;
        self.current = address.as_str().and_then(|s| network.url(s).ok());
        if self.current.is_none() {
            return Err("el documento terminó fuera de los dominios permitidos".into());
        }
        Ok(())
    }

    pub fn has_page(&self) -> bool {
        self.current.is_some()
    }

    pub async fn eval(&mut self, expression: String) -> Result<Value, String> {
        let result = self.command(
            "Runtime.evaluate",
            json!({"expression":expression, "returnByValue":true, "awaitPromise":true, "silent":true}),
        ).await?;
        if result.get("exceptionDetails").is_some() {
            return Err("no se pudo inspeccionar o modificar el documento en Chromium".into());
        }
        Ok(result["result"]["value"].clone())
    }

    pub async fn screenshot(&mut self) -> Result<String, String> {
        let result = self
            .command(
                "Page.captureScreenshot",
                json!({"format":"jpeg","quality":70,"fromSurface":true,"captureBeyondViewport":false}),
            )
            .await?;
        result["data"]
            .as_str()
            .filter(|data| !data.is_empty() && data.len() < 650_000)
            .map(str::to_owned)
            .ok_or_else(|| "la captura no está disponible o supera el límite".into())
    }
}
