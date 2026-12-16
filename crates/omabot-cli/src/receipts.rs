//! Verifica el libro de recibos y exporta un prefijo comprobado como JSONL.
use std::io::{self, Write};

use omabot_proto::{
    BotId, RECEIPT_GENESIS, ReceiptActor, ReceiptContent, ReceiptHead, Reply, Request, receipt_hash,
};

use crate::{Conn, Res, unexpected};

pub fn run(args: &[String]) -> Res<()> {
    match args {
        [verb] if verb == "verificar" || verb == "verify" => {
            let head = verified_head(&mut Conn::open()?)?;
            println!(
                "Cadena íntegra. {} recibos. SHA-256 final {}",
                head.seq, head.hash
            );
            Ok(())
        }
        [verb] if verb == "exportar" => export(&mut Conn::open()?, io::stdout().lock()),
        _ => Err("Uso: omabot recibos verificar|exportar".into()),
    }
}

fn verified_head(conn: &mut Conn) -> Res<ReceiptHead> {
    let verification = match conn.request(Request::VerifyReceipts)? {
        Reply::ReceiptsVerified { verification } => verification,
        other => return Err(unexpected(&other)),
    };
    if let Some(problem) = verification.problem {
        return Err(format!("La cadena de recibos no es íntegra. {problem}"));
    }
    Ok(verification.head)
}

fn export(conn: &mut Conn, mut out: impl Write) -> Res<()> {
    let head = verified_head(conn)?;
    let header = serde_json::json!({ "format": "omabot-receipts-v1", "head": head });
    writeln!(out, "{header}").map_err(|e| e.to_string())?;
    let mut after = 0i64;
    let mut previous = RECEIPT_GENESIS.to_owned();
    let changed =
        "La cadena cambió durante la exportación. Descarta el fichero y vuelve a intentarlo.";
    while after < head.seq {
        let receipts = match conn.request(Request::ListReceipts {
            before: None,
            after: Some(after),
            through: Some(head.seq),
        })? {
            Reply::Receipts { receipts, .. } => receipts,
            other => return Err(unexpected(&other)),
        };
        if receipts.is_empty() {
            return Err(changed.into());
        }
        for receipt in receipts {
            let content = serde_json::to_string(&receipt.content).map_err(|e| e.to_string())?;
            if after.checked_add(1) != Some(receipt.content.seq)
                || receipt.previous_hash != previous
                || receipt_hash(&previous, &content) != receipt.hash
            {
                return Err(changed.into());
            }
            serde_json::to_writer(&mut out, &receipt).map_err(|e| e.to_string())?;
            writeln!(out).map_err(|e| e.to_string())?;
            after = receipt.content.seq;
            previous = receipt.hash;
        }
    }
    if after != head.seq || previous != head.hash {
        return Err(changed.into());
    }
    out.flush().map_err(|e| e.to_string())
}

const AUDIT_USAGE: &str = "Uso: omabot audit [--bot BOT] [--type TIPO] [--since FECHA] [--json]";

fn since_ms(value: &str) -> Res<i64> {
    let invalid =
        |_| "Fecha inválida: usa AAAA-MM-DD (UTC) o una fecha y hora RFC 3339.".to_owned();
    let timestamp = if value.len() == 10 {
        let date = value.parse::<jiff::civil::Date>().map_err(invalid)?;
        format!("{date}T00:00:00Z").parse::<jiff::Timestamp>()
    } else {
        value.parse::<jiff::Timestamp>()
    };
    Ok(timestamp.map_err(invalid)?.as_millisecond())
}

pub fn audit(args: &[String]) -> Res<()> {
    // Conserva los alias publicados del libro verificable.
    if matches!(args, [verb] if matches!(verb.as_str(), "verify" | "verificar" | "exportar")) {
        return run(args);
    }
    let (mut bot, mut kind, mut since, mut json) = (None, None, None, false);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = |args: &mut std::slice::Iter<'_, String>| {
            args.next()
                .filter(|s| !s.starts_with("--"))
                .cloned()
                .ok_or_else(|| AUDIT_USAGE.to_owned())
        };
        match flag.as_str() {
            "--bot" if bot.is_none() => bot = Some(value(&mut args)?),
            "--type" if kind.is_none() => kind = Some(value(&mut args)?),
            "--since" if since.is_none() => since = Some(since_ms(&value(&mut args)?)?),
            "--json" if !json => json = true,
            _ => return Err(AUDIT_USAGE.into()),
        }
    }

    let mut conn = Conn::open()?;
    // El UUID sigue permitiendo consultar un bot que ya se ha borrado.
    let bot = bot
        .as_deref()
        .map(|reference| {
            reference
                .parse::<BotId>()
                .or_else(|_| crate::bot_by_ref(&mut conn, reference).map(|b| b.id))
        })
        .transpose()?;
    let kind = kind
        .as_deref()
        .map(|s| s.strip_prefix("audit.").unwrap_or(s));
    let out = io::stdout().lock();
    query(&mut conn, out, bot, kind, since, json)
}

fn query(
    conn: &mut Conn,
    mut out: impl Write,
    bot: Option<BotId>,
    kind: Option<&str>,
    since: Option<i64>,
    json: bool,
) -> Res<()> {
    let mut after = 0;
    let mut through = None;
    let mut any = false;
    let write = |error: io::Error| error.to_string();
    if json {
        write!(out, "[").map_err(write)?;
    }
    loop {
        let (receipts, head) = match conn.request(Request::ListReceipts {
            before: None,
            after: Some(after),
            through,
        })? {
            Reply::Receipts { receipts, head } => (receipts, head),
            other => return Err(unexpected(&other)),
        };
        let end = *through.get_or_insert(head.seq);
        if after == end {
            break;
        }
        if receipts.is_empty() {
            return Err("Faltan recibos. Ejecuta omabot audit verify.".into());
        }
        for receipt in receipts {
            let item = receipt.content;
            if after.checked_add(1) != Some(item.seq) || item.seq > end {
                return Err(
                    "El libro de recibos cambió o tiene un hueco. Ejecuta omabot audit verify."
                        .into(),
                );
            }
            after = item.seq;
            if bot.is_some_and(|id| item.bot_id != Some(id))
                || kind.is_some_and(|action| item.action != action)
                || since.is_some_and(|ms| item.at_ms < ms)
            {
                continue;
            }
            if json {
                if any {
                    write!(out, ",").map_err(write)?;
                }
                serde_json::to_writer(&mut out, &item).map_err(|e| e.to_string())?;
            } else {
                writeln!(out, "{}", audit_line(&item)).map_err(write)?;
            }
            any = true;
        }
        if after == end {
            break;
        }
    }
    if json {
        writeln!(out, "]").map_err(write)?;
    } else if !any {
        writeln!(out, "No hay entradas de auditoría que coincidan.").map_err(write)?;
    }
    out.flush().map_err(write)
}

fn audit_line(item: &ReceiptContent) -> String {
    let at = jiff::Timestamp::from_millisecond(item.at_ms)
        .map_or_else(|_| item.at_ms.to_string(), |t| t.to_string());
    let actor = match item.actor {
        Some(ReceiptActor::Human) => "humano",
        Some(ReceiptActor::Bot) => "bot",
        Some(ReceiptActor::Client) => "cliente",
        Some(ReceiptActor::Daemon) => "daemon",
        None => "sin atribuir",
    };
    let mut line = format!(
        "#{}  {at}  audit.{}  {}  [{actor}]",
        item.seq, item.action, item.outcome
    );
    for value in [
        item.operation.clone(),
        item.bot_id.map(|id| format!("bot={id}")),
        item.task_id.map(|id| format!("tarea={id}")),
        item.reference.map(|id| format!("ref={id}")),
        item.pr_number.map(|number| format!("PR #{number}")),
    ]
    .into_iter()
    .flatten()
    {
        line.push_str("  ");
        line.push_str(&value);
    }
    line
}
