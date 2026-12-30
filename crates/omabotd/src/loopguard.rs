//! Guardián de bucles (#58): un turno que repite la misma herramienta con los mismos
//! argumentos y falla igual varias veces seguidas está atascado, y se para.
//!
//! - «Igual» es la misma herramienta, el mismo resumen de argumentos (el `detail` del motor)
//!   y la misma salida de error. Un éxito, o un fallo distinto, corta la racha: sondear
//!   también es trabajar.
//! - Una salida que el motor pudo recortar (llega al tope [`MAX_TOOL_OUTPUT`]) no cuenta:
//!   lo cortado podría ser distinto.
//! - El límite sale de [`ENV_LOOP_LIMIT`] (3 por defecto; `0` lo apaga). Al llegar, el daemon
//!   **avisa** (#361): lo apunta en la línea de tiempo y, si el motor deja dirigir el turno, se
//!   lo dice al bot dentro del propio turno. Si la siguiente llamada vuelve a fallar igual, corta
//!   el turno, lo deja como fallido con el motivo y se lo dice al bot (un aviso en su canal, sin
//!   turno) y al Coordinador.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

use omabot_engines::MAX_TOOL_OUTPUT;

/// Variable con el número de fallos idénticos seguidos que dan el aviso; uno más corta el turno
/// (`0`: apagado).
pub(crate) const ENV_LOOP_LIMIT: &str = "OMABOT_LOOP_LIMIT";
/// Fallos idénticos seguidos que dan el aviso, por defecto.
pub(crate) const DEFAULT_LOOP_LIMIT: usize = 3;
/// Usos de herramientas sin resultado que se recuerdan (las llamadas en paralelo).
const MAX_PENDING: usize = 64;
/// Largo del trozo de salida que se cita en el aviso.
const QUOTE: usize = 300;

/// Límite de [`ENV_LOOP_LIMIT`], o el por defecto si no está o no es un número.
pub(crate) fn limit_from_env() -> usize {
    match std::env::var(ENV_LOOP_LIMIT) {
        Ok(v) => v.trim().parse().unwrap_or_else(|_| {
            tracing::warn!("{ENV_LOOP_LIMIT}: se esperaba un número; se usa {DEFAULT_LOOP_LIMIT}");
            DEFAULT_LOOP_LIMIT
        }),
        Err(_) => DEFAULT_LOOP_LIMIT,
    }
}

/// Qué dice el guardián tras un resultado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// La racha llega al límite: se avisa al bot (#361).
    Warn(Stuck),
    /// Pasa del límite: se corta el turno.
    Cut(Stuck),
}

/// Un turno atascado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stuck {
    pub tool: String,
    pub detail: String,
    /// Principio de la salida de error (sin redactar).
    pub output: String,
    pub times: usize,
}

/// Racha de fallos idénticos de un turno.
#[derive(Debug)]
pub(crate) struct LoopGuard {
    limit: usize,
    pending: VecDeque<(String, String)>,
    last: Option<u64>,
    streak: usize,
}

impl LoopGuard {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            pending: VecDeque::new(),
            last: None,
            streak: 0,
        }
    }

    /// El motor usa `tool` con estos argumentos (resumidos).
    pub(crate) fn tool_use(&mut self, tool: &str, detail: &str) {
        if self.pending.len() >= MAX_PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back((tool.to_owned(), detail.to_owned()));
    }

    /// Resultado de `tool`. Al llegar la racha al límite, [`Verdict::Warn`]; al pasarlo,
    /// [`Verdict::Cut`].
    pub(crate) fn tool_result(
        &mut self,
        tool: &str,
        output: &str,
        is_error: bool,
    ) -> Option<Verdict> {
        let detail = self
            .pending
            .iter()
            .position(|(t, _)| t == tool)
            .and_then(|i| self.pending.remove(i))
            .map(|(_, d)| d)
            .unwrap_or_default();
        if self.limit == 0 {
            return None;
        }
        if !is_error {
            self.success();
            return None;
        }
        // Recortada por el motor: no se sabe si es igual.
        if output.len() + '…'.len_utf8() > MAX_TOOL_OUTPUT && output.ends_with('…') {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (tool, detail.as_str(), output.trim()).hash(&mut h);
        let key = h.finish();
        if self.last == Some(key) {
            self.streak += 1;
        } else {
            self.last = Some(key);
            self.streak = 1;
        }
        if self.streak < self.limit {
            return None;
        }
        let stuck = Stuck {
            tool: tool.to_owned(),
            detail,
            output: output.trim().chars().take(QUOTE).collect(),
            times: self.streak,
        };
        Some(if self.streak == self.limit {
            Verdict::Warn(stuck)
        } else {
            Verdict::Cut(stuck)
        })
    }

    /// Una operación MCP completada reinicia la racha sin consumir una herramienta pendiente.
    pub(crate) fn success(&mut self) {
        self.last = None;
        self.streak = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(v: Option<Verdict>) -> bool {
        matches!(v, Some(Verdict::Cut(_)))
    }

    fn warned(v: Option<Verdict>) -> bool {
        matches!(v, Some(Verdict::Warn(_)))
    }

    /// #361: tres llamadas idénticas con el mismo error avisan; la cuarta corta.
    #[test]
    fn three_identical_failures_warn_and_the_fourth_cuts() {
        let mut g = LoopGuard::new(3);
        for i in 1..=2 {
            g.tool_use("Bash", "cargo build");
            assert!(
                g.tool_result("Bash", "error: no existe", true).is_none(),
                "intento {i}"
            );
        }
        g.tool_use("Bash", "cargo build");
        let Some(Verdict::Warn(w)) = g.tool_result("Bash", "error: no existe", true) else {
            panic!("la tercera avisa")
        };
        assert_eq!((w.times, w.detail.as_str()), (3, "cargo build"));
        g.tool_use("Bash", "cargo build");
        let Some(Verdict::Cut(stuck)) = g.tool_result("Bash", "error: no existe", true) else {
            panic!("la cuarta corta")
        };
        assert_eq!(stuck.times, 4);
        assert_eq!(stuck.detail, "cargo build");
    }

    #[test]
    fn a_success_or_a_different_failure_breaks_the_streak() {
        let mut g = LoopGuard::new(3);
        let fail = |g: &mut LoopGuard, detail: &str, out: &str| {
            g.tool_use("Bash", detail);
            g.tool_result("Bash", out, true)
        };
        assert!(fail(&mut g, "a", "x").is_none());
        assert!(fail(&mut g, "a", "x").is_none());
        g.tool_use("Bash", "a");
        assert!(g.tool_result("Bash", "ok", false).is_none());
        assert!(fail(&mut g, "a", "x").is_none());
        assert!(fail(&mut g, "a", "x").is_none());
        // Otra salida: no es la misma racha.
        assert!(fail(&mut g, "a", "y").is_none());
        // Otros argumentos, tampoco.
        assert!(fail(&mut g, "b", "y").is_none());
        assert!(fail(&mut g, "b", "y").is_none());
        assert!(warned(fail(&mut g, "b", "y")));
        // Tras el aviso, un éxito también corta la racha.
        g.tool_use("Bash", "b");
        assert!(g.tool_result("Bash", "ok", false).is_none());
        assert!(fail(&mut g, "b", "y").is_none());
    }

    #[test]
    fn mcp_success_resets_the_streak_without_consuming_an_active_tool() {
        let mut g = LoopGuard::new(3);
        let fail = |g: &mut LoopGuard| {
            g.tool_use("Bash", "cargo check");
            g.tool_result("Bash", "same error", true)
        };
        assert!(fail(&mut g).is_none());
        assert!(fail(&mut g).is_none());
        g.tool_use("Read", "still running");
        g.success();
        assert!(fail(&mut g).is_none());
        assert!(fail(&mut g).is_none());
        assert!(warned(fail(&mut g)));
        assert!(
            g.pending
                .iter()
                .any(|pending| pending.0 == "Read" && pending.1 == "still running")
        );
    }

    #[test]
    fn clipped_output_does_not_count_and_zero_turns_it_off() {
        let mut g = LoopGuard::new(2);
        let long = omabot_engines::clip_tool_output(&"x".repeat(MAX_TOOL_OUTPUT * 2));
        for _ in 0..5 {
            g.tool_use("Bash", "a");
            assert!(g.tool_result("Bash", &long, true).is_none());
        }
        let mut off = LoopGuard::new(0);
        for _ in 0..5 {
            off.tool_use("Bash", "a");
            assert!(off.tool_result("Bash", "x", true).is_none());
        }
    }

    #[test]
    fn parallel_calls_keep_their_own_arguments() {
        let mut g = LoopGuard::new(2);
        g.tool_use("Bash", "a");
        g.tool_use("Read", "/x");
        assert!(g.tool_result("Read", "no existe", true).is_none());
        assert!(g.tool_result("Bash", "fallo", true).is_none());
        g.tool_use("Bash", "a");
        assert!(warned(g.tool_result("Bash", "fallo", true)));
        g.tool_use("Bash", "a");
        assert!(cut(g.tool_result("Bash", "fallo", true)));
    }
}
