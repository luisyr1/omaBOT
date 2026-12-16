//! Reloj del turno (#337): fecha, hora y zona horaria local en cada turno.
//!
//! Claude Code sabe qué día es por su cuenta; los motores HTTP, Codex o ACP, no. El daemon
//! añade al **final del mensaje del turno** una línea con la fecha, la hora local, el nombre
//! IANA de la zona y su desfase con UTC. Va en el mensaje y no en el prompt de sistema para
//! no cambiar el prefijo estable en cada turno (la caché de prompts del proveedor).
//!
//! Las funciones reciben la hora (con su zona) para probarlas con un reloj fijo.

use jiff::ZonedDateTime;
use jiff::civil::Weekday;

/// Cómo empieza la línea del reloj. [`split_turn_clock`] la reconoce por este prefijo.
const CLOCK_PREFIX: &str = "[omaBOT · ahora: ";

fn weekday_es(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "lunes",
        Weekday::Tuesday => "martes",
        Weekday::Wednesday => "miércoles",
        Weekday::Thursday => "jueves",
        Weekday::Friday => "viernes",
        Weekday::Saturday => "sábado",
        Weekday::Sunday => "domingo",
    }
}

/// Línea del reloj para `now`: `[omaBOT · ahora: viernes 2026-12-04 10:32 (Europe/Madrid,
/// UTC+01:00)]`. Si la zona del sistema no tiene nombre IANA, lo dice.
pub fn turn_clock_line(now: &ZonedDateTime) -> String {
    let zone = now
        .time_zone()
        .iana_name()
        .unwrap_or("zona del sistema sin nombre IANA");
    format!(
        "{CLOCK_PREFIX}{} {} ({zone}, UTC{})]",
        weekday_es(now.weekday()),
        now.strftime("%Y-%m-%d %H:%M"),
        now.strftime("%:z"),
    )
}

/// `prompt` con la línea del reloj de `now` al final, separada por una línea en blanco.
pub fn with_turn_clock(prompt: &str, now: &ZonedDateTime) -> String {
    format!("{}\n\n{}", prompt.trim_end(), turn_clock_line(now))
}

/// Separa la línea del reloj del final de `prompt`, si la lleva: `(mensaje, reloj)`. La usa
/// el motor falso para que sus órdenes (`/system`, `/cwd`…) sigan funcionando.
pub fn split_turn_clock(prompt: &str) -> (&str, Option<&str>) {
    let trimmed = prompt.trim_end();
    match trimmed.rfind(CLOCK_PREFIX) {
        Some(at)
            if trimmed.ends_with(']')
                && !trimmed[at..].contains('\n')
                && (at == 0 || trimmed[..at].ends_with('\n')) =>
        {
            (trimmed[..at].trim_end(), Some(&trimmed[at..]))
        }
        _ => (prompt, None),
    }
}

/// Primera línea del bloque con el contexto que cambia en cada turno (#368).
pub const TURN_CONTEXT_MARKER: &str =
    "[omaBOT · contexto de este turno: lo añade omaBOT, no lo ha escrito quien te habla]";

/// `prompt` con el bloque de contexto del turno (`context`) al final, tras una línea en blanco
/// y [`TURN_CONTEXT_MARKER`] (#368). Va en el mensaje, no en el prompt de sistema, por lo
/// mismo que el reloj: que el prefijo estable no cambie de un turno a otro. Sin contexto,
/// `prompt` tal cual.
pub fn with_turn_context(prompt: &str, context: Option<&str>) -> String {
    match context.map(str::trim).filter(|c| !c.is_empty()) {
        Some(context) => format!(
            "{}\n\n{TURN_CONTEXT_MARKER}\n\n{context}",
            prompt.trim_end()
        ),
        None => prompt.to_owned(),
    }
}

/// Separa el bloque de contexto del turno del final de `prompt` (ya sin el reloj): `(mensaje,
/// contexto)`. La usa el motor falso.
pub fn split_turn_context(prompt: &str) -> (&str, Option<&str>) {
    let needle = format!("\n\n{TURN_CONTEXT_MARKER}\n\n");
    match prompt.rfind(&needle) {
        Some(at) => (&prompt[..at], Some(prompt[at + needle.len()..].trim_end())),
        None => match prompt.strip_prefix(&needle[2..]) {
            Some(rest) => ("", Some(rest.trim_end())),
            None => (prompt, None),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_context_goes_after_the_message_and_splits_back() {
        let p = with_turn_context("/system", Some("# Conversación reciente\n\n- hola"));
        assert!(
            p.starts_with("/system\n\n[omaBOT · contexto de este turno"),
            "{p}"
        );
        assert_eq!(
            split_turn_context(&p),
            ("/system", Some("# Conversación reciente\n\n- hola"))
        );
        assert_eq!(with_turn_context("hola", None), "hola");
        assert_eq!(with_turn_context("hola", Some("  ")), "hola");
        assert_eq!(split_turn_context("hola"), ("hola", None));
        // Con el reloj detrás, primero se aparta el reloj.
        let now: ZonedDateTime = "2026-12-04T10:32:45+01:00[Europe/Madrid]".parse().unwrap();
        let full = with_turn_clock(&p, &now);
        let (rest, clock) = split_turn_clock(&full);
        assert!(clock.is_some());
        assert_eq!(split_turn_context(rest).0, "/system");
    }

    fn madrid() -> ZonedDateTime {
        "2026-12-04T10:32:45+01:00[Europe/Madrid]".parse().unwrap()
    }

    #[test]
    fn line_has_weekday_date_time_zone_and_offset() {
        assert_eq!(
            turn_clock_line(&madrid()),
            "[omaBOT · ahora: viernes 2026-12-04 10:32 (Europe/Madrid, UTC+01:00)]"
        );
        // Otra zona y horario de verano: el mismo instante, otra fecha local.
        let ny: ZonedDateTime = "2026-07-05T23:05:00-04:00[America/New_York]"
            .parse()
            .unwrap();
        assert_eq!(
            turn_clock_line(&ny),
            "[omaBOT · ahora: domingo 2026-07-05 23:05 (America/New_York, UTC-04:00)]"
        );
        // Sin nombre IANA (desfase fijo), se dice.
        let fixed: ZonedDateTime = "2026-12-04T10:32:00+05:30[+05:30]".parse().unwrap();
        assert!(
            turn_clock_line(&fixed).contains("(zona del sistema sin nombre IANA, UTC+05:30)"),
            "{}",
            turn_clock_line(&fixed)
        );
    }

    #[test]
    fn clock_goes_last_and_splits_back() {
        let p = with_turn_clock("/system\n", &madrid());
        assert!(p.starts_with("/system\n\n[omaBOT · ahora: "), "{p}");
        let (msg, clock) = split_turn_clock(&p);
        assert_eq!(msg, "/system");
        assert_eq!(clock, Some(turn_clock_line(&madrid()).as_str()));
        // Sin reloj, el mensaje queda igual.
        assert_eq!(split_turn_clock("hola"), ("hola", None));
        // Una mención del prefijo dentro del texto no es el reloj.
        let inline = "dice [omaBOT · ahora: x] y sigue";
        assert_eq!(split_turn_clock(inline), (inline, None));
    }
}
