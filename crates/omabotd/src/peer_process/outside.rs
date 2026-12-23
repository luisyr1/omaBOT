//! Identidad de los procesos de fuera del espacio de nombres del servicio (#1638).
//!
//! `PrivateTmp` y `ProtectSystem` meten al daemon en un espacio de nombres de usuario, y desde
//! ahí el núcleo no deja leer `exe` ni `environ` de la app ni de la CLI. El gestor de usuario
//! está fuera: se le pide que ejecute este mismo programa como `omabotd peer-image`, que lee
//! esos datos y contesta solo con el resultado de las comprobaciones. No decide nada: el
//! daemon compara la respuesta con su ancla del socket y con lo que sí ve desde dentro.
//!
//! Hay un único ayudante. Arranca con la primera pregunta, contesta en fila y se cierra tras
//! [`IDLE`] sin preguntas. Se habla con él por un par de sockets, que no se pueden reabrir desde
//! `/proc/<pid>/fd` como una tubería. Al morir el daemon se cierra el par y el ayudante termina.
//!
//! No es una frontera frente a otro proceso del mismo usuario, que puede suplantar al ayudante:
//! con un complemento de su unidad, o quedándose una copia del descriptor al espiar el bus de
//! sesión. Quien puede hacer eso ya podía engañar a la lectura directa (ADR 0007).

use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::OwnedFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            net::UnixStream,
        },
    },
    path::Path,
    process::{Child, ExitCode, Stdio},
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

use tokio::sync::oneshot;

use super::{Miss, Observation, Outside, ProcReader, ProcessImage, ProcessReader};

/// Lo que espera como mucho quien pregunta, con la cola y el arranque del ayudante incluidos.
pub(super) const DEADLINE: Duration = Duration::from_secs(4);
const START_TIMEOUT: Duration = Duration::from_secs(3);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);
/// Plazo del ayudante para leer un proceso, en segundos. Vencido, el núcleo lo termina.
const READ_ALARM_SECS: u32 = 1;
const IDLE: Duration = Duration::from_secs(60);
/// Tras no poder arrancar el ayudante no se insiste con cada conexión.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// Preguntas en espera. Las que no caben se quedan sin respuesta, y sin ella se niega.
const QUEUE: usize = 256;
const MAX_QUESTION: u64 = 64;
/// Una ruta de `/proc` no pasa de una página; en hexadecimal, el doble.
const MAX_ANSWER: u64 = 9 * 1024;
const GREETING: &str = "omabot-peer-image";

static HELPER: OnceLock<Option<Arc<dyn Outside>>> = OnceLock::new();

/// El ayudante, solo si algún cliente ya lo ha necesitado.
pub(super) fn in_use() -> Option<Arc<dyn Outside>> {
    HELPER.get()?.clone()
}

/// El ayudante de este daemon, para un proceso que no puede leer. `None` si no está aislado.
pub(super) fn global() -> Option<Arc<dyn Outside>> {
    HELPER
        .get_or_init(|| {
            omabot_engines::outside_is_hidden()
                .then(|| Arc::new(Helper::start(Session::launch, IDLE)) as Arc<dyn Outside>)
        })
        .clone()
}

struct Question {
    pid: i32,
    asked: Instant,
    reply: oneshot::Sender<Result<Observation, Miss>>,
}

/// Cola del hilo que habla con el ayudante. Preguntar nunca espera.
struct Helper(SyncSender<Question>);

/// Conversación con un ayudante en marcha.
trait Talk {
    fn ask(&mut self, pid: i32) -> io::Result<Result<Observation, Miss>>;
}

impl Helper {
    fn start<T: Talk>(
        launch: impl FnMut() -> io::Result<T> + Send + 'static,
        idle: Duration,
    ) -> Self {
        let (send, receive) = sync_channel(QUEUE);
        // Sin hilo no hay quien reciba: todas las preguntas quedan sin respuesta.
        if let Err(error) = std::thread::Builder::new()
            .name("omabot-identidad".into())
            .spawn(move || work(&receive, launch, idle))
        {
            tracing::warn!("no se pudo iniciar la identificación de clientes: {error}");
        }
        Self(send)
    }
}

impl Outside for Helper {
    fn ask(&self, pid: i32) -> oneshot::Receiver<Result<Observation, Miss>> {
        let (reply, receive) = oneshot::channel();
        let _ = self.0.try_send(Question {
            pid,
            asked: Instant::now(),
            reply,
        });
        receive
    }
}

fn work<T: Talk>(
    questions: &Receiver<Question>,
    mut launch: impl FnMut() -> io::Result<T>,
    idle: Duration,
) {
    let mut session: Option<T> = None;
    let mut failed: Option<Instant> = None;
    loop {
        let question = if session.is_some() {
            match questions.recv_timeout(idle) {
                Ok(question) => question,
                Err(RecvTimeoutError::Timeout) => {
                    session = None;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match questions.recv() {
                Ok(question) => question,
                Err(_) => return,
            }
        };
        // Quien preguntó ya se ha ido o se ha cansado de esperar.
        if question.reply.is_closed() || question.asked.elapsed() >= DEADLINE {
            continue;
        }
        let mut reused = session.is_some();
        let answer = loop {
            if session.is_none() {
                if failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
                    break Err(Miss::Unanswered);
                }
                match launch() {
                    Ok(started) => {
                        failed = None;
                        session = Some(started);
                    }
                    Err(error) => {
                        tracing::warn!(
                            "no se puede comprobar qué programa se conecta: {error}. Mira `omabot doctor`"
                        );
                        failed = Some(Instant::now());
                        break Err(Miss::Unanswered);
                    }
                }
            }
            let Some(current) = session.as_mut() else {
                break Err(Miss::Unanswered);
            };
            match current.ask(question.pid) {
                Ok(answer) => break answer,
                Err(error) => {
                    session = None;
                    // Uno que ya estaba en marcha puede haber muerto entre dos preguntas. Si
                    // se ha agotado el plazo, repetir solo haría esperar a los demás.
                    if !std::mem::take(&mut reused) || timed_out(&error) {
                        break Err(Miss::Unanswered);
                    }
                }
            }
        };
        let _ = question.reply.send(answer);
    }
}

fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

// ───────────────────────────── En el daemon ─────────────────────────────

struct Session {
    runner: Child,
    stream: BufReader<UnixStream>,
    next: u64,
}

impl Session {
    fn launch() -> io::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_read_timeout(Some(START_TIMEOUT))?;
        ours.set_write_timeout(Some(ANSWER_TIMEOUT))?;
        let me = std::process::id();
        let mut command = omabot_engines::user_manager_run().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "falta systemd-run del sistema")
        })?;
        command
            .arg(format!(
                "--unit=omabot-identidad-{me}-{}",
                uuid::Uuid::now_v7().simple()
            ))
            .arg("--description=omaBOT: identidad de los clientes")
            .args(["-p", "NoNewPrivileges=yes", "-p", "LimitCORE=0"])
            // Las del gestor llegan a todo lo que ejecuta, y este proceso no debe cargar nada.
            .arg("-p")
            .arg("UnsetEnvironment=LD_PRELOAD LD_AUDIT LD_LIBRARY_PATH GLIBC_TUNABLES")
            .arg("--")
            // El programa que está en marcha, aunque una actualización ya lo haya sustituido.
            .arg(format!("/proc/{me}/exe"))
            .arg("peer-image")
            .stdin(Stdio::from(OwnedFd::from(theirs.try_clone()?)))
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(Stdio::null());
        let runner = command.spawn()?;
        // `command` retiene el otro extremo: sin soltarlo no se vería el cierre.
        drop(command);
        let mut session = Self {
            runner,
            stream: BufReader::new(ours),
            next: 0,
        };
        let greeting = read_line(&mut session.stream, MAX_ANSWER)?
            .ok_or_else(|| invalid("el gestor de usuario no ha ejecutado el ayudante"))?;
        // Mismo programa y mismos números de dispositivo, inodo y proceso a los dos lados. Si
        // no, lo que contestara no se podría comparar con lo que ve el daemon.
        if greeting != own_greeting()? {
            return Err(invalid("el ayudante no ve lo mismo que el daemon"));
        }
        session
            .stream
            .get_ref()
            .set_read_timeout(Some(ANSWER_TIMEOUT))?;
        Ok(session)
    }
}

impl Talk for Session {
    fn ask(&mut self, pid: i32) -> io::Result<Result<Observation, Miss>> {
        self.next += 1;
        let question = format!("{} {pid}\n", self.next);
        self.stream.get_mut().write_all(question.as_bytes())?;
        let answer = read_line(&mut self.stream, MAX_ANSWER)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        decode(&answer, self.next).ok_or_else(|| invalid("respuesta ilegible"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stream.get_ref().shutdown(std::net::Shutdown::Both);
        // Termina cuando el gestor retira la unidad. Si no contesta, no se espera más: el
        // ayudante acaba solo al ver el cierre.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(1) {
            if !matches!(self.runner.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.runner.kill();
        let _ = self.runner.wait();
    }
}

/// Línea sin su salto. `None` al cerrarse el otro extremo; error si es demasiado larga.
fn read_line(reader: &mut impl BufRead, max: u64) -> io::Result<Option<String>> {
    let mut line = Vec::new();
    if reader.take(max).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err(invalid("línea cortada"));
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|_| invalid("línea ilegible"))
}

/// Con qué se presenta el ayudante: su programa y su espacio de números de proceso.
fn own_greeting() -> io::Result<String> {
    let (device, inode) = ProcReader.daemon_executable()?;
    let pids = std::fs::read_link("/proc/self/ns/pid")?;
    Ok(format!("{GREETING} {device} {inode} {}", pids.display()))
}

// ───────────────────────────── En el ayudante ─────────────────────────────

/// `omabotd peer-image`: contesta por la salida a las preguntas de la entrada hasta que se
/// cierra. Solo lee lo que ya podría leer quien lo ejecuta.
pub fn serve_peer_images() -> ExitCode {
    // El instalador busca por nombre un `omabotd` en marcha, y este no es el daemon. Tampoco
    // admite volcados, ni que otro proceso del usuario lea sus descriptores o se enganche a él.
    // SAFETY: solo cambian atributos de este proceso; el nombre es una cadena estática.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"omabot-peer".as_ptr());
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
    let mut output = io::stdout().lock();
    let served = own_greeting()
        .and_then(|greeting| writeln!(output, "{greeting}"))
        .and_then(|()| output.flush())
        .and_then(|()| serve(io::stdin().lock(), output, &ProcReader));
    if served.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    reader: &impl ProcessReader,
) -> io::Result<()> {
    while let Some(line) = read_line(&mut input, MAX_QUESTION)? {
        let (id, pid) = line
            .split_once(' ')
            .and_then(|(id, pid)| Some((id.parse().ok()?, pid.parse().ok()?)))
            .filter(|(_, pid): &(u64, i32)| *pid > 0)
            .ok_or_else(|| invalid("pregunta ilegible"))?;
        // Leer el entorno de un proceso puede bloquearse si él lo ha preparado así. La señal
        // termina el ayudante: el daemon lo ve cerrarse, niega y arranca otro.
        // SAFETY: `alarm` no recibe punteros ni hay otro uso de la señal en este proceso.
        unsafe { libc::alarm(READ_ALARM_SECS) };
        let seen = Observation::read(reader, pid);
        // SAFETY: igual que arriba; retira el aviso pendiente.
        unsafe { libc::alarm(0) };
        // Una sola escritura por respuesta.
        output.write_all(encode(id, seen.ok().as_ref()).as_bytes())?;
        output.flush()?;
    }
    Ok(())
}

// ───────────────────────────── Formato ─────────────────────────────

/// `id arranque dispositivo inodo cargador escribible ruta`, con la ruta en hexadecimal, o
/// `id -` si no se ha podido leer. Nada más sale del ayudante.
fn encode(id: u64, seen: Option<&Observation>) -> String {
    use std::fmt::Write as _;
    let Some(Observation {
        image,
        loader,
        writable,
    }) = seen
    else {
        return format!("{id} -\n");
    };
    let mut line = format!(
        "{id} {} {} {} {} {} ",
        image.start_ticks,
        image.device,
        image.inode,
        u8::from(*loader),
        u8::from(*writable)
    );
    for byte in image.exe.as_os_str().as_bytes() {
        let _ = write!(line, "{byte:02x}");
    }
    line.push('\n');
    line
}

/// `None` si la línea no es exactamente una respuesta a la pregunta `id`.
fn decode(line: &str, id: u64) -> Option<Result<Observation, Miss>> {
    let fields: Vec<&str> = line.split(' ').collect();
    let (first, rest) = fields.split_first()?;
    if first.parse::<u64>().ok()? != id {
        return None;
    }
    let [start, device, inode, loader, writable, exe] = rest else {
        return (rest == ["-"]).then_some(Err(Miss::Unreadable));
    };
    let flag = |text: &str| match text {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    let exe = unhex(exe)?;
    if !Path::new(OsStr::from_bytes(&exe)).is_absolute() {
        return None;
    }
    Some(Ok(Observation {
        image: ProcessImage {
            start_ticks: start.parse().ok()?,
            exe: std::ffi::OsString::from_vec(exe).into(),
            device: device.parse().ok()?,
            inode: inode.parse().ok()?,
        },
        loader: flag(loader)?,
        writable: flag(writable)?,
    }))
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|value| value as u8);
    text.as_bytes()
        .chunks(2)
        .map(|pair| match pair {
            [high, low] => Some(digit(*high)? << 4 | digit(*low)?),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use super::super::fixture::FakeProcess;
    use super::*;

    fn seen() -> Observation {
        Observation::read(&FakeProcess::app(), 42).unwrap()
    }

    #[test]
    fn an_answer_says_only_the_agreed_fields_and_survives_odd_paths() {
        let mut reader = FakeProcess::app();
        reader.environment = b"LD_PRELOAD=/prueba/x.so\0CLAVE=valor-privado\0".to_vec();
        reader.image.as_mut().unwrap().exe = "/prueba/con espacio\ny salto".into();
        let mut output = Vec::new();
        serve(&b"7 42\n"[..], &mut output, &reader).unwrap();
        let line = String::from_utf8(output).unwrap();
        assert_eq!(line.matches('\n').count(), 1);
        assert!(line.starts_with("7 123 1 2 1 0 2f707275656261"), "{line}");
        assert_eq!(line.split(' ').count(), 7);
        let decoded = decode(line.trim_end(), 7).unwrap().unwrap();
        assert!(decoded == Observation::read(&reader, 42).unwrap());

        reader.image = None;
        let mut output = Vec::new();
        serve(&b"8 42\n"[..], &mut output, &reader).unwrap();
        assert_eq!(output, b"8 -\n");
        assert!(matches!(decode("8 -", 8), Some(Err(Miss::Unreadable))));
    }

    #[test]
    fn anything_that_is_not_the_expected_answer_is_refused() {
        let good = encode(7, Some(&seen()));
        let good = good.trim_end();
        assert!(decode(good, 7).is_some());
        assert!(decode(good, 8).is_none(), "respuesta a otra pregunta");
        for bad in [
            "",
            "7",
            "7 - -",
            "7 123 1 2 0 0",
            "7 123 1 2 0 0 ",
            "7 123 1 2 2 0 2f61",
            "7 123 1 2 0 0 2f6",
            "7 123 1 2 0 0 2f+1",
            "7 123 1 2 0 0 61",
            "7 123 1 2 0 0 2f61 x",
            "7 -1 1 2 0 0 2f61",
        ] {
            assert!(decode(bad, 7).is_none(), "{bad:?}");
        }
        for bad in ["42\n", "1 0\n", "1 -5\n", "1 42 3\n", "x 42\n", "1 42"] {
            assert!(serve(bad.as_bytes(), io::sink(), &FakeProcess::app()).is_err());
        }
        let long = format!("1 {}\n", "0".repeat(100));
        assert!(serve(long.as_bytes(), io::sink(), &FakeProcess::app()).is_err());
    }

    #[test]
    fn a_program_change_while_reading_gives_no_answer() {
        struct Changing(FakeProcess, std::cell::Cell<u64>);
        impl ProcessReader for Changing {
            fn start_ticks(&self, pid: i32) -> io::Result<u64> {
                self.0.start_ticks(pid)
            }
            fn image(&self, pid: i32) -> io::Result<ProcessImage> {
                let mut image = self.0.image(pid)?;
                self.1.set(self.1.get() + 1);
                image.inode += self.1.get();
                Ok(image)
            }
            fn daemon_executable(&self) -> io::Result<(u64, u64)> {
                self.0.daemon_executable()
            }
            fn loader_environment(&self, pid: i32) -> io::Result<bool> {
                self.0.loader_environment(pid)
            }
            fn writable_executable(&self, pid: i32) -> io::Result<bool> {
                self.0.writable_executable(pid)
            }
        }
        let reader = Changing(FakeProcess::app(), Default::default());
        assert!(Observation::read(&reader, 42).is_err());
    }

    type Script = Arc<Mutex<Vec<io::Result<Result<Observation, Miss>>>>>;
    struct Scripted(Script);
    impl Talk for Scripted {
        fn ask(&mut self, _: i32) -> io::Result<Result<Observation, Miss>> {
            self.0.lock().unwrap().remove(0)
        }
    }

    fn scripted(
        answers: Vec<io::Result<Result<Observation, Miss>>>,
        idle: Duration,
    ) -> (Helper, Arc<AtomicUsize>) {
        let launches = Arc::new(AtomicUsize::new(0));
        let (count, script) = (launches.clone(), Arc::new(Mutex::new(answers)));
        let helper = Helper::start(
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(Scripted(script.clone()))
            },
            idle,
        );
        (helper, launches)
    }

    #[tokio::test]
    async fn one_helper_answers_everyone_and_is_replaced_if_it_dies() {
        let mut answers: Vec<_> = (0..100).map(|_| Ok(Ok(seen()))).collect();
        answers.push(Err(io::ErrorKind::BrokenPipe.into()));
        answers.push(Ok(Ok(seen())));
        let (helper, launches) = scripted(answers, IDLE);
        for answer in (0..100).map(|_| helper.ask(42)).collect::<Vec<_>>() {
            assert!(answer.await.unwrap().is_ok());
        }
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(helper.ask(42).await.unwrap().is_ok());
        assert_eq!(launches.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_question_that_hangs_is_not_repeated() {
        let (helper, launches) = scripted(
            vec![Err(io::ErrorKind::WouldBlock.into()), Ok(Ok(seen()))],
            IDLE,
        );
        assert!(helper.ask(42).await.unwrap().is_err());
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(helper.ask(42).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn without_questions_the_helper_is_closed() {
        let (helper, launches) = scripted(
            vec![Ok(Ok(seen())), Ok(Ok(seen()))],
            Duration::from_millis(20),
        );
        assert!(helper.ask(42).await.unwrap().is_ok());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(helper.ask(42).await.unwrap().is_ok());
        assert_eq!(launches.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn without_a_manager_nobody_is_identified_and_it_is_not_flooded() {
        let launches = Arc::new(AtomicUsize::new(0));
        let count = launches.clone();
        let helper = Helper::start(
            move || -> io::Result<Scripted> {
                count.fetch_add(1, Ordering::SeqCst);
                Err(io::ErrorKind::NotFound.into())
            },
            IDLE,
        );
        for answer in (0..100).map(|_| helper.ask(42)).collect::<Vec<_>>() {
            assert!(!matches!(answer.await, Ok(Ok(_))));
        }
        assert_eq!(launches.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn questions_that_do_not_fit_are_left_unanswered_without_waiting() {
        let (send, _receive) = sync_channel(1);
        let helper = Helper(send);
        let _waiting = helper.ask(42);
        assert!(helper.ask(43).await.is_err());
    }
}
