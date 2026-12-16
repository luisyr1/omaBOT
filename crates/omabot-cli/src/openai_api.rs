use omabot_proto::{Reply, Request};

use crate::{Conn, Res, unexpected};

pub fn cmd_api(args: &[String]) -> Res<()> {
    let req = match args {
        [] => Request::OpenAiApiStatus,
        [arg] if arg == "estado" => Request::OpenAiApiStatus,
        [arg] if arg == "activar" => Request::OpenAiApiConfigure {
            enabled: true,
            port: None,
        },
        [arg, port] if arg == "activar" => Request::OpenAiApiConfigure {
            enabled: true,
            port: Some(port.parse().map_err(|_| "puerto inválido (0–65535)")?),
        },
        [arg] if arg == "desactivar" => Request::OpenAiApiConfigure {
            enabled: false,
            port: None,
        },
        [arg] if arg == "token" => Request::OpenAiApiToken,
        _ => return Err("uso: omabot api [estado|activar [PUERTO]|desactivar|token]".into()),
    };
    match Conn::open()?.request(req)? {
        Reply::OpenAiApiStatus { status } => match status.base_url {
            Some(url) => println!("API local activa en {url}"),
            None if status.enabled => println!("API local activada, pero no está escuchando."),
            None => println!("API local desactivada."),
        },
        Reply::OpenAiApiToken { token } => println!("{}", token.expose()),
        other => return Err(unexpected(&other)),
    }
    Ok(())
}
