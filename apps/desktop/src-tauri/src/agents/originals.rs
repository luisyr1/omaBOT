//! La página solo recibe avisos numerados. Los originales se quedan en memoria
//! durante la vista previa y vuelven al daemon solo por selección individual.

use std::sync::atomic::{AtomicUsize, Ordering};

use omabot_proto::agent_import::{Destination, Exposure, ImportedAgent, Original};
use serde::Serialize;

#[derive(Default, Serialize)]
pub(super) struct Protected {
    pub(super) notices: Vec<Notice>,
    #[serde(skip)]
    files: Vec<Original>,
}

#[derive(Serialize)]
pub(super) struct Notice {
    pub(super) number: usize,
    allowed: bool,
}

impl Protected {
    pub(super) fn withhold(&mut self, destination: Destination, text: String, exposure: Exposure) {
        // Una selección atrasada no sirve para la siguiente lectura del mismo origen.
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let allowed = exposure == Exposure::Review;
        self.notices.push(Notice { number, allowed });
        if allowed {
            self.files.push(Original {
                number,
                destination,
                text,
            });
        }
    }

    pub(super) fn select(
        &self,
        agent: &mut ImportedAgent,
        selected: &[usize],
    ) -> Result<(), &'static str> {
        const INVALID: &str = "Vuelve a leer la carpeta para elegir los ficheros.";
        if !agent.originals.is_empty() || selected.len() > self.files.len() {
            return Err(INVALID);
        }
        agent.bind_edits();
        let mut seen = std::collections::HashSet::new();
        for &number in selected {
            if !seen.insert(number) {
                return Err(INVALID);
            }
            let file = self
                .files
                .iter()
                .find(|f| f.number == number)
                .ok_or(INVALID)?;
            agent.confirmed.push(file.confirmation(&agent.origin));
            agent.originals.push(file.clone());
        }
        Ok(())
    }
}
