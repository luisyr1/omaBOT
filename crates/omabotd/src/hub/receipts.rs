//! Cola ordenada para la auditoría. El hub solo envía metadatos estructurados;
//! SQLite, SHA-256 y los recorridos completos viven en un hilo dedicado.

use omabot_proto::{
    BotId, ErrorCode, Event, ReceiptActor, ReceiptContent, Reply, Request, TaskId, now_ms,
};
use omabot_store::{Store, receipts::ReceiptReader};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Failure, Hub, approvals, lock, with_store};

#[derive(Clone)]
pub(crate) struct ReceiptDraft(ReceiptContent);

impl ReceiptDraft {
    pub(crate) fn new(action: &'static str, outcome: &'static str) -> Self {
        Self(ReceiptContent {
            seq: 0,
            at_ms: now_ms(),
            action: action.into(),
            outcome: outcome.into(),
            operation: None,
            bot_id: None,
            task_id: None,
            reference: None,
            pr_number: None,
            actor: Some(ReceiptActor::Daemon),
        })
    }

    pub(crate) fn with_outcome(mut self, outcome: &'static str) -> Self {
        self.0.outcome = outcome.into();
        self.0.at_ms = now_ms();
        self
    }

    pub(crate) fn operation(mut self, name: &'static str) -> Self {
        self.0.operation = Some(name.into());
        self
    }

    pub(crate) fn bot(mut self, bot: BotId) -> Self {
        self.0.bot_id = Some(bot);
        self.0.actor = Some(ReceiptActor::Bot);
        self
    }

    pub(crate) fn actor(mut self, actor: ReceiptActor) -> Self {
        self.0.actor = Some(actor);
        self
    }

    pub(crate) fn for_bot(mut self, bot: Option<BotId>) -> Self {
        self.0.bot_id = bot;
        self
    }

    pub(crate) fn task(mut self, task: Option<TaskId>) -> Self {
        self.0.task_id = task;
        self
    }

    pub(crate) fn reference(mut self, reference: Option<Uuid>) -> Self {
        self.0.reference = reference;
        self
    }

    pub(crate) fn pr(mut self, number: u64) -> Self {
        self.0.pr_number = Some(number);
        self
    }
}

/// Metadatos de peticiones administrativas. No se serializa la petición ni su respuesta.
pub(super) fn request_receipt(req: &Request) -> Option<ReceiptDraft> {
    use Request::*;
    let (action, operation, bot, reference) = match req {
        SavePlugin { id, kind, .. } if id.as_deref().is_none_or(str::is_empty) => {
            ("instalacion", kind.as_str(), None, None)
        }
        SavePlugin { kind, .. } => ("configuracion", kind.as_str(), None, None),
        DeletePlugin { .. } => ("configuracion", "retirar_complemento", None, None),
        ImportSkill { .. } | CreateSkill { .. } => ("instalacion", "skill", None, None),
        ImportTemplate { .. } => ("instalacion", "plantilla", None, None),
        DeleteSkill { .. } => ("configuracion", "retirar_skill", None, None),
        ApplyTeam { dry_run: false, .. } => ("configuracion", "equipo", None, None),
        CreateChannel(_) | UpdateChannel { .. } | ArchiveChannel { .. } => {
            ("configuracion", "canal", None, None)
        }
        CreateRoutine { .. } => ("configuracion", "crear_rutina", None, None),
        UpdateRoutine { id, .. } | SetRoutineEnabled { id, .. } | DeleteRoutine { id, .. } => {
            ("configuracion", "rutina", None, Some(*id))
        }
        AcceptRoutineProposal { id } => ("configuracion", "aceptar_rutina", None, Some(*id)),
        RejectRoutineProposal { id } => ("aprobacion", "rechazar_rutina", None, Some(*id)),
        DeleteBot { id, .. } => ("configuracion", "retirar_bot", Some(*id), None),
        SetBotSkills { bot_id, .. } => ("configuracion", "skills_activas", Some(*bot_id), None),
        UpdateBot { id, .. } | UpdateBotChecked { id, .. } | UpdateBotComposite { id, .. } => {
            ("configuracion", "bot", Some(*id), None)
        }
        AcceptBotProposal { id } | AcceptBotEdit { id } => {
            ("configuracion", "aceptar_propuesta", None, Some(*id))
        }
        RejectBotProposal { id } => ("aprobacion", "rechazar_propuesta", None, Some(*id)),
        RevertBot { bot_id, .. } => ("configuracion", "revertir_bot", Some(*bot_id), None),
        SetFront { bot_id, .. } => ("configuracion", "bot_principal", Some(*bot_id), None),
        PutBotFile { bot_id, .. } => ("configuracion", "archivo_bot", Some(*bot_id), None),
        PutUserFile { .. } => ("configuracion", "perfil", None, None),
        SetPermissionRules { bot_id, .. } | ApplyDeveloperPermissionRules { bot_id } => {
            ("configuracion", "reglas_permisos", Some(*bot_id), None)
        }
        SetApprovalReview { bot_id, .. } => {
            ("configuracion", "revision_permisos", Some(*bot_id), None)
        }
        SetPermissionMode { bot_id, .. } => ("configuracion", "modo_permisos", *bot_id, None),
        AskNextAutomaticPermission { .. } => ("configuracion", "preguntar_permiso", None, None),
        AnswerQuestionForTask { id, .. } => ("aprobacion", "conceder_para_tarea", None, Some(*id)),
        RevokeGrant { id } => ("aprobacion", "revocar_permiso", None, Some(*id)),
        SetEngineConfig { .. } => ("configuracion", "motor", None, None),
        SetClaudeSetupToken { .. } => ("configuracion", "credencial_motor", None, None),
        SetBotForgeToken { bot_id, .. } => {
            ("configuracion", "credencial_forja", Some(*bot_id), None)
        }
        TestPlugin { .. } => ("conexion", "forja", None, None),
        TestEngine { .. } => ("conexion", "motor", None, None),
        ProvideSecret { question_id, .. } => {
            ("configuracion", "guardar_secreto", None, Some(*question_id))
        }
        RevokeBotSecret { bot_id, .. } => ("configuracion", "revocar_secreto", Some(*bot_id), None),
        OpenAiApiToken => ("secreto", "entregar_token_api", None, None),
        OpenAiApiConfigure { .. } => ("configuracion", "api", None, None),
        GatewayConfigure { gateway, .. }
        | GatewayUpdateChat { gateway, .. }
        | GatewayRemove { gateway } => ("configuracion", gateway.as_str(), None, None),
        GatewayPair { gateway } | GatewayUnpair { gateway, .. } => {
            ("conexion", gateway.as_str(), None, None)
        }
        SetMemoryTidy { bot_id, .. } => ("configuracion", "limpieza_memoria", Some(*bot_id), None),
        SetFallback { bot_id, .. } => ("configuracion", "respaldo", Some(*bot_id), None),
        SetInjectionMode { bot_id, .. } => ("configuracion", "modo_inyeccion", Some(*bot_id), None),
        SetCompactionThreshold { bot_id, .. } => {
            ("configuracion", "compactacion", Some(*bot_id), None)
        }
        SetDiskThresholds { .. } => ("configuracion", "disco", None, None),
        SetRound { bot_id, .. } => ("configuracion", "ronda", Some(*bot_id), None),
        SetBriefConfig { .. } => ("configuracion", "parte_diario", None, None),
        SetUsageBudgets { .. } => ("configuracion", "presupuesto", None, None),
        _ => return None,
    };
    Some(
        ReceiptDraft::new(action, "iniciada")
            .operation(operation)
            .actor(ReceiptActor::Client)
            .for_bot(bot)
            .reference(reference),
    )
}

pub(super) fn request_result(
    draft: ReceiptDraft,
    reply: &Result<(Reply, super::After), Failure>,
) -> ReceiptDraft {
    let status = match reply {
        Ok((Reply::ConnectionTest { result }, _)) => outcome(result.ok),
        Ok(_) => "completada",
        Err((ErrorCode::Forbidden, _)) => "denegada",
        Err(_) => "fallida",
    };
    let draft = match reply {
        Ok((Reply::BotProposal { proposal } | Reply::BotProposalAccepted { proposal, .. }, _)) => {
            draft.for_bot(Some(proposal.bot_id))
        }
        Ok((Reply::Plugin { plugin }, _)) => draft.reference(plugin.id.parse().ok()),
        Ok((Reply::Routine { routine }, _)) => draft
            .for_bot(Some(routine.bot_id))
            .reference(Some(routine.id)),
        _ => draft,
    };
    draft.with_outcome(status)
}

pub(crate) fn outcome(ok: bool) -> &'static str {
    if ok { "completada" } else { "fallida" }
}

enum Job {
    Append(ReceiptContent, Option<oneshot::Sender<()>>),
    Page {
        before: Option<i64>,
        after: Option<i64>,
        through: Option<i64>,
        reply: oneshot::Sender<Result<Reply, Failure>>,
    },
    Verify(oneshot::Sender<Result<Reply, Failure>>),
}

pub(super) struct Receipts(Mutex<Option<Worker>>);

struct Worker {
    sender: Sender<Job>,
    thread: std::thread::JoinHandle<()>,
}

fn unavailable() -> Failure {
    (
        ErrorCode::Internal,
        "El libro de recibos no está disponible.".into(),
    )
}

fn io_failure(error: omabot_store::StoreError) -> Failure {
    tracing::error!(%error, "falló una operación del libro de recibos");
    (
        ErrorCode::Internal,
        "No se pudo leer o comprobar el libro de recibos.".into(),
    )
}

impl Receipts {
    pub(super) fn start(store: Arc<Mutex<Option<Store>>>) -> anyhow::Result<Self> {
        let reader = with_store(&store, ReceiptReader::open)?;
        let (sender, receive) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("omabot-recibos".into())
            .spawn(move || {
                let mut lost = false;
                while let Ok(job) = receive.recv() {
                    match job {
                        Job::Append(content, done) => {
                            // Serializa las escrituras con las del Hub. En WAL, otra
                            // conexión escritora puede invalidar una lectura pendiente
                            // de convertirse en escritura aunque haya busy_timeout.
                            let result = with_store(&store, |db| db.append_receipt(content));
                            if let Err(error) = result {
                                lost = true;
                                tracing::error!(%error, "no se pudo guardar un recibo");
                            }
                            if let Some(done) = done {
                                let _ = done.send(());
                            }
                        }
                        Job::Page {
                            before,
                            after,
                            through,
                            reply,
                        } => {
                            let result = match &reader {
                                Some(reader) => reader.page(before, after, through),
                                None => {
                                    with_store(&store, |db| db.receipt_page(before, after, through))
                                }
                            }
                            .map(|(receipts, head)| Reply::Receipts { receipts, head })
                            .map_err(io_failure);
                            let _ = reply.send(result);
                        }
                        Job::Verify(reply) => {
                            let result = match &reader {
                                Some(reader) => reader.verify(),
                                None => with_store(&store, Store::verify_receipts),
                            }
                            .map(|mut verification| {
                                if lost && verification.problem.is_none() {
                                    verification.problem = Some(
                                        "Este daemon no pudo guardar uno o más recibos.".into(),
                                    );
                                }
                                Reply::ReceiptsVerified { verification }
                            })
                            .map_err(io_failure);
                            let _ = reply.send(result);
                        }
                    }
                }
            })?;
        Ok(Self(Mutex::new(Some(Worker { sender, thread }))))
    }

    fn send(&self, job: Job) -> Result<(), Failure> {
        let worker = lock(&self.0);
        worker
            .as_ref()
            .ok_or_else(unavailable)?
            .sender
            .send(job)
            .map_err(|_| unavailable())
    }

    pub(super) async fn close(&self) {
        let worker = lock(&self.0).take();
        if let Some(Worker { sender, thread }) = worker {
            // Sin productores nuevos, el receptor acaba al consumir el último trabajo.
            // La cola vacía no basta: el hilo aún tiene el lector y comparte el escritor.
            drop(sender);
            if !matches!(
                tokio::task::spawn_blocking(move || thread.join()).await,
                Ok(Ok(()))
            ) {
                tracing::error!("no se pudo cerrar el hilo de recibos correctamente");
            }
        }
    }

    async fn request(
        &self,
        job: impl FnOnce(oneshot::Sender<Result<Reply, Failure>>) -> Job,
    ) -> Result<Reply, Failure> {
        let (send, receive) = oneshot::channel();
        self.send(job(send))?;
        receive.await.map_err(|_| unavailable())?
    }

    pub(super) async fn page(
        &self,
        before: Option<i64>,
        after: Option<i64>,
        through: Option<i64>,
    ) -> Result<Reply, Failure> {
        if before.is_some() && after.is_some()
            || before.is_some_and(|seq| seq < 1)
            || after.is_some_and(|seq| seq < 0)
            || through.is_some_and(|seq| seq < 0)
        {
            return Err(super::bad("cursores de recibos inválidos"));
        }
        self.request(|reply| Job::Page {
            before,
            after,
            through,
            reply,
        })
        .await
    }

    pub(super) async fn verify(&self) -> Result<Reply, Failure> {
        self.request(Job::Verify).await
    }
}

/// Clasificación conservadora de comandos que el motor notifica como observados.
fn sensitive_commands(command: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let parts = crate::floor::explain::explain_command(command, None).parts;
    parts.into_iter().filter_map(|part| {
        let (program, args) = part.words.split_first()?;
        let program = program.rsplit('/').next()?;
        if program == "git" {
            let mut args = args.iter();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-C" | "-c" | "--git-dir" | "--work-tree" | "--config-env" | "--namespace" => {
                        args.next();
                    }
                    flag if flag.starts_with('-') => {}
                    "push" => return Some(("push", "git")),
                    "merge" => return Some(("fusion", "git")),
                    _ => return None,
                }
            }
        }
        let sub = args
            .iter()
            .find(|arg| !arg.starts_with('-'))
            .map(String::as_str);
        match (program, sub) {
            ("npm" | "yarn" | "pnpm" | "bun", Some("install" | "add" | "ci"))
            | (
                "cargo" | "pip" | "pip3" | "apt" | "apt-get" | "flatpak" | "brew",
                Some("install"),
            )
            | ("uv", Some("pip" | "tool"))
                if program != "uv" || args.get(1).is_some_and(|s| s == "install") =>
            {
                Some(("instalacion", "gestor_paquetes"))
            }
            ("pacman", _) if args.iter().any(|arg| arg == "--sync" || arg == "-S") => {
                Some(("instalacion", "gestor_paquetes"))
            }
            _ => None,
        }
    })
}

impl Hub {
    /// Registra el intento y su resultado sin guardar las entradas o salidas del futuro.
    pub(crate) async fn receipt_action<T, E>(
        &self,
        draft: ReceiptDraft,
        action: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        self.persist_receipt(draft.clone()).await;
        let result = action.await;
        self.persist_receipt(draft.with_outcome(outcome(result.is_ok())))
            .await;
        result
    }

    pub(crate) fn receipt_engine_tool(
        &self,
        bot: BotId,
        tool: &str,
        command: Option<&str>,
        status: &'static str,
    ) {
        use omabot_proto::permissions::{ToolKind, tool_kind};
        let (turn, task) = self.turn_of(bot);
        let operation = match tool_kind(tool) {
            _ if tool == "command_execution" => "orden",
            ToolKind::Command => "orden",
            ToolKind::Path => "archivo",
            ToolKind::Url => "url",
            _ => "otra",
        };
        if operation == "orden"
            && let Some(command) = command
        {
            for (action, operation) in sensitive_commands(command) {
                self.receipt(
                    ReceiptDraft::new(action, "observada")
                        .operation(operation)
                        .bot(bot)
                        .task(task)
                        .reference(turn),
                );
            }
        }
        self.receipt(
            ReceiptDraft::new("herramienta_motor", status)
                .operation(operation)
                .bot(bot)
                .task(task)
                .reference(turn),
        );
    }

    pub(crate) fn receipt(&self, draft: ReceiptDraft) {
        if self.receipts.send(Job::Append(draft.0, None)).is_err() {
            tracing::error!("el libro de recibos se ha cerrado");
        }
    }

    pub(crate) async fn persist_receipt(&self, draft: ReceiptDraft) {
        let (send, receive) = oneshot::channel();
        if self
            .receipts
            .send(Job::Append(draft.0, Some(send)))
            .is_err()
            || receive.await.is_err()
        {
            tracing::error!("el libro de recibos se ha cerrado");
        }
    }

    pub(super) fn receipt_question_event(&self, event: &Event) {
        let (question, verdict) = match event {
            Event::QuestionAsked { question } => (question, "solicitada"),
            Event::QuestionExpired { question } => (question, "caducada"),
            Event::QuestionAnswered { question } => {
                let verdict = if question.granted_by.is_some() {
                    "concedida"
                } else if question
                    .answer
                    .as_deref()
                    .is_some_and(approvals::is_affirmative)
                {
                    "permitida"
                } else if question.approval.is_some()
                    || question
                        .answer
                        .as_deref()
                        .is_some_and(approvals::is_negative)
                {
                    "denegada"
                } else {
                    "respondida"
                };
                (question, verdict)
            }
            _ => return,
        };
        // Las preguntas también se usan para recabar aprobaciones sin metadatos
        // específicos. Nunca copiar el texto de la pregunta ni de la respuesta.
        self.receipt(
            ReceiptDraft::new("aprobacion", verdict)
                .operation(if question.approval.is_some() {
                    "permiso"
                } else {
                    "pregunta"
                })
                .bot(question.bot_id)
                .actor(match event {
                    Event::QuestionAnswered { .. } if question.granted_by.is_some() => {
                        ReceiptActor::Daemon
                    }
                    Event::QuestionAnswered { .. } => ReceiptActor::Human,
                    Event::QuestionExpired { .. } => ReceiptActor::Daemon,
                    _ => ReceiptActor::Bot,
                })
                .task(self.turn_of(question.bot_id).1)
                .reference(Some(question.id)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    use proptest::{prelude::*, test_runner::RngSeed};

    #[test]
    fn classifies_commands_without_retaining_arguments() {
        let cases = [
            (
                "env A=prueba git -C carpeta push origin rama",
                vec![("push", "git")],
            ),
            (
                "git merge rama && npm install paquete",
                vec![("fusion", "git"), ("instalacion", "gestor_paquetes")],
            ),
            (
                "uv tool install paquete",
                vec![("instalacion", "gestor_paquetes")],
            ),
            ("echo git push; git -c alias.ejemplo=push ejemplo", vec![]),
        ];
        for (command, expected) in cases {
            assert_eq!(
                sensitive_commands(command).collect::<Vec<_>>(),
                expected,
                "{command}"
            );
        }
    }

    #[tokio::test]
    async fn closing_drains_pending_receipts_and_rejects_late_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::for_tests_in(dir.path().into(), Store::open(dir.path()).unwrap());
        hub.receipts.verify().await.unwrap(); // Abre una instantánea con el lector auxiliar.
        for n in 1..=16 {
            hub.receipt(ReceiptDraft::new("prueba", "completada").pr(n));
        }

        hub.close_database().await;

        assert_eq!(hub.receipts.verify().await.unwrap_err(), unavailable());
        let reopened = Store::open(dir.path()).unwrap();
        let verification = reopened.verify_receipts().unwrap();
        assert_eq!(verification.problem, None);
        assert_eq!(verification.checked, 16);
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            rng_seed: RngSeed::Fixed(446),
            ..ProptestConfig::default()
        })]

        // #443 (b79484b): las ráfagas de auditoría no invalidan la instantánea
        // WAL de una transacción de lectura seguida de una escritura del Hub.
        #[test]
        fn concurrent_receipts_do_not_break_bot_writes(
            batches in prop::collection::vec(1..9u64, 24..65),
            first_is_front in any::<bool>(),
        ) {
            tokio::runtime::Builder::new_current_thread()
                .enable_all().build().unwrap()
                .block_on(check_concurrent_writes(&batches, first_is_front))?;
        }
    }

    async fn check_concurrent_writes(
        batches: &[u64],
        first_is_front: bool,
    ) -> proptest::test_runner::TestCaseResult {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::for_tests_in(dir.path().into(), Store::open(dir.path()).unwrap());
        let bot = hub.test_bot("Operador", &[]);
        let barrier = Barrier::new(2);

        // Solapa ambas clases de escritura por ronda sin depender de pausas ni
        // exigir un orden entre hilos. Ambos deben acabar, incluso tras un error.
        let first_error = std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut n = 0;
                for &batch in batches {
                    barrier.wait();
                    for _ in 0..batch {
                        n += 1;
                        hub.receipt(ReceiptDraft::new("prueba", "completada").pr(n));
                    }
                }
            });
            let mut first_error = None;
            for step in 0..batches.len() {
                let spec = omabot_proto::BotSpec {
                    is_front: (step % 2 == 0) == first_is_front,
                    ..omabot_proto::BotSpec::new(format!("Operador {step}"))
                };
                barrier.wait();
                let result = hub.db(|store| {
                    store.update_bot(bot.id, &spec)?;
                    // El segundo escritor puede invalidar esta transacción WAL.
                    store.give_direct_channel(bot.id)
                });
                if let Err(error) = result {
                    first_error.get_or_insert(error);
                }
            }
            first_error
        });
        prop_assert!(first_error.is_none(), "escritura del bot: {first_error:?}");
        let updated = hub.db(|store| store.get_bot(bot.id)).unwrap().unwrap();
        prop_assert_eq!(updated.name, format!("Operador {}", batches.len() - 1));

        let Reply::ReceiptsVerified { verification } = hub.receipts.verify().await.unwrap() else {
            panic!("esperaba el resultado de verificar recibos");
        };
        prop_assert_eq!(verification.problem, None);
        prop_assert_eq!(verification.checked, batches.iter().sum::<u64>() as i64);
        Ok(())
    }
}
