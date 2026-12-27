//! Cesión temporal del perfil al Chromium visible. No se conecta a ninguna página humana.
//!
//! Todo el recorrido ocurre dentro de una sola llamada del bot: si la ventana caduca, se cierra
//! o no llega a abrirse, la persona lo ve en la tarjeta y la vuelve a abrir desde allí. El bot
//! sigue esperando en el mismo punto y solo se entera del final (#1607).

use std::{future::Future, pin::Pin};

use omabot_proto::{Approval, Urgency};

use crate::hub::TurnId;
use reqwest::Url;
use tokio::time::Instant;

use super::*;

pub(crate) const TOOL: &str = "browser_handoff";
pub(crate) const HANDOFF_QUESTION: &str = "browser_handoff_control";
const TAKE: &str = "Tomar el control";
const LATER: &str = "Ahora no";
const RETURN: &str = "Listo, sigue tú";
const MORE: &str = "Necesito más tiempo";
const UNABLE: &str = "No he podido";
const AGAIN: &str = "Abrir otra vez";
/// Lo que espera cada tarjeta sin ventana abierta: da para volver al ordenador.
const CONSENT_TIME: Duration = Duration::from_secs(600);
/// Tope de toda la espera por la persona, con ampliaciones y ventanas repetidas. El motor
/// aguanta algo más (`BROWSER_HANDOFF_WAIT`).
const TOTAL_TIME: Duration = Duration::from_secs(60 * 60);
/// Con menos que esto no se empieza otra espera.
const LAST_CALL: Duration = Duration::from_secs(30);
/// Cada cuánto se mira si la persona ha cerrado la ventana.
const WINDOW_CHECK: Duration = Duration::from_secs(1);
const MAX_PURPOSE: usize = 120;
const ENDED: &str = "el turno del traspaso terminó";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    url: String,
    reason: Reason,
    #[serde(default)]
    purpose: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Login,
    #[serde(rename = "2fa")]
    TwoFactor,
    Captcha,
}

impl Reason {
    /// Lo que la web le pide al bot.
    fn need(self) -> &'static str {
        match self {
            Self::Login => "necesita entrar en",
            Self::TwoFactor => "necesita el código de verificación de",
            Self::Captcha => "se ha topado con un «no soy un robot» en",
        }
    }

    /// Lo que hace la persona en la ventana.
    fn task(self) -> &'static str {
        match self {
            Self::Login => "escribe tu usuario y tu contraseña",
            Self::TwoFactor => "escribe el código que te llegue",
            Self::Captcha => "resuelve la comprobación",
        }
    }
}

/// De quién y de dónde se habla en las tarjetas.
struct Errand<'a> {
    bot: &'a str,
    /// Dominio comprobado por omabotd; con el esquema solo si la conexión no va cifrada.
    site: String,
    reason: Reason,
    /// Para qué, en palabras del bot: siempre citado y después del dominio.
    purpose: Option<String>,
}

/// Lo que ve la persona cuando no hay ventana abierta.
enum Card {
    First,
    Expired,
    Closed,
    Failed(String),
}

/// Cómo acabó una ventana.
enum Step {
    Returned,
    Unable,
    Again(Card),
}

impl Errand<'_> {
    fn text(&self, card: &Card) -> String {
        let Self { bot, site, .. } = self;
        match card {
            Card::First => {
                let why = self
                    .purpose
                    .as_ref()
                    .map(|p| format!(" (dice que para «{p}»)"))
                    .unwrap_or_default();
                format!(
                    "{bot} {} {site}{why}: abre su navegador, {} y pulsa «{RETURN}».",
                    self.reason.need(),
                    self.reason.task()
                )
            }
            Card::Expired => format!(
                "Se acabó el tiempo y he cerrado la ventana de {site}. Si ya habías terminado, \
                 pulsa «{RETURN}»; si no, ábrela otra vez: {bot} sigue esperando donde estaba."
            ),
            Card::Closed => format!(
                "Se ha cerrado la ventana de {site}. Si ya habías terminado, pulsa «{RETURN}» \
                 (si la web no te recuerda, {bot} te lo volverá a pedir); si no, ábrela otra \
                 vez: {bot} sigue esperando donde estaba."
            ),
            Card::Failed(why) => format!(
                "No he podido abrir la ventana de {site}: {why}. Prueba a abrirla otra vez: \
                 {bot} sigue esperando donde estaba."
            ),
        }
    }

    fn in_control(&self) -> String {
        let Self { bot, site, .. } = self;
        format!(
            "Tienes el control del navegador de {bot} en {site}: {} en su ventana y, al acabar, \
             pulsa «{RETURN}» sin cerrarla. Mientras, {bot} no ve ni toca nada.",
            self.reason.task()
        )
    }
}

impl Card {
    fn options(&self) -> Vec<String> {
        let options: &[&str] = match self {
            Self::First => &[TAKE, LATER],
            Self::Expired | Self::Closed => &[AGAIN, RETURN, UNABLE],
            Self::Failed(_) => &[AGAIN, UNABLE],
        };
        options.iter().map(|o| (*o).to_owned()).collect()
    }
}

/// El dominio, y el esquema solo cuando avisa de algo.
fn site(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    if url.scheme() == "https" {
        host.to_owned()
    } else {
        format!("{host} (sin cifrar)")
    }
}

/// Una línea corta, sin secretos ni caracteres que engañen, y sin comillas que la cierren.
fn purpose(ctx: &ToolCtx, raw: Option<String>) -> Option<String> {
    let flat = raw?
        .replace(['«', '»'], "\"")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let clean = crate::injection::unicode::reveal(&ctx.hub.redact(&flat)).text;
    let mut short: String = clean.chars().take(MAX_PURPOSE).collect();
    if clean.chars().count() > MAX_PURPOSE {
        short.push('…');
    }
    (!short.is_empty()).then_some(short)
}

pub(super) fn tool() -> Tool {
    Tool::new(
        TOOL,
        "Pide a la persona que tome el navegador para un login, 2FA o CAPTCHA y espera a que lo \
         devuelva; si se le cierra la ventana o se le acaba el tiempo, omaBOT se la vuelve a \
         ofrecer sin que hagas nada. No pidas credenciales en el chat ni intentes resolver el \
         bloqueo por tu cuenta. Si responde que no, no insistas.",
        json!({
            "type":"object",
            "properties":{
                "url":{"type":"string","maxLength":2048,"description":"Página HTTP(S) de un dominio permitido donde debe empezar la persona."},
                "reason":{"type":"string","enum":["login","2fa","captcha"]},
                "purpose":{"type":"string","description":"Para qué lo necesitas, en pocas palabras y en infinitivo («descargar la factura de diciembre»). La persona lo lee en la tarjeta. Sin datos privados."}
            },
            "required":["url","reason"],
            "additionalProperties":false
        }),
        |ctx, args| async move {
            let args = parse_args::<Handoff>(args)?;
            let turn = ctx
                .hub
                .turn_of(ctx.bot.id)
                .0
                .ok_or("hace falta un turno en curso para ceder el navegador")?;
            let result = run(&ctx, &ctx.hub.browser, turn, args).await;
            ctx.hub.browser_handoff_working(ctx.bot.id, turn);
            result
        },
    )
}

/// Publica una tarjeta y espera su botón. `None`: nadie respondió a tiempo. La última opción es
/// siempre la negativa, con la que se resuelve al caducar.
async fn ask(
    ctx: &ToolCtx,
    approval: &Approval,
    text: String,
    options: Vec<String>,
    timeout: Duration,
    until: Instant,
) -> Result<Option<String>, String> {
    let left = until.saturating_duration_since(Instant::now());
    if left < LAST_CALL {
        return Ok(None);
    }
    let timeout = timeout.min(left);
    let (_, outcome) = ctx
        .hub
        .ask_human(
            &ctx.bot,
            text,
            options.clone(),
            Urgency::High,
            timeout,
            AskOptions {
                expires_in: Some(timeout),
                on_expiry: options.last().cloned(),
                approval: Some(approval.clone()),
                no_grant: true,
                source: Some(TOOL),
                seat_held: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|(_, message)| message)?;
    Ok(match outcome {
        AskOutcome::Answered(answer) => Some(answer),
        _ => None,
    })
}

fn check_live(ctx: &ToolCtx, host: &BrowserHost, turn: TurnId) -> Result<(), String> {
    if host.closed.load(Ordering::Acquire) || ctx.hub.turn_of(ctx.bot.id).0 != Some(turn) {
        return Err("el turno que pidió el traspaso ya no está en curso".into());
    }
    if !ctx
        .hub
        .bot(ctx.bot.id)
        .is_some_and(|bot| permissions::allows(&bot.capabilities, TOOL))
    {
        return Err("el bot ya no tiene permiso para usar el navegador".into());
    }
    Ok(())
}

/// Abre la página y devuelve el identificador de su ventana.
async fn open_visible(window: &mut cdp::Cdp, url: &Url) -> Result<Value, String> {
    // Solo se usa CDP para crear la ventana, saber si sigue abierta y cerrarla. No se adjunta
    // una sesión al destino, se habilitan eventos de página ni se recupera su URL final.
    window
        .browser_command("Browser.setDownloadBehavior", json!({"behavior":"deny"}))
        .await?;
    let target = window
        .browser_command(
            "Target.createTarget",
            json!({"url":url.as_str(),"newWindow":true}),
        )
        .await?;
    if !target["targetId"].is_string() {
        return Err("Chromium no devolvió una ventana".into());
    }
    let shown = window
        .browser_command(
            "Browser.getWindowForTarget",
            json!({"targetId":target["targetId"]}),
        )
        .await?;
    Ok(shown["windowId"].clone())
}

/// Vuelve cuando la persona cierra la ventana. Chromium sigue vivo sin ella mientras tenga la
/// tubería, así que no basta con esperar al proceso. Solo se consulta su tamaño. Al cerrarla,
/// Chromium olvida las cookies de sesión sin fecha; al cerrarlo omabotd, las conserva.
async fn window_closed(window: &mut cdp::Cdp, id: &Value) {
    loop {
        tokio::time::sleep(WINDOW_CHECK).await;
        if window
            .browser_command("Browser.getWindowBounds", json!({"windowId":id}))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Una ventana, desde que se abre hasta que se cierra. Solo falla si acaba el turno.
async fn use_window(
    ctx: &ToolCtx,
    host: &BrowserHost,
    approval: &Approval,
    errand: &Errand<'_>,
    url: &Url,
    until: Instant,
    mut ended: Pin<&mut impl Future<Output = ()>>,
) -> Result<Step, String> {
    let failed = |why: String| {
        tracing::warn!(bot = %ctx.bot.id, "no se pudo abrir la ventana de la cesión: {why}");
        Ok(Step::Again(Card::Failed(why)))
    };
    let opened = async {
        let screen = match &host.screen {
            Some(screen) => screen.clone(),
            None => desktop::environment().await?,
        };
        let profile = host.profile(ctx.bot.id)?;
        keep_no_passwords(&profile)?;
        cdp::Cdp::start(&host.program, &profile, Some(screen)).await
    };
    let mut window = match opened.await {
        Ok(window) => window,
        Err(why) => return failed(why),
    };
    let startup = tokio::select! {
        biased;
        _ = &mut ended => {
            window.close().await;
            return Err(ENDED.into());
        }
        // El plazo de la persona empieza al publicar su tarjeta, no al arrancar Chromium.
        result = tokio::time::timeout(IO_TIME, open_visible(&mut window, url)) =>
            result.unwrap_or_else(|_| Err("Chromium no arrancó a tiempo".into())),
    };
    let id = match startup {
        Ok(id) => id,
        Err(why) => {
            window.close().await;
            return failed(if why == cdp::PIPE_ERROR {
                "Chromium se cerró nada más arrancar".into()
            } else {
                why
            });
        }
    };
    let person = async {
        let options = [RETURN, MORE, UNABLE].map(str::to_owned).to_vec();
        loop {
            let text = errand.in_control();
            let time = host.handoff_timeout;
            return Ok(
                match ask(ctx, approval, text, options.clone(), time, until)
                    .await?
                    .as_deref()
                {
                    Some(MORE) => continue,
                    Some(RETURN) => Step::Returned,
                    Some(_) => Step::Unable,
                    None => Step::Again(Card::Expired),
                },
            );
        }
    };
    let step = tokio::select! {
        biased;
        _ = &mut ended => Err(ENDED.to_owned()),
        _ = window_closed(&mut window, &id) => Ok(Step::Again(Card::Closed)),
        step = person => step,
    };
    let clean = window.close().await;
    match step? {
        // Sin un cierre ordenado, la sesión puede no haberse guardado.
        Step::Returned if !clean => {
            failed("Chromium no se cerró bien y puede faltar lo último".into())
        }
        step => Ok(step),
    }
}

/// Lo que se escribe en la ventana es de la persona: el perfil del bot no guarda contraseñas ni
/// recuerda formularios, y Chromium tampoco se lo ofrece encima de la página.
fn keep_no_passwords(profile: &Path) -> Result<(), String> {
    let error = |_| "no se pudo preparar el perfil del navegador".to_owned();
    let dir = profile.join("Default");
    private_dir(&dir)?;
    let file = dir.join("Preferences");
    let mut preferences = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    preferences["credentials_enable_service"] = json!(false);
    for (group, key) in [
        ("profile", "password_manager_enabled"),
        ("autofill", "profile_enabled"),
        ("autofill", "credit_card_enabled"),
    ] {
        if !preferences[group].is_object() {
            preferences[group] = json!({});
        }
        preferences[group][key] = json!(false);
    }
    let draft = dir.join("Preferences.omabot");
    fs::write(&draft, preferences.to_string())
        .and_then(|()| fs::set_permissions(&draft, fs::Permissions::from_mode(0o600)))
        .and_then(|()| fs::rename(&draft, &file))
        .map_err(error)
}

/// Un «no» vale para toda la web, con cifrado o sin él.
fn refusal(approval: &Approval) -> Approval {
    let host = Url::parse(&approval.scope)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    Approval {
        action: approval.action.clone(),
        scope: host.unwrap_or_else(|| approval.scope.clone()),
    }
}

/// La persona no sigue: el bot lo sabe y no puede volver a pedirlo en este turno.
fn stop(ctx: &ToolCtx, approval: &Approval, answer: Option<&str>) -> String {
    ctx.hub.remember_denial(ctx.bot.id, &refusal(approval));
    let what = match answer {
        Some(LATER) => "La persona ha dicho «Ahora no»",
        Some(_) => "La persona ha dicho «No he podido»",
        None => "La persona no ha respondido a tiempo",
    };
    format!(
        "{what}: no se ha completado el acceso a {}. No vuelvas a pedirlo en este turno ni pidas \
         credenciales en el chat. Sigue con lo que no dependa de ello y cuéntale qué queda \
         pendiente; podrás pedirlo otra vez cuando ella te diga que ya puede.",
        approval.scope
    )
}

async fn run(
    ctx: &ToolCtx,
    host: &BrowserHost,
    turn: TurnId,
    args: Handoff,
) -> Result<ToolOutput, String> {
    check_live(ctx, host, turn)?;
    if ctx.hub.turn_info(ctx.bot.id).unattended() {
        return Err("el traspaso requiere un turno atendido por la persona".into());
    }
    let network = host.network.as_ref().map_err(Clone::clone)?;
    let url = network.url(&args.url)?;
    let approval = Approval {
        action: HANDOFF_QUESTION.into(),
        scope: url.origin().ascii_serialization(),
    };
    if ctx.hub.denied_in_turn(ctx.bot.id, &refusal(&approval)) {
        return Err("la persona ya ha dicho en este turno que no; no insistas".into());
    }
    let errand = Errand {
        bot: &ctx.bot.name,
        site: site(&url),
        reason: args.reason,
        purpose: purpose(ctx, args.purpose),
    };
    // El turno deja su plaza durante toda la cesión y la recupera una sola vez, con la ventana ya
    // cerrada: ni sus plazos ni sus botones esperan a que otro bot termine. Hasta entonces la
    // herramienta no responde y el bot no actúa.
    let seat = ctx.hub.pause_turn_seat(ctx.bot.id);
    let result = cede(ctx, host, turn, network, url, &approval, &errand).await;
    if let Some(seat) = seat
        && !seat.resume().await
    {
        return result.and(Err(ENDED.into()));
    }
    result
}

/// La cesión entera, con el turno en pausa.
async fn cede(
    ctx: &ToolCtx,
    host: &BrowserHost,
    turn: TurnId,
    network: &Network,
    url: Url,
    approval: &Approval,
    errand: &Errand<'_>,
) -> Result<ToolOutput, String> {
    let slot = host.slot(ctx.bot.id);
    let mut locked = slot
        .try_lock()
        .map_err(|_| "el navegador de este bot ya está ocupado")?;
    let ended = ctx.hub.turn_ended(turn);
    tokio::pin!(ended);
    let until = Instant::now() + TOTAL_TIME;
    let mut card = Card::First;
    loop {
        let text = errand.text(&card);
        let answer = tokio::select! {
            biased;
            _ = &mut ended => return Err(ENDED.into()),
            answer = ask(ctx, approval, text, card.options(), CONSENT_TIME, until) => answer?,
        };
        match answer.as_deref() {
            Some(TAKE | AGAIN) => {}
            Some(RETURN) => break,
            other => return Err(stop(ctx, approval, other)),
        }
        check_live(ctx, host, turn)?;
        if let Some(session) = locked.take()
            && !session.close().await
        {
            card = Card::Failed("el navegador del bot no se cerró bien".into());
            continue;
        }
        check_live(ctx, host, turn)?;
        let window = use_window(ctx, host, approval, errand, &url, until, ended.as_mut());
        match window.await? {
            Step::Returned => break,
            Step::Unable => return Err(stop(ctx, approval, Some(UNABLE))),
            Step::Again(next) => card = next,
        }
    }
    let profile = host.profile(ctx.bot.id)?;
    check_live(ctx, host, turn)?;
    let mut session = tokio::time::timeout(IO_TIME, Session::start(&host.program, &profile))
        .await
        .map_err(|_| "Chromium sin ventana no arrancó dentro del plazo")??;
    // Nueva pestaña inspeccionable, nunca la de la persona ni sus campos. Solo se
    // vuelve por GET a la URL anterior al traspaso, sin importar la URL final humana.
    let navigated =
        tokio::time::timeout(IO_TIME, session.navigate(network, Visit::get(url), false)).await;
    if !matches!(navigated, Ok(Ok(()))) {
        session.close().await;
        return Err(
            "se devolvió el navegador, pero no se pudo reabrir la página; usa browser_open".into(),
        );
    }
    *locked = Some(session);
    Ok(ToolOutput::text(
        "La persona ha terminado y te devuelve el navegador, abierto sin ventana con el mismo perfil. Comprueba el resultado con browser_read y sigue por donde ibas.",
    ))
}

#[cfg(test)]
mod tests;
