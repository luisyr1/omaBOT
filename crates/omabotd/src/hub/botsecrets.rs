//! Secretos de los bots (#340).
//!
//! - `secret_request` (capacidad `secrets`, nunca por defecto) deja una pregunta con
//!   [`Question::secret`]: la app la pinta como una tarjeta con un campo enmascarado y va a la
//!   bandeja «Te necesita» como cualquier pregunta.
//! - La persona manda el valor con `provide_secret`: va **directo** al llavero (ADR 0006), en
//!   una entrada propia del bot (`omaBOT · <bot> · <NOMBRE>`, referencia opaca en
//!   `bot_secrets`), y la pregunta se responde con «guardado como `$NOMBRE`». El valor no se
//!   guarda en SQLite, no sale en eventos, mensajes, línea de tiempo ni log, y no llega al
//!   contexto del modelo.
//! - En cada turno del bot (salvo las rondas de solo lectura), el daemon lee sus secretos del
//!   llavero y los pasa como variables de entorno **solo** al proceso de su motor; el prompt de
//!   sistema lista los nombres y para qué son, nunca los valores.
//! - Cada valor leído o guardado pasa a la lista de secretos vivos de la redacción: si el bot
//!   lo repite, sale como `[redactado]` en el chat, la línea de tiempo y el log, y
//!   `attach_file` y `channel_post` se niegan a publicar algo que lo contenga.
//! - Revocar (app, `omabot secretos revocar`) borra la entrada del llavero y la fila; borrar
//!   el bot borra todos los suyos.

use omabot_proto::{
    Bot, BotId, BotSecret, ErrorCode, Event, MAX_BOT_SECRETS, MAX_SECRET_VALUE_BYTES,
    MIN_SECRET_VALUE_CHARS, QuestionId, QuestionState, Reply, SecretString, now_ms,
};

use super::{After, Failure, Hub, bad, not_found};
use crate::redact;

/// Respuesta con la que se resuelve una petición de secreto atendida: lo único que ve el bot.
pub(crate) fn saved_answer(name: &str) -> String {
    format!("guardado como ${name}")
}

/// Por qué `value` no sirve como secreto, o `None` si sirve.
pub(super) fn value_error(value: &str) -> Option<String> {
    if value.is_empty() {
        return Some("el secreto está vacío".into());
    }
    if value.len() > MAX_SECRET_VALUE_BYTES {
        return Some(format!(
            "el secreto no puede pasar de {} KiB",
            MAX_SECRET_VALUE_BYTES / 1024
        ));
    }
    if value.chars().count() < MIN_SECRET_VALUE_CHARS {
        return Some(format!(
            "el secreto es demasiado corto: con menos de {MIN_SECRET_VALUE_CHARS} caracteres no se \
             podría tapar si el bot lo repite"
        ));
    }
    // Un marcador de redacción o de asteriscos no es el secreto, es lo que queda de él.
    if value.contains(redact::MARK)
        || value.contains("[redactado")
        || value.chars().all(|c| c == '*' || c == '•')
    {
        return Some("eso parece un secreto tapado, no el valor".into());
    }
    if value.contains('\0') {
        return Some("el secreto no puede llevar el carácter nulo".into());
    }
    None
}

impl Hub {
    /// Secretos guardados de un bot (sin valores).
    pub(crate) fn list_bot_secrets(&self, bot_id: BotId) -> Result<Vec<BotSecret>, Failure> {
        self.dbx(|s| s.get_bot(bot_id))?
            .ok_or_else(|| not_found(format!("no existe el bot {bot_id}")))?;
        self.dbx(|s| s.bot_secrets(bot_id))
    }

    /// `provide_secret`: guarda en el llavero el valor de la petición de secreto `id` y la
    /// responde con «guardado como `$NOMBRE`». Si el `secret_request` sigue esperando, le llega
    /// esa respuesta; si no, al bot le llega como mensaje (con su turno).
    pub(crate) async fn provide_secret(
        &self,
        id: QuestionId,
        value: SecretString,
    ) -> Result<(Reply, After), Failure> {
        let q = self
            .dbx(|s| s.get_question(id))?
            .ok_or_else(|| not_found(format!("no existe la pregunta {id}")))?;
        let Some(ask) = q.secret.clone() else {
            return Err(bad(
                "esa pregunta no pide un secreto: respóndela con answer_question",
            ));
        };
        if q.state != QuestionState::Pending {
            return Err((
                ErrorCode::Conflict,
                "esa petición de secreto ya no está pendiente".into(),
            ));
        }
        let value = value.expose().trim();
        if let Some(why) = value_error(value) {
            return Err(bad(why));
        }
        let bot = self
            .dbx(|s| s.get_bot(q.bot_id))?
            .ok_or_else(|| not_found("el bot que lo pidió ya no está en el equipo"))?;
        let existing = self.dbx(|s| s.bot_secret_ref(bot.id, &ask.name))?;
        if existing.is_none() && self.dbx(|s| s.bot_secrets(bot.id))?.len() >= MAX_BOT_SECRETS {
            return Err(bad(format!(
                "{} ya tiene {MAX_BOT_SECRETS} secretos: revoca alguno antes",
                bot.name
            )));
        }
        // Desde ya, la redacción lo conoce (antes de que llegue a ningún proceso).
        self.timeline.remember_secret(value);
        let reference = existing.unwrap_or_else(crate::secrets::new_reference);
        let label = format!("omaBOT · {} · {}", bot.name, ask.name);
        {
            let (reference, value) = (reference.clone(), value.to_owned());
            self.with_secrets(move |s| s.set(&reference, &label, &value))
                .await?;
        }
        let now = now_ms();
        let secret = BotSecret {
            name: ask.name.clone(),
            purpose: ask.purpose.clone(),
            scope: ask.scope.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.dbx(|s| s.upsert_bot_secret(bot.id, &secret, &reference))?;
        tracing::info!(bot = %bot.id, name = %ask.name, "secreto guardado en el llavero");
        self.emit(Event::BotSecretsChanged { bot_id: bot.id });
        self.settle_question(id, saved_answer(&ask.name), None)
    }

    /// Revoca el secreto `name` de un bot: lo borra del llavero y de la lista. Sus turnos
    /// siguientes ya no lo reciben (el que esté en marcha lo conserva hasta acabar).
    pub(crate) async fn revoke_bot_secret(
        &self,
        bot_id: BotId,
        name: &str,
    ) -> Result<Vec<BotSecret>, Failure> {
        let name = name.trim().to_owned();
        self.dbx(|s| s.get_bot(bot_id))?
            .ok_or_else(|| not_found(format!("no existe el bot {bot_id}")))?;
        let reference = self
            .dbx(|s| s.bot_secret_ref(bot_id, &name))?
            .ok_or_else(|| not_found(format!("ese bot no tiene el secreto {name}")))?;
        // Primero el llavero: si falla, la fila sigue y se puede reintentar.
        self.with_secrets(move |s| s.delete(&reference)).await?;
        self.dbx(|s| s.delete_bot_secret(bot_id, &name))?;
        tracing::info!(bot = %bot_id, name = %name, "secreto revocado");
        self.emit(Event::BotSecretsChanged { bot_id });
        self.dbx(|s| s.bot_secrets(bot_id))
    }

    /// Borra del llavero los secretos de un bot que se acaba de borrar (en segundo plano: el
    /// llavero puede tardar).
    pub(super) fn forget_bot_secrets(&self, bot_id: BotId) {
        let refs = match self.db(|s| s.delete_bot_secrets(bot_id)) {
            Ok(refs) if !refs.is_empty() => refs,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(bot = %bot_id, "no se pudieron olvidar sus secretos: {e}");
                return;
            }
        };
        let store = self.secrets.clone();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        rt.spawn_blocking(move || {
            for r in refs {
                if let Err(e) = store.delete(&r) {
                    tracing::warn!(bot = %bot_id, "no se pudo borrar un secreto del llavero: {e}");
                }
            }
        });
    }

    /// Variables de entorno con los secretos del bot para el proceso de su motor. Cada valor
    /// leído pasa a la redacción. Uno que ya no esté en el llavero se salta con un aviso.
    pub(crate) async fn secret_env(&self, bot: &Bot) -> Vec<(String, String)> {
        let refs = match self.db(|s| s.bot_secret_refs(bot.id)) {
            Ok(refs) => refs,
            Err(e) => {
                tracing::warn!(bot = %bot.id, "no se pudieron leer sus secretos: {e}");
                return Vec::new();
            }
        };
        let mut env = Vec::new();
        for (name, reference) in refs {
            match self
                .read_secret_for(Some(reference), "entorno_motor", Some(bot.id))
                .await
            {
                Ok(Some(value)) => {
                    env.push((name, value));
                }
                Ok(None) => {
                    tracing::warn!(bot = %bot.id, %name, "el secreto ya no está en el llavero")
                }
                Err(_) => {} // `with_secrets` ya lo ha apuntado.
            }
        }
        env
    }

    /// Sección del prompt de sistema con los secretos del bot: nombres y para qué, nunca
    /// valores. Vacía si no tiene.
    pub(crate) fn secrets_section(&self, bot: &Bot) -> String {
        let list = self.db(|s| s.bot_secrets(bot.id)).unwrap_or_default();
        if list.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "\n\n# Secretos\n\nLa persona te ha dado estos secretos. Los tienes como variables de \
             entorno en las órdenes que ejecutes; tú solo ves su nombre:\n",
        );
        for s in &list {
            out.push_str(&format!("\n- `${}`", s.name));
            if !s.purpose.is_empty() {
                out.push_str(&format!(": {}", s.purpose));
            }
            if !s.scope.is_empty() {
                out.push_str(&format!(" ({})", s.scope));
            }
        }
        out.push_str(
            "\n\nÚsalos por su variable (`$NOMBRE`). No imprimas su valor, no lo copies a \
             ficheros, mensajes ni commits y no lo mandes a otros bots. Si te falta uno, pídelo \
             con `secret_request`; nunca pidas que te lo peguen en el chat.",
        );
        out
    }

    /// Antes de publicar se bloquea por valor vivo o por patrón, sin citar la coincidencia.
    pub(crate) fn check_bot_publication(&self, text: &str) -> Result<(), Failure> {
        if redact::holds_secret(text.as_bytes(), &redact::KnownSecrets::known_secrets(self)) {
            return Err((
                ErrorCode::Forbidden,
                "el mensaje lleva un posible secreto: no se publica. Quítalo y nombra la \
                 variable ($NOMBRE) en su lugar"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Último límite de los textos controlados por omaBOT. No toca el entorno, el directorio
    /// de trabajo ni las credenciales de transporte de MCP.
    pub(super) fn model_turn(&self, mut turn: omabot_engines::Turn) -> omabot_engines::Turn {
        let known = redact::KnownSecrets::known_secrets(self);
        turn.prompt = redact::redact(&turn.prompt, &known).into_owned();
        if let Some(system) = &mut turn.system_prompt {
            *system = redact::redact(system, &known).into_owned();
        }
        turn
    }

    /// Al arrancar: lee del llavero los secretos guardados de todos los bots (como mucho
    /// [`PRELOAD_LIMIT`]) y los pasa a la redacción, para que un eco se tape aunque ese secreto
    /// aún no se haya leído en esta ejecución. Solo apunta en el log cuántos. Devuelve cuántos
    /// ha cargado.
    pub(crate) async fn preload_bot_secrets(&self) -> usize {
        let refs = match self.db(|s| s.all_bot_secret_refs(PRELOAD_LIMIT)) {
            Ok(refs) if refs.is_empty() => return 0,
            Ok(refs) => refs,
            Err(e) => {
                tracing::warn!("no se pudieron leer los secretos de los bots: {e}");
                return 0;
            }
        };
        let total = refs.len();
        // Una sola tarea bloqueante para todas las lecturas del llavero.
        let values = self
            .with_secrets(move |s| {
                let mut values = Vec::new();
                for r in &refs {
                    // Uno que falle no impide cargar los demás.
                    if let Ok(Some(v)) = s.get(r) {
                        values.push(v);
                    }
                }
                Ok(values)
            })
            .await
            .unwrap_or_default();
        for v in &values {
            self.timeline.remember_secret(v);
        }
        if values.len() < total {
            tracing::warn!(
                cargados = values.len(),
                total,
                "algunos secretos de los bots no están en el llavero"
            );
        } else {
            tracing::info!(
                cargados = values.len(),
                "secretos de los bots listos para redactar"
            );
        }
        values.len()
    }

    /// Tapa en el texto de un bot los secretos vivos que repita tal cual (sin patrones).
    pub(crate) fn mask_live_secrets(&self, text: &str) -> String {
        redact::redact_known(text, &crate::redact::KnownSecrets::known_secrets(self)).into_owned()
    }
}

/// Secretos de bots que se cargan como mucho al arrancar ([`Hub::preload_bot_secrets`]):
/// `MAX_BOT_SECRETS` por bot para un equipo grande.
const PRELOAD_LIMIT: usize = 64 * omabot_proto::MAX_BOT_SECRETS;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{CAP_SECRETS, Request};
    use serde_json::json;
    use std::sync::Arc;

    /// Valor ficticio, partido para que ningún escáner lo tome por uno real.
    const VALUE: &str = concat!("valor-de-", "prueba-", "1234567");

    async fn next_question(events: &mut crate::hub::EventRx) -> omabot_proto::Question {
        loop {
            if let Event::QuestionAsked { question } = events.recv().await.unwrap() {
                return question;
            }
        }
    }

    async fn request(hub: &Arc<Hub>, bot: &Bot, args: serde_json::Value) -> Reply {
        hub.tools.call_as(hub, bot, "secret_request", args).await
    }

    #[test]
    fn values_are_checked() {
        assert!(value_error(VALUE).is_none());
        for bad in [
            "",
            "corto",
            "[redactado]",
            "**********",
            &"x".repeat(17 * 1024),
        ] {
            assert!(value_error(bad).is_some(), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_value_goes_to_the_keyring_and_the_bot_only_gets_the_name() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[CAP_SECRETS]);
        let mut events = hub.subscribe();
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move {
                request(
                    &hub,
                    &bot,
                    json!({"name": "NOTION_TOKEN", "purpose": "leer tu base de lecturas",
                           "scope": "notion.so", "timeout_s": 10}),
                )
                .await
            })
        };
        let q = next_question(&mut events).await;
        let ask = q.secret.clone().expect("petición de secreto");
        assert_eq!(ask.name, "NOTION_TOKEN");
        assert_eq!(ask.scope, "notion.so");

        // Por texto solo se puede rechazar: nunca se guarda una respuesta con el valor.
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: VALUE.into(),
                grant: None,
            })
            .await;
        let msg = err_result(r);
        assert!(!msg.contains(VALUE), "{msg}");

        let (r, _) = hub
            .handle(Request::ProvideSecret {
                question_id: q.id,
                value: SecretString::new(format!("  {VALUE}\n")),
            })
            .await;
        let Reply::Question { question } = r else {
            panic!("{r:?}")
        };
        assert_eq!(
            question.answer.as_deref(),
            Some("guardado como $NOTION_TOKEN")
        );
        let (text, data) = ok_result(call.await.unwrap());
        assert!(
            text.contains("$NOTION_TOKEN") && !text.contains(VALUE),
            "{text}"
        );
        assert_eq!(data["status"], "saved");

        // En el llavero del bot, en la lista sin valor y en el entorno de su motor.
        let list = hub.list_bot_secrets(bot.id).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].purpose, "leer tu base de lecturas");
        let env = hub.secret_env(&bot).await;
        assert_eq!(env, [("NOTION_TOKEN".to_owned(), VALUE.to_owned())]);
        let (Reply::Receipts { receipts, .. }, _) = hub
            .handle(Request::ListReceipts {
                before: None,
                after: None,
                through: None,
            })
            .await
        else {
            panic!("faltan recibos de secretos")
        };
        assert!(receipts.iter().any(|r| r.content.action == "secreto"
            && r.content.operation.as_deref() == Some("entorno_motor")
            && r.content.outcome == "leido"
            && r.content.bot_id == Some(bot.id)
            && r.content.actor == Some(omabot_proto::ReceiptActor::Bot)));
        let serialized = serde_json::to_string(&receipts).unwrap();
        assert!(!serialized.contains(VALUE) && !serialized.contains("NOTION_TOKEN"));
        assert!(hub.secrets_section(&bot).contains("`$NOTION_TOKEN`"));
        assert!(!hub.secrets_section(&bot).contains(VALUE));
        // Otro bot no lo recibe.
        let other = hub.test_bot("Otro", &[]);
        assert!(hub.secret_env(&other).await.is_empty());

        // Ya respondida: no se puede volver a dar.
        let (r, _) = hub
            .handle(Request::ProvideSecret {
                question_id: q.id,
                value: SecretString::new(VALUE),
            })
            .await;
        err_result(r);

        // Nada de lo guardado o anunciado lleva el valor.
        let log = hub
            .db(|s| s.events_after(0, 10_000))
            .unwrap()
            .into_iter()
            .map(|e| serde_json::to_string(&e.event).unwrap())
            .collect::<String>();
        assert!(!log.contains(VALUE));
        let questions = hub.db(|s| s.list_questions(false)).unwrap();
        assert!(!format!("{questions:?}").contains(VALUE));

        // Revocar lo borra del llavero.
        let left = hub.revoke_bot_secret(bot.id, "NOTION_TOKEN").await.unwrap();
        assert!(left.is_empty());
        assert!(hub.secret_env(&bot).await.is_empty());
        assert!(hub.revoke_bot_secret(bot.id, "NOTION_TOKEN").await.is_err());
    }

    #[tokio::test]
    async fn after_a_restart_stored_secrets_are_masked_before_anyone_reads_them() {
        // Lo que dejó guardado una ejecución anterior: la entrada del llavero y su fila.
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[CAP_SECRETS]);
        let reference = crate::secrets::new_reference();
        hub.secrets
            .set(&reference, "omaBOT · Agenda · NOTION_TOKEN", VALUE)
            .unwrap();
        let secret = BotSecret {
            name: "NOTION_TOKEN".into(),
            purpose: "leer tus lecturas".into(),
            scope: String::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        hub.db(|s| s.upsert_bot_secret(bot.id, &secret, &reference))
            .unwrap();
        // Una referencia sin entrada en el llavero no impide cargar las demás.
        let gone = BotSecret {
            name: "OTRO_TOKEN".into(),
            ..secret.clone()
        };
        hub.db(|s| s.upsert_bot_secret(bot.id, &gone, "referencia-perdida"))
            .unwrap();

        let echo = format!("la clave es {VALUE}");
        assert!(hub.mask_live_secrets(&echo).contains(VALUE));

        assert_eq!(hub.preload_bot_secrets().await, 1);
        let masked = hub.mask_live_secrets(&echo);
        assert!(!masked.contains(VALUE), "{masked}");
        assert!(hub.check_bot_publication(&echo).is_err());
    }

    #[tokio::test]
    async fn only_with_the_capability_and_valid_names() {
        let hub = Hub::for_tests();
        let plain = hub.test_bot("Sin", &[]);
        err_result(
            request(
                &hub,
                &plain,
                json!({"name": "NOTION_TOKEN", "purpose": "x", "timeout_s": 0}),
            )
            .await,
        );
        let bot = hub.test_bot("Con", &[CAP_SECRETS]);
        for bad in [
            json!({"name": "notion", "purpose": "x"}),
            json!({"name": "LD_PRELOAD", "purpose": "x"}),
            json!({"name": "PATH", "purpose": "x"}),
            json!({"name": "TOKEN", "purpose": "  "}),
            json!({"name": "TOKEN"}),
        ] {
            err_result(request(&hub, &bot, bad).await);
        }
        // Sin respuesta a tiempo, sigue pendiente; caduca como «No».
        let (text, data) = ok_result(
            request(
                &hub,
                &bot,
                json!({"name": "TOKEN", "purpose": "probar", "timeout_s": 0}),
            )
            .await,
        );
        assert_eq!(data["status"], "pending", "{text}");
        // Entra en la bandeja «Te necesita» como petición de secreto.
        let (items, _) = hub.attention().unwrap();
        assert!(
            items
                .iter()
                .any(|i| i.source == "secret_request" && i.title.contains("$TOKEN")),
            "{items:?}"
        );
        // La lista del bot (secret_list) está vacía.
        let (text, _) = ok_result(
            hub.tools
                .call_as(&hub, &bot, "secret_list", json!({}))
                .await,
        );
        assert!(text.contains("ningún secreto"), "{text}");
    }

    /// Pide y da un secreto como lo harían el bot y la persona; atiende el turno del aviso.
    async fn grant(hub: &Arc<Hub>, bot: &Bot, name: &str) {
        let (_, data) = ok_result(
            request(
                hub,
                bot,
                json!({"name": name, "purpose": "probar", "timeout_s": 0}),
            )
            .await,
        );
        let id: QuestionId = serde_json::from_value(data["question_id"].clone()).unwrap();
        let (r, after) = hub
            .handle(Request::ProvideSecret {
                question_id: id,
                value: SecretString::new(VALUE),
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        // Nadie esperaba ya: le llega como mensaje, con su turno.
        let After::RunTurn(job) = after else {
            panic!("esperaba el turno del aviso")
        };
        hub.clone().run_turn(job).await;
    }

    /// Mensaje de la persona al canal directo de `bot`, con su turno hasta el final.
    async fn say(hub: &Arc<Hub>, bot: &Bot, text: &str) -> omabot_proto::Message {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        hub.clone().run_turn(job).await;
        hub.db(|s| s.get_message(reply_id))
            .unwrap()
            .expect("respuesta")
    }

    #[tokio::test]
    async fn the_engine_gets_the_variable_and_every_echo_is_masked() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[CAP_SECRETS]);
        grant(&hub, &bot, "NOTION_TOKEN").await;

        // El motor lo recibe en su entorno; si lo repite, en el chat sale tapado.
        let reply = say(&hub, &bot, "/env NOTION_TOKEN").await;
        assert!(
            reply.text.contains("NOTION_TOKEN vale [redactado]"),
            "{}",
            reply.text
        );
        // El prompt de sistema solo trae el nombre.
        let reply = say(&hub, &bot, "/system").await;
        assert!(
            reply.text.contains("`$NOTION_TOKEN`: probar"),
            "{}",
            reply.text
        );
        assert!(!reply.text.contains(VALUE));
        // Otro bot no lo recibe.
        let other = hub.test_bot("Otro", &[]);
        let reply = say(&hub, &other, "/env NOTION_TOKEN").await;
        assert_eq!(reply.text, "(sin NOTION_TOKEN)");

        // En ningún destino: mensajes, eventos, línea de tiempo, preguntas, búsqueda ni log.
        let mut everything = String::new();
        for ch in hub.db(|s| s.list_channels()).unwrap() {
            for m in hub.db(|s| s.recent_messages(ch.id, 500)).unwrap() {
                everything.push_str(&m.text);
            }
        }
        for e in hub.db(|s| s.events_after(0, 10_000)).unwrap() {
            everything.push_str(&serde_json::to_string(&e.event).unwrap());
        }
        for b in [bot.id, other.id] {
            for e in hub.db(|s| s.bot_timeline(b, None, 500)).unwrap().0 {
                everything.push_str(&serde_json::to_string(&e).unwrap());
            }
        }
        everything.push_str(&format!(
            "{:?}",
            hub.db(|s| s.list_questions(false)).unwrap()
        ));
        assert!(everything.contains("NOTION_TOKEN"));
        assert!(!everything.contains(VALUE), "el valor se ha colado");
        // El log del daemon redacta los secretos vivos del hub (ver `logging.rs`).
        assert!(!crate::redact::redact_process(&format!("x {VALUE} y")).contains(VALUE));
    }

    #[tokio::test]
    async fn live_secrets_are_masked_and_refused_in_posts_and_files() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[CAP_SECRETS]);
        grant(&hub, &bot, "NOTION_TOKEN").await;
        let other = hub.test_bot("Otro", &[]);
        assert_eq!(
            hub.mask_live_secrets(&format!("el valor es {VALUE}.")),
            "el valor es [redactado]."
        );
        assert!(hub.check_bot_publication(&format!("A={VALUE}\n")).is_err());
        assert!(hub.check_bot_publication("nada que ver").is_ok());

        // `channel_post` (y `bot_send`) se niegan, sin citar el valor.
        let Err((code, msg)) = hub.post_from_bot(&bot, "general", format!("toma {VALUE}"), None)
        else {
            panic!("se esperaba un rechazo")
        };
        assert_eq!(code, ErrorCode::Forbidden);
        assert!(!msg.contains(VALUE), "{msg}");
        for text in [VALUE, concat!("pass", "word=ejemplo-ficticio")] {
            let (code, msg) = hub.send_from_bot(&bot, other.id, text.into()).unwrap_err();
            assert_eq!(code, ErrorCode::Forbidden);
            assert!(!msg.contains(text));
        }

        // `attach_file` no adjunta un fichero que lo lleve.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), format!("A={VALUE}\n")).unwrap();
        std::fs::write(dir.path().join("notas.txt"), "nada secreto").unwrap();
        super::super::lock(&hub.turn_files).insert(
            bot.id,
            super::super::TurnFileSlot {
                reply_id: uuid::Uuid::now_v7(),
                cwd: Some(dir.path().to_path_buf()),
                worktree_identity: None,
                project_read: None,
                files: Vec::new(),
            },
        );
        let Err((code, msg)) = hub.attach_from_bot(&bot, ".env") else {
            panic!("se esperaba un rechazo")
        };
        assert_eq!(code, ErrorCode::Forbidden);
        assert!(!msg.contains(VALUE), "{msg}");
        assert!(msg.contains("no se adjunta"), "{msg}");
        assert_eq!(
            std::fs::read_dir(hub.config.data_dir.join("attachments/.uploads"))
                .unwrap()
                .count(),
            0
        );
        hub.attach_from_bot(&bot, "notas.txt").unwrap();
    }
}
