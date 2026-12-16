use omabot_proto::{Reply, Request, SecretString};

use crate::{Conn, Res, secrets::read_secret, unexpected};

pub fn cmd_webhooks(args: &[String]) -> Res<()> {
    let req = match args.split_first() {
        None => Request::ForgeWebhookStatus,
        Some((arg, [])) if arg == "estado" => Request::ForgeWebhookStatus,
        Some((arg, [])) if arg == "complementos" => Request::ListPlugins,
        Some((arg, [])) if arg == "desactivar" => Request::ForgeWebhookDisable,
        Some((arg, [plugin, repos, tail @ ..])) if arg == "activar" && tail.len() <= 1 => {
            let bind = tail
                .first()
                .map(|addr| addr.parse().map_err(|_| "dirección IP y puerto inválidos"))
                .transpose()?;
            Request::ForgeWebhookEnable {
                plugin: plugin.clone(),
                repos: repos.split(',').map(str::to_owned).collect(),
                bind,
                secret: SecretString::new(read_secret("Secreto del webhook (no se muestra): ")?),
            }
        }
        _ => return Err(
            "uso: omabot webhooks [estado|complementos|activar ID REPO[,REPO…] [DIRECCION:PUERTO]|desactivar]"
                .into(),
        ),
    };
    let reply = Conn::open()?.request(req)?;
    let status = match reply {
        Reply::ForgeWebhookStatus { status } => status,
        Reply::Plugins { plugins } => {
            for plugin in plugins.into_iter().filter(|p| p.enabled) {
                println!(
                    "{}  {}  {}",
                    plugin.id,
                    plugin.kind.as_str(),
                    plugin.display_name
                );
            }
            return Ok(());
        }
        other => return Err(unexpected(&other)),
    };
    match status.url {
        Some(url) => println!("Receptor de webhooks activo en {url}"),
        None if status.enabled => println!("Receptor activado, pero no está escuchando."),
        None => println!("Receptor de webhooks desactivado."),
    }
    if status.enabled {
        println!("Complemento de forja {}", status.plugin.unwrap_or_default());
        println!("Repositorios {}", status.repos.join(", "));
    }
    Ok(())
}
