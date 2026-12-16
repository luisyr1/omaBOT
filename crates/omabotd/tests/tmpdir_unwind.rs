//! El directorio de una prueba sobrevive a un pánico con trabajo vivo (#455). Imita lo que
//! hace `#[tokio::test]`: runtime de un hilo dentro del hilo del test. Cuando el test entra
//! en pánico siguen vivos:
//!
//! - un «daemon» con una subtarea separada (como las de `server.rs`);
//! - un hijo confiado al registro;
//! - un proceso «de motor» que nadie espera ni mata.
//!
//! Sin plazos fijos: el motor no puede terminar hasta que cae la tarea del daemon, porque
//! espera a una señal que emite su `Drop`, y el pánico espera a que la subtarea haya
//! arrancado. Se comprueba el orden: las tareas caen con el directorio presente, el hijo
//! sale, el motor termina viendo el directorio y solo después se borra. Se repite con el
//! directorio bajo un enlace simbólico: `/proc` muestra entonces la ruta física.
#![cfg(target_os = "linux")]

mod tmpdir;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Events = Arc<Mutex<Vec<String>>>;

/// Al soltarse apunta si el directorio seguía existiendo y, si tiene `signal`, crea ese
/// fichero (la señal que espera el motor).
struct Probe {
    name: &'static str,
    dir: PathBuf,
    events: Events,
    signal: Option<PathBuf>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        let state = if self.dir.exists() {
            "directorio presente"
        } else {
            "directorio ya borrado"
        };
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(format!("{}: {state}", self.name));
        if let Some(signal) = &self.signal {
            let _ = std::fs::write(signal, "cayó");
        }
    }
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
    })
}

/// Proceso simulado que se mata y se recoge al soltarlo, también si falla una aserción (si
/// la señal no llegara, el shell esperaría para siempre).
struct Reap(std::process::Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Lo que sale del hilo del test para comprobarlo después.
struct Seen {
    dir: PathBuf,
    child: u32,
    engine: Reap,
}

/// Corre el «test» en su propio hilo, con su directorio en `base` (o en el temporal del
/// sistema), y comprueba el orden tras el pánico.
fn panic_with_live_work(base: Option<PathBuf>) {
    let events: Events = Arc::default();
    let seen: Arc<Mutex<Option<Seen>>> = Arc::default();
    // Las marcas van fuera del directorio de la prueba (y no se llaman `omabot-*`).
    let marks = tempfile::tempdir().unwrap();
    let signal = marks.path().join("cayo-serve");
    let mark = marks.path().join("motor");
    let (ev, out) = (events.clone(), seen.clone());
    let (signal_in, mark_in) = (signal.clone(), mark.clone());
    let result = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let dir = match &base {
                Some(b) => tmpdir::TempDir::new_in(b, "omabot-unwind-"),
                None => tmpdir::TempDir::new("omabot-unwind-"),
            };
            let (d, e) = (dir.0.clone(), ev.clone());
            let engine_signal = signal_in.clone();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
            let _serve = tmpdir::spawn_serve(&dir.0, async move {
                let sub = Probe {
                    name: "subtarea",
                    dir: d.clone(),
                    events: e.clone(),
                    signal: None,
                };
                tokio::spawn(async move {
                    let _sub = sub;
                    let _ = started_tx.send(());
                    std::future::pending::<()>().await
                });
                let _serve = Probe {
                    name: "serve",
                    dir: d,
                    events: e,
                    signal: Some(signal_in),
                };
                std::future::pending::<()>().await
            });
            let child = tokio::process::Command::new("sleep")
                .arg("300")
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let child_pid = child.id().unwrap();
            tmpdir::keep_child(child);
            // Proceso «de motor» que nadie espera ni mata (como un nieto que sobrevive al
            // `kill_on_drop`). Trabaja dentro del directorio, no termina hasta que cae la
            // tarea del daemon y entonces apunta, fuera, si el directorio seguía ahí.
            let engine = std::process::Command::new("sh")
                .arg("-c")
                .arg(
                    "while [ ! -e \"$1\" ]; do sleep 0.01; done; \
                     if [ -d \"$PWD\" ]; then echo presente; else echo borrado; fi > \"$2\"",
                )
                .arg("sh")
                .arg(&engine_signal)
                .arg(&mark_in)
                .current_dir(&dir.0)
                .spawn()
                .unwrap();
            *out.lock().unwrap() = Some(Seen {
                dir: dir.0.clone(),
                child: child_pid,
                engine: Reap(engine),
            });
            // El daemon y su subtarea han arrancado: ahora sí, el pánico.
            started_rx.await.unwrap();
            assert!(dir.0.exists());
            panic!("pánico de prueba con trabajo vivo");
        })
    })
    .join();
    assert!(
        result.is_err(),
        "el hilo del test tenía que entrar en pánico"
    );

    // `engine` (un `Reap`) mata y recoge el proceso al soltarse, aunque falle una aserción.
    let Seen { dir, child, engine } = seen.lock().unwrap().take().unwrap();
    // El motor terminó viendo el directorio: el registro lo esperó antes de borrar.
    assert!(!alive(engine.0.id()), "el proceso de motor sigue vivo");
    assert_eq!(
        std::fs::read_to_string(&mark).unwrap_or_default().trim(),
        "presente"
    );
    let events = events.lock().unwrap().clone();
    assert!(
        events.contains(&"serve: directorio presente".to_owned()),
        "{events:?}"
    );
    assert!(
        events.contains(&"subtarea: directorio presente".to_owned()),
        "{events:?}"
    );
    assert!(!alive(child), "el hijo {child} sigue vivo");
    assert!(!dir.exists(), "quedó {}", dir.display());
    assert!(signal.exists(), "la tarea del daemon no llegó a caer");
}

#[test]
fn the_directory_outlives_subtasks_and_children_after_a_panic() {
    panic_with_live_work(None);
}

/// Falla en cerrado: si no se puede inspeccionar `/proc` (aquí, una raíz que no existe), no
/// se sabe si queda un proceso dentro, así que el directorio se conserva en vez de borrarse.
#[test]
fn an_unreadable_proc_keeps_the_directory() {
    // Base propia y no al primer nivel de TMPDIR: el resto que se conserva a propósito no
    // cuenta para `scripts/restos-temporales.sh`, y esta prueba lo limpia al final.
    let base = tempfile::tempdir().unwrap();
    let base_path = base.path().to_path_buf();
    let dir = std::thread::spawn(move || {
        let dir = tmpdir::TempDir::new_in(&base_path, "omabot-sin-proc-");
        tmpdir::set_proc_root(&base_path.join("no-hay-proc"));
        dir.0.clone()
    })
    .join()
    .unwrap();
    assert!(dir.exists(), "se borró sin poder comprobar /proc");
}

/// Raíz tipo `/proc` legible con un único proceso vivo, hijo de `ppid`, cuyo `cwd` no se
/// puede leer (no es un enlace: `readlink` falla con un error distinto de «no existe»).
fn fake_proc_with_uninspectable(base: &std::path::Path, ppid: u32) -> PathBuf {
    let root = base.join("proc-falso");
    let pid = 4_242_424;
    let proc_dir = root.join(pid.to_string());
    std::fs::create_dir_all(&proc_dir).unwrap();
    std::fs::write(
        proc_dir.join("stat"),
        format!("{pid} (motor raro) S {ppid} 0 0 0\n"),
    )
    .unwrap();
    std::fs::write(proc_dir.join("cwd"), "no es un enlace").unwrap();
    root
}

/// Cierra un hilo cuyo registro inspecciona `proc_root` y devuelve su directorio.
fn close_with_proc_root(base: &std::path::Path, proc_root: PathBuf) -> PathBuf {
    let base = base.to_path_buf();
    std::thread::spawn(move || {
        let dir = tmpdir::TempDir::new_in(&base, "omabot-proc-falso-");
        tmpdir::set_proc_root(&proc_root);
        tmpdir::set_close_timeout(std::time::Duration::from_millis(200));
        dir.0.clone()
    })
    .join()
    .unwrap()
}

/// Raíz legible, pero un descendiente de este proceso no se deja inspeccionar: no se sabe
/// si está dentro, así que el directorio se conserva.
#[test]
fn an_uninspectable_descendant_keeps_the_directory() {
    let base = tempfile::tempdir().unwrap();
    let proc_root = fake_proc_with_uninspectable(base.path(), std::process::id());
    let dir = close_with_proc_root(base.path(), proc_root);
    assert!(
        dir.exists(),
        "se borró con un descendiente sin inspeccionar"
    );
}

/// Un proceso ajeno (no desciende de este) que no se deja inspeccionar se descarta por
/// pertenencia: el directorio se borra.
#[test]
fn an_uninspectable_stranger_does_not_block() {
    let base = tempfile::tempdir().unwrap();
    let proc_root = fake_proc_with_uninspectable(base.path(), 1);
    let dir = close_with_proc_root(base.path(), proc_root);
    assert!(!dir.exists(), "quedó {}", dir.display());
}

/// Con `TMPDIR` bajo un enlace simbólico, `/proc/<pid>/cwd` da la ruta física: el registro
/// tiene que reconocerla igual.
#[test]
fn the_same_behind_a_symlinked_tmpdir() {
    let real = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("enlace");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    panic_with_live_work(Some(link));
}
