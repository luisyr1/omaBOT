//! Cesión temporal del perfil al Chromium visible. No se conecta a ninguna página humana.

use omabot_proto::{Approval, Urgency};

use crate::hub::TurnId;
use reqwest::Url;

use super::*;

pub(crate) const TOOL: &str = "browser_handoff";
pub(crate) const HANDOFF_QUESTION: &str = "browser_handoff_control";
const TAKE: &str = "Tomar el control";
const RETURN: &str = "Devolver";
const CANCEL: &str = "Cancelar";
const CONSENT_TIME: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    url: String,
    reason: Reason,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Login,
    #[serde(rename = "2fa")]
    TwoFactor,
    Captcha,
}

impl Reason {
    fn description(&self) -> &'static str {
        match self {
            Self::Login => "iniciar sesión",
            Self::TwoFactor => "completar la autenticación en dos pasos",
            Self::Captcha => "resolver el CAPTCHA",
        }
    }
}

pub(super) fn tool() -> Tool {
    Tool::new(
        TOOL,
        "Pide a la persona que tome el navegador para un login, 2FA o CAPTCHA. Espera a que lo          devuelva. No pidas credenciales en el chat ni intentes resolver el bloqueo por tu cuenta.",
        json!({
            "type":"object",
            "properties":{
                "url":{"type":"string","maxLength":2048,"description":"Página HTTP(S) de un dominio permitido donde debe empezar la persona."},
                "reason":{"type":"string","enum":["login","2fa","captcha"]}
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

async fn ask(
    ctx: &ToolCtx,
    origin: &str,
    text: String,
    button: &str,
    timeout: Duration,
) -> Result<bool, String> {
    let (_, outcome) = ctx
        .hub
        .ask_human(
            &ctx.bot,
            text,
            vec![button.into(), CANCEL.into()],
            Urgency::High,
            timeout,
            AskOptions {
                expires_in: Some(timeout),
                on_expiry: Some(CANCEL.into()),
                approval: Some(Approval {
                    action: HANDOFF_QUESTION.into(),
                    scope: origin.into(),
                }),
                no_grant: true,
                source: Some(TOOL),
                ..Default::default()
            },
        )
        .await
        .map_err(|(_, message)| message)?;
    Ok(outcome == AskOutcome::Answered(button.into()))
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

async fn open_visible(window: &mut cdp::Cdp, url: &Url) -> Result<(), String> {
    // Solo se usa CDP para crear la ventana y cerrarla. No se adjunta una sesión
    // al destino, se habilitan eventos de página ni se recupera su URL final.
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
    Ok(())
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
    let origin = url.origin().ascii_serialization();
    let slot = host.slot(ctx.bot.id);
    let mut locked = slot
        .try_lock()
        .map_err(|_| "el navegador de este bot ya está ocupado")?;
    let profile = host.profile(ctx.bot.id)?;
    let ended = ctx.hub.turn_ended(turn);
    tokio::pin!(ended);
    let consent = tokio::select! {
        biased;
        _ = &mut ended => return Err("el turno del traspaso terminó".into()),
        answer = ask(
            ctx, &origin, format!(
                "El bot necesita que uses Chromium para {} en {origin}.                  La ventana usará el perfil de este bot, con conexión normal.                  Comprueba la dirección en Chromium y escribe solo allí.",
                args.reason.description()
            ), TAKE, CONSENT_TIME,
        ) => answer?,
    };
    if !consent {
        return Err("el traspaso del navegador se canceló o caducó".into());
    }
    check_live(ctx, host, turn)?;
    if let Some(session) = locked.take()
        && !session.close().await
    {
        return Err(
            "Chromium sin ventana no se cerró limpiamente; no se inició el traspaso".into(),
        );
    }
    check_live(ctx, host, turn)?;

    let mut window = cdp::Cdp::start(&host.program, &profile, true).await?;
    let startup = tokio::select! {
        biased;
        _ = &mut ended => Err("el turno del traspaso terminó".into()),
        // El plazo de la persona empieza al publicar «Devolver», no al arrancar Chromium.
        result = tokio::time::timeout(IO_TIME, open_visible(&mut window, &url)) =>
            result.unwrap_or_else(|_| Err("Chromium visible no arrancó dentro del plazo".into())),
    };
    if let Err(message) = startup {
        window.close().await;
        return Err(message);
    }
    let outcome = tokio::select! {
        biased;
        _ = &mut ended => Err("el turno del traspaso terminó".into()),
        _ = window.exited() => return Err("se cerró Chromium antes de pulsar «Devolver»".into()),
        answer = ask(
            ctx, &origin,
            format!("Estás usando el navegador del bot para {origin}. Cuando acabes, pulsa «Devolver» aquí sin cerrar Chromium. No escribas credenciales en omaBOT."),
            RETURN, host.handoff_timeout,
        ) => answer,
    };
    if !window.close().await {
        return Err("Chromium visible no se cerró limpiamente; no se retomó el navegador".into());
    }
    if !outcome? {
        return Err("el traspaso del navegador se canceló o caducó y se cerró la ventana".into());
    }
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
        "Navegador devuelto y abierto sin ventana con el mismo perfil. Comprueba el resultado con browser_read.",
    ))
}

#[cfg(test)]
mod tests;
