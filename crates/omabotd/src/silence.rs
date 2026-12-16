//! Turnos que pueden acabar en silencio (#348) y en una sesión aparte (#350).
//!
//! Un turno automático (una rutina; las rondas de #219 siguen la misma convención) puede no
//! tener nada que contar. Entonces el bot responde exactamente [`NO_REPLY`] (o nada) y el
//! daemon no publica nada: ni su respuesta ni el aviso que lo despertó. Solo cuenta la
//! respuesta **entera**: un texto que lleva `NO_REPLY` entre otras cosas se publica tal cual.
//!
//! Lo que dice cómo corre un turno así es un [`TurnMode`]; el `Hub` lo apunta por turno al
//! lanzarlo (ver `hub/quiet.rs`). Aquí solo está lo puro.

/// Respuesta con la que un bot dice que no tiene nada útil que contar: no se publica.
pub const NO_REPLY: &str = "NO_REPLY";

/// Adornos que se toleran alrededor del marcador (comillas, negritas, un punto final).
fn decoration(c: char) -> bool {
    c == '`' || c == '*' || c == '"' || c == '.' || c.is_whitespace()
}

/// ¿Es una respuesta de «nada que decir»? Vacía o exactamente `NO_REPLY` (sin distinguir
/// mayúsculas, con comillas, puntos o espacios alrededor).
pub fn is_silent(text: &str) -> bool {
    let t = text.trim().trim_matches(decoration);
    t.is_empty() || t.eq_ignore_ascii_case(NO_REPLY)
}

/// Los avisos ya publicados solo silencian el marcador, no un fallo por salida vacía.
pub fn is_no_reply(text: &str) -> bool {
    text.trim_matches(decoration).eq_ignore_ascii_case(NO_REPLY)
}

/// ¿Puede el texto que lleva escrito el bot acabar siendo silencioso? Mientras sí, sus
/// trozos no se emiten en vivo; en cuanto deja de poder serlo, se suelta todo de golpe.
pub fn may_become_silent(partial: &str) -> bool {
    let core = partial.trim_matches(decoration);
    core.len() <= NO_REPLY.len()
        && NO_REPLY
            .get(..core.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(core))
}

/// Cómo corre un turno automático.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnMode {
    /// Retiene el streaming mientras pueda ser `NO_REPLY`. La publicación del aviso se
    /// decide aparte al lanzar el turno.
    pub may_be_silent: bool,
    /// En una sesión del motor nueva que no se guarda: el turno no entra en la conversación
    /// del bot con la persona.
    pub fresh_session: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_answer_is_silent() {
        for quiet in [
            "",
            "  ",
            "NO_REPLY",
            "no_reply",
            "`NO_REPLY`",
            "**NO_REPLY**.",
            "\"NO_REPLY\"\n",
        ] {
            assert!(is_silent(quiet), "{quiet:?}");
        }
        for loud in [
            "NO_REPLY: pero hay una cosa",
            "Todo en orden. NO_REPLY",
            "Hay 3 issues nuevas",
            "NO",
        ] {
            assert!(!is_silent(loud), "{loud:?}");
        }
    }

    #[test]
    fn held_back_while_it_can_still_be_silent() {
        for p in [
            "",
            "N",
            "NO_",
            "`no_rep",
            "NO_REPLY",
            "NO_REPLY.",
            " **NO_REPLY** ",
        ] {
            assert!(may_become_silent(p), "{p:?}");
        }
        for p in ["Hola", "NO_REPLYx", "NO_REPLY y algo", "NOPE", "Ñ"] {
            assert!(!may_become_silent(p), "{p:?}");
        }
    }
}
