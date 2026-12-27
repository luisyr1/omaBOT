//! Lectura acotada del tema activo y vigilancia de sus directorios.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Theme {
    colors: std::collections::BTreeMap<String, String>,
    font: Option<String>,
}

#[tauri::command]
pub(crate) async fn omarchy_theme() -> Option<Theme> {
    #[cfg(target_os = "linux")]
    {
        let paths = linux::paths()?;
        tauri::async_runtime::spawn_blocking(move || linux::read_theme(&paths))
            .await
            .ok()
            .flatten()
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::stop;

#[tauri::command]
pub(crate) fn omarchy_epoch() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[tauri::command]
pub(crate) fn omarchy_follow(
    window: tauri::WebviewWindow,
    active: bool,
    epoch: u32,
    session: u32,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let handle = window.clone();
        window
            .run_on_main_thread(move || linux::follow(handle, active, (epoch, session)))
            .map_err(|_| "No se pudo iniciar el seguimiento de Omarchy".to_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, active, epoch, session);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Theme;
    use gio::prelude::*;
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet},
        fs,
        io::Read,
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        path::{Path, PathBuf},
        rc::Rc,
        time::Duration,
    };
    use tauri::Emitter;

    pub(super) struct Paths {
        themes: [PathBuf; 2],
        font: PathBuf,
    }

    pub(super) fn paths() -> Option<Paths> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if !home.is_absolute() {
            return None;
        }
        let base = |key, default| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(default))
        };
        let config = base("XDG_CONFIG_HOME", ".config");
        Some(Paths {
            themes: [
                base("XDG_STATE_HOME", ".local/state").join("omarchy/current/theme"),
                config.join("omarchy/current/theme"),
            ],
            font: config.join("fontconfig/fonts.conf"),
        })
    }

    fn read(path: &Path) -> Option<String> {
        const LIMIT: u64 = 64 * 1024;
        // O_PATH fija el destino sin abrirlo para E/S, incluso si es un dispositivo o FIFO.
        let target = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(path)
            .ok()?;
        if !target.metadata().ok()?.is_file() {
            return None;
        }
        let file = fs::File::open(format!("/proc/self/fd/{}", target.as_raw_fd())).ok()?;
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= LIMIT)
            .then(|| String::from_utf8(bytes).ok())
            .flatten()
    }

    fn color(value: &str) -> bool {
        value.len() == 7
            && value.as_bytes()[0] == b'#'
            && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    }

    fn font(value: &str) -> Option<String> {
        let value = value.trim();
        (!value.is_empty()
            && value.chars().count() <= 80
            && value
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')))
        .then(|| value.to_owned())
    }

    fn omarchy_font_config(text: &str) -> Option<String> {
        // Solo la forma emitida por omarchy-font-set. No se resuelven entidades ni includes.
        let (_, text) = text.split_once("<string>monospace</string>")?;
        let (rule, _) = text.split_once("</match>")?;
        let (_, edit) = rule.split_once("<edit name=\"family\" mode=\"prepend_first\"")?;
        let (_, value) = edit.split_once("<string>")?;
        font(value.split_once("</string>")?.0)
    }

    pub(super) fn read_theme(paths: &Paths) -> Option<Theme> {
        let dir = paths
            .themes
            .iter()
            .find(|dir| dir.symlink_metadata().is_ok())?;
        let table = read(&dir.join("colors.toml"))?
            .parse::<toml::Table>()
            .ok()?;
        let mut colors = BTreeMap::new();
        for key in [
            "background",
            "foreground",
            "accent",
            "muted",
            "selection",
            "red",
            "green",
            "yellow",
            "orange",
            "blue",
            "cyan",
            "magenta",
            "lighter_background",
            "dark_background",
        ] {
            if let Some(value) = table.get(key) {
                let value = value.as_str().filter(|v| color(v))?;
                colors.insert(key.to_owned(), value.to_owned());
            }
        }
        for key in ["background", "foreground", "accent"] {
            colors.get(key)?;
        }
        let theme_font = read(&dir.join("alacritty.toml"))
            .and_then(|text| text.parse::<toml::Table>().ok())
            .and_then(|t| font(t.get("font")?.get("normal")?.get("family")?.as_str()?));
        Some(Theme {
            colors,
            font: theme_font
                .or_else(|| read(&paths.font).and_then(|text| omarchy_font_config(&text))),
        })
    }

    struct Watch {
        paths: Paths,
        monitors: Vec<gio::FileMonitor>,
        timer: Option<glib::JoinHandle<()>>,
        current: Option<Option<Theme>>,
        publish: Box<dyn Fn(Option<Theme>)>,
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            if let Some(timer) = self.timer.take() {
                timer.abort();
            }
            for monitor in &self.monitors {
                monitor.cancel();
            }
        }
    }

    type WatchRef = Rc<RefCell<Watch>>;
    type Generation = (u32, u32);
    #[derive(Default)]
    struct Session {
        latest: Generation,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
    }

    impl Session {
        fn advance(&mut self, generation: Generation) -> bool {
            if generation <= self.latest {
                return false;
            }
            self.latest = generation;
            self.stop = None;
            true
        }
    }

    thread_local! {
        static WATCH: RefCell<BTreeMap<String, Session>> =
            const { RefCell::new(BTreeMap::new()) };
    }

    /// La ruta y las que resultan de seguir cada enlace que la compone, exista o no su destino.
    fn linked_paths(path: PathBuf) -> Vec<PathBuf> {
        // Acota también los enlaces que se contienen a sí mismos; Linux corta en 40.
        const LIMIT: usize = 40;
        let mut found = vec![path];
        let mut next = 0;
        while let Some(path) = found.get(next).cloned() {
            next += 1;
            for link in path.ancestors() {
                if found.len() >= LIMIT {
                    return found;
                }
                let (Some(parent), Ok(target), Ok(rest)) =
                    (link.parent(), fs::read_link(link), path.strip_prefix(link))
                else {
                    continue;
                };
                let mut followed = parent.join(target);
                if !rest.as_os_str().is_empty() {
                    followed.push(rest);
                }
                if !found.contains(&followed) {
                    found.push(followed);
                }
            }
        }
        found
    }

    fn targets(paths: &Paths) -> BTreeMap<PathBuf, BTreeSet<PathBuf>> {
        let mut dirs = BTreeMap::<_, BTreeSet<_>>::new();
        for path in paths
            .themes
            .iter()
            .flat_map(|dir| [dir.join("colors.toml"), dir.join("alacritty.toml")])
            .chain(std::iter::once(paths.font.clone()))
            .flat_map(linked_paths)
        {
            for child in path.ancestors() {
                let Some(parent) = child.parent().filter(|p| p.is_dir()) else {
                    continue;
                };
                dirs.entry(parent.to_owned())
                    .or_default()
                    .insert(child.to_owned());
                if let Ok(real) = parent.canonicalize()
                    && real != parent
                    && let Some(name) = child.file_name()
                {
                    dirs.entry(real.clone())
                        .or_default()
                        .insert(real.join(name));
                }
            }
            if let Ok(real) = path.canonicalize()
                && let Some(parent) = real.parent()
            {
                dirs.entry(parent.to_owned()).or_default().insert(real);
            }
        }
        dirs
    }

    fn refresh(watch: &WatchRef) {
        let weak = Rc::downgrade(watch);
        let mut state = watch.borrow_mut();
        for monitor in state.monitors.drain(..) {
            monitor.cancel();
        }
        for (dir, children) in targets(&state.paths) {
            let Ok(monitor) = gio::File::for_path(dir)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            else {
                continue;
            };
            monitor.set_rate_limit(25);
            let weak = weak.clone();
            monitor.connect_changed(move |_, file, other, _| {
                if !std::iter::once(file)
                    .chain(other)
                    .filter_map(gio::File::path)
                    .any(|p| children.contains(&p))
                {
                    return;
                }
                let Some(watch) = weak.upgrade() else {
                    return;
                };
                let mut state = watch.borrow_mut();
                if state.timer.is_none() {
                    let weak = Rc::downgrade(&watch);
                    state.timer = Some(glib::MainContext::ref_thread_default().spawn_local(
                        async move {
                            glib::timeout_future(Duration::from_millis(75)).await;
                            if let Some(watch) = weak.upgrade() {
                                watch.borrow_mut().timer.take();
                                refresh(&watch);
                            }
                        },
                    ));
                }
            });
            state.monitors.push(monitor);
        }
        let next = read_theme(&state.paths);
        if state.current.as_ref() != Some(&next) {
            state.current = Some(next.clone());
            (state.publish)(next);
        }
    }

    fn watch(paths: Paths, publish: impl Fn(Option<Theme>) + 'static) -> WatchRef {
        let watcher = Rc::new(RefCell::new(Watch {
            paths,
            monitors: Vec::new(),
            timer: None,
            current: None,
            publish: Box::new(publish),
        }));
        refresh(&watcher);
        watcher
    }

    pub(super) fn follow(window: tauri::WebviewWindow, active: bool, generation: Generation) {
        let label = window.label().to_owned();
        if !WATCH.with(|slot| {
            slot.borrow_mut()
                .entry(label.clone())
                .or_default()
                .advance(generation)
        }) {
            return;
        }
        if !active {
            return;
        }
        let (epoch, session) = generation;
        let Some(paths) = paths() else {
            let _ = window.emit_to(
                window.label(),
                "omarchy-theme",
                (epoch, session, None::<Theme>),
            );
            return;
        };
        let (stop, closed) = tokio::sync::oneshot::channel();
        let emitter = window.clone();
        let started = std::thread::Builder::new()
            .name("omarchy-theme".into())
            .spawn(move || {
                let context = glib::MainContext::new();
                let _ = context.with_thread_default(|| {
                    let watcher = watch(paths, move |theme| {
                        let _ = emitter.emit_to(
                            emitter.label(),
                            "omarchy-theme",
                            (epoch, session, theme),
                        );
                    });
                    let _ = context.block_on(closed);
                    drop(watcher);
                });
            });
        if started.is_ok() {
            WATCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().get_mut(&label) {
                    state.stop = Some(stop);
                }
            });
        } else {
            let _ = window.emit_to(
                window.label(),
                "omarchy-theme",
                (epoch, session, None::<Theme>),
            );
        }
    }

    pub(crate) fn stop(label: Option<&str>) {
        WATCH.with(|slot| {
            let mut active = slot.borrow_mut();
            if let Some(label) = label {
                active.remove(label);
            } else {
                active.clear();
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{cell::Cell, os::unix::fs::symlink};

        const PALETTE: &str =
            "background = \"#111111\"\nforeground = \"#eeeeee\"\naccent = \"#ff8800\"\n";

        fn fixture(dir: &Path) -> Paths {
            Paths {
                themes: [dir.join("current/theme"), dir.join("legacy/theme")],
                font: dir.join("fontconfig/fonts.conf"),
            }
        }

        #[test]
        fn newer_session_cancels_worker_and_stale_orders_cannot_replace_it() {
            use tokio::sync::oneshot::{self, error::TryRecvError};
            let mut session = Session::default();
            assert!(session.advance((1, 1)));
            let (stop, mut first) = oneshot::channel();
            session.stop = Some(stop);
            assert!(session.advance((1, 2)));
            assert_eq!(first.try_recv(), Err(TryRecvError::Closed));
            assert!(!session.advance((1, 1)));
            assert!(session.advance((2, 1)));
            let (stop, mut second) = oneshot::channel();
            session.stop = Some(stop);
            assert!(!session.advance((1, 3)));
            assert_eq!(second.try_recv(), Err(TryRecvError::Empty));
            assert!(session.advance((2, 2)));
            assert_eq!(second.try_recv(), Err(TryRecvError::Closed));
        }

        #[test]
        fn refuses_a_named_pipe_instead_of_reading_it() {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            let temp = tempfile::tempdir().unwrap();
            let pipe = temp.path().join("colors.toml");
            let c_path = CString::new(pipe.as_os_str().as_bytes()).unwrap();
            // SAFETY: la ruta de prueba está terminada en NUL y vive durante la llamada.
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            assert!(read(&pipe).is_none());
        }

        #[test]
        fn reads_only_bounded_valid_theme_data() {
            let temp = tempfile::tempdir().unwrap();
            let paths = fixture(temp.path());
            fs::create_dir_all(&paths.themes[1]).unwrap();
            let colors = paths.themes[1].join("colors.toml");
            let terminal = paths.themes[1].join("alacritty.toml");
            assert!(read_theme(&paths).is_none());
            fs::write(&colors, PALETTE).unwrap();
            fs::write(&terminal, "[font.normal]\nfamily = \"Fuente Prueba\"").unwrap();
            assert_eq!(
                read_theme(&paths).unwrap().font.as_deref(),
                Some("Fuente Prueba")
            );
            fs::write(&terminal, "[font.normal]\nfamily = \"x; color: red\"").unwrap();
            assert!(read_theme(&paths).unwrap().font.is_none());
            assert_eq!(omarchy_font_config(
                "<match><string>monospace</string><edit name=\"family\" mode=\"prepend_first\"><string>Fuente 2</string></edit></match>",
            ).as_deref(), Some("Fuente 2"));
            fs::write(&colors, "foreground = \"#eeeeee\"").unwrap();
            assert!(read_theme(&paths).is_none());
            fs::write(
                &colors,
                format!("{PALETTE}red = \"url(https://example.invalid)\""),
            )
            .unwrap();
            assert!(read_theme(&paths).is_none());
            fs::write(&colors, " ".repeat(65 * 1024)).unwrap();
            assert!(read_theme(&paths).is_none());
        }

        #[test]
        fn replacing_theme_link_publishes_after_delayed_main_context_dispatch() {
            let temp = tempfile::tempdir().unwrap();
            let paths = fixture(temp.path());
            let first = temp.path().join("first");
            let second = temp.path().join("second");
            fs::create_dir(&first).unwrap();
            fs::create_dir(&second).unwrap();
            fs::write(first.join("colors.toml"), PALETTE).unwrap();
            fs::write(
                first.join("alacritty.toml"),
                "[font.normal]\nfamily = \"Fuente Uno\"",
            )
            .unwrap();
            fs::write(
                second.join("colors.toml"),
                PALETTE.replace("#ff8800", "#ff0000"),
            )
            .unwrap();
            fs::write(
                second.join("alacritty.toml"),
                "[font.normal]\nfamily = \"Fuente Dos\"",
            )
            .unwrap();
            let link = paths.themes[0].clone();
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(&first, &link).unwrap();
            let seen = Rc::new(RefCell::new(Vec::new()));
            let output = seen.clone();
            let context = glib::MainContext::default();
            let _context = context.acquire().unwrap();
            let watcher = watch(paths, move |theme| output.borrow_mut().push(theme));
            let next = link.with_file_name("next");
            symlink(&second, &next).unwrap();
            fs::rename(next, &link).unwrap();
            // Simula un hilo principal que no puede atender eventos durante más de un segundo.
            std::thread::sleep(Duration::from_millis(1_100));
            let timed_out = Rc::new(Cell::new(false));
            let timeout_flag = timed_out.clone();
            let watchdog = glib::timeout_add_local_once(Duration::from_secs(10), move || {
                timeout_flag.set(true);
            });
            while seen.borrow().len() < 2 && !timed_out.get() {
                context.iteration(true);
            }
            assert_eq!(
                seen.borrow()
                    .get(1)
                    .and_then(|theme| theme.as_ref())
                    .and_then(|theme| theme.colors.get("accent"))
                    .map(String::as_str),
                Some("#ff0000")
            );
            assert!(!timed_out.get(), "el cambio de tema no se publicó a tiempo");
            assert_eq!(
                seen.borrow()
                    .get(1)
                    .and_then(|theme| theme.as_ref())
                    .and_then(|theme| theme.font.as_deref()),
                Some("Fuente Dos")
            );

            fs::remove_file(&link).unwrap();
            while seen.borrow().len() < 3 && !timed_out.get() {
                context.iteration(true);
            }
            assert!(
                !timed_out.get(),
                "la retirada del tema no se publicó a tiempo"
            );
            assert_eq!(seen.borrow().get(2), Some(&None));

            let next = link.with_file_name("next");
            symlink(&first, &next).unwrap();
            fs::rename(next, &link).unwrap();
            while seen.borrow().len() < 4 && !timed_out.get() {
                context.iteration(true);
            }
            assert!(
                !timed_out.get(),
                "el tema restaurado no se publicó a tiempo"
            );
            assert_eq!(
                seen.borrow()
                    .get(3)
                    .and_then(|theme| theme.as_ref())
                    .and_then(|theme| theme.colors.get("accent"))
                    .map(String::as_str),
                Some("#ff8800")
            );
            assert_eq!(
                seen.borrow()
                    .get(3)
                    .and_then(|theme| theme.as_ref())
                    .and_then(|theme| theme.font.as_deref()),
                Some("Fuente Uno")
            );
            // Con el contexto ya activo, mide otro cambio sin el bloqueo artificial.
            // El segundo es una referencia, no un límite para un runner compartido.
            let next = link.with_file_name("next");
            symlink(&second, &next).unwrap();
            let start = std::time::Instant::now();
            fs::rename(next, &link).unwrap();
            while seen.borrow().len() < 5 && !timed_out.get() {
                context.iteration(true);
            }
            let elapsed = start.elapsed();
            assert!(!timed_out.get(), "no se publicó el segundo tema");
            assert_eq!(seen.borrow()[4], seen.borrow()[1]);
            eprintln!(
                "Omarchy temporal, cambio de enlace → publicación GIO: {elapsed:?}, < 1 s = {}",
                elapsed < Duration::from_secs(1)
            );
            watchdog.remove();
            let monitors = watcher.borrow().monitors.clone();
            assert!(!monitors.is_empty());
            drop(watcher);
            assert!(monitors.iter().all(gio::FileMonitor::is_cancelled));
        }

        #[test]
        fn linked_paths_follows_chains_and_stops_on_loops() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            symlink("middle", root.join("theme")).unwrap();
            symlink("missing", root.join("middle")).unwrap();
            let found = linked_paths(root.join("theme/colors.toml"));
            assert!(found.contains(&root.join("middle/colors.toml")));
            assert!(found.contains(&root.join("missing/colors.toml")));
            symlink("loop/inner", root.join("loop")).unwrap();
            assert!(linked_paths(root.join("loop/colors.toml")).len() <= 40);
        }

        #[test]
        fn moving_theme_link_target_away_and_back_publishes_both_changes() {
            let temp = tempfile::tempdir().unwrap();
            let paths = fixture(temp.path());
            let target = temp.path().join("target");
            let away = temp.path().join("away");
            fs::create_dir(&target).unwrap();
            fs::write(target.join("colors.toml"), PALETTE).unwrap();
            let link = paths.themes[0].clone();
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink("../target", &link).unwrap();
            let seen = Rc::new(RefCell::new(Vec::new()));
            let output = seen.clone();
            let context = glib::MainContext::new();
            context
                .with_thread_default(|| {
                    let _watcher = watch(paths, move |theme: Option<Theme>| {
                        output.borrow_mut().push(theme.is_some());
                    });
                    let wait_for = |count| {
                        let seen = seen.clone();
                        context.block_on(glib::future_with_timeout(
                            Duration::from_secs(10),
                            async move {
                                while seen.borrow().len() < count {
                                    glib::timeout_future(Duration::from_millis(10)).await;
                                }
                            },
                        ))
                    };
                    // El enlace no cambia: solo se mueve la carpeta a la que apunta.
                    fs::rename(&target, &away).unwrap();
                    assert!(wait_for(2).is_ok(), "no se publicó la retirada del destino");
                    fs::rename(&away, &target).unwrap();
                    assert!(wait_for(3).is_ok(), "no se publicó la vuelta del destino");
                })
                .unwrap();
            assert_eq!(*seen.borrow(), [true, false, true]);
        }
    }
}
