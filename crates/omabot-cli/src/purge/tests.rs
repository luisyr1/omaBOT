//! Todo ocurre en carpetas y un llavero ficticio que crea la propia prueba: [`assert_sandbox`] falla
//! si alguna ruta sale del entorno aislado. El servicio, la terminal y `/proc` también son falsos.

use super::*;
use omabot_proto::ownership;
use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::process::Command;

/// Ninguna ruta puede quedar fuera de la carpeta de la prueba.
fn assert_sandbox(temp: &Path, world: &World) {
    let temp = temp.canonicalize().unwrap();
    let mut paths = vec![&world.data, &world.socket, &world.proc_root];
    paths.extend(&world.trash);
    paths.extend(world.protected.iter().flatten());
    paths.extend(world.retained.iter().map(|(path, _)| path));
    for path in paths {
        assert!(
            path.starts_with(&temp),
            "{path:?} no es de la prueba: no se mueve nada"
        );
    }
}

struct Script {
    terminal: bool,
    answer: Option<&'static str>,
    answers: Vec<&'static str>,
    said: String,
    /// Se ejecuta al pedir la confirmación: otro proceso, mientras la persona lee.
    meanwhile: Option<Box<dyn FnMut()>>,
}

impl Script {
    fn new(answer: &'static str) -> Self {
        Self {
            terminal: true,
            answer: Some(answer),
            answers: Vec::new(),
            said: String::new(),
            meanwhile: None,
        }
    }
}

impl Console for Script {
    fn is_terminal(&self) -> bool {
        self.terminal
    }
    fn say(&mut self, text: &str) {
        self.said.push_str(text);
    }
    fn ask(&mut self, prompt: &str) -> Res<Option<String>> {
        self.said.push_str(prompt);
        if let Some(act) = &mut self.meanwhile {
            act();
        }
        let answer = if self.answers.is_empty() {
            self.answer
        } else {
            Some(self.answers.remove(0))
        };
        Ok(answer.map(str::to_owned))
    }
}

#[derive(Default)]
struct FakeService {
    running: bool,
    stuck: bool,
    /// El proceso muere al ir a quitar el servicio.
    dies: bool,
    removed: u32,
}

/// Un corte: el proceso acaba aquí, sin deshacer nada.
fn die() -> ! {
    std::panic::resume_unwind(Box::new("corte ficticio"))
}

/// Ejecuta las órdenes que un aviso da para pegar en la terminal y empiezan así, y devuelve lo que
/// escriben. Pueden ocupar varias líneas.
fn paste(text: &str, starts: &[&str]) -> String {
    let (mut ran, mut said) = (0, String::new());
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(first) = line.strip_prefix("  ") else {
            continue;
        };
        if starts.iter().any(|s| first.starts_with(s)) {
            let mut order = first.to_owned();
            while order.ends_with("&&") || order.ends_with("||") {
                order.push('\n');
                order.push_str(lines.next().unwrap());
            }
            let out = Command::new("sh").args(["-c", &order]).output().unwrap();
            assert!(out.status.success(), "{order}: {out:?}");
            said.push_str(std::str::from_utf8(&out.stdout).unwrap());
            ran += 1;
        }
    }
    assert!(ran >= starts.len(), "faltan órdenes en:\n{text}");
    said
}

/// La orden para volver atrás, con el sitio ocupado: no cambia nada, tampoco el apunte ni la pista.
fn paste_over_something(s: &Sandbox, text: &str) {
    private(&s.world.data);
    let before = snapshot(&s.home());
    let said = paste(text, &["mv "]);
    assert!(said.contains("No se ha terminado de restaurar"), "{said}");
    assert_eq!(snapshot(&s.home()), before);
    fs::remove_dir(&s.world.data).unwrap();
}

/// La orden para terminar, con un `omabot` de mentira que acaba así.
fn paste_finish(text: &str, uninstalled: bool) {
    let code = i32::from(!uninstalled);
    let fake =
        format!("  omabot() {{ [ \"$*\" = uninstall ] && return {code}; }}; omabot uninstall");
    let text = text.replace("  omabot uninstall", &fake);
    let text = text.replace(
        "\n\n2. ",
        if uninstalled { "\n" } else { " ||\n    true\n" },
    );
    paste(&text, &["omabot() "]);
}

impl Service for FakeService {
    fn verify(&mut self, _data: &Path) -> Res<()> {
        if self.running { Err(running()) } else { Ok(()) }
    }
    fn remove(&mut self) -> Res<String> {
        if self.dies {
            die();
        }
        if self.stuck {
            return Err("fallo ficticio de systemd".into());
        }
        self.removed += 1;
        Ok("Servicio quitado".into())
    }
}

struct Sandbox {
    temp: tempfile::TempDir,
    world: World,
    service: FakeService,
    keyring: FakeKeyring,
}

#[derive(Default)]
struct FakeKeyring {
    entries: Vec<keyring::Entry>,
    deleted: Vec<String>,
    attempted: Vec<String>,
    fail_on: Option<String>,
    replace_on_delete: Option<keyring::Entry>,
}

impl keyring::Keyring for FakeKeyring {
    fn list(&mut self) -> Res<Vec<keyring::Entry>> {
        Ok(self.entries.clone())
    }

    fn delete(&mut self, chosen: &keyring::Entry) -> Res<()> {
        let reference = chosen.reference.as_deref().unwrap_or_default();
        self.attempted.push(reference.to_owned());
        if self.fail_on.as_deref() == Some(reference) {
            return Err("fallo ficticio del llavero".into());
        }
        if let Some(replacement) = self.replace_on_delete.take()
            && let Some(entry) = self.entries.first_mut()
        {
            *entry = replacement;
        }
        let Some(index) = self.entries.iter().position(|entry| {
            entry.reference == chosen.reference
                && entry.identity == chosen.identity
                && entry.collection == chosen.collection
                && entry.target == chosen.target
                && entry.in_daemon_scope
        }) else {
            return Err("la credencial cambió de objeto o ámbito; se conserva".into());
        };
        self.deleted.push(reference.to_owned());
        self.entries.remove(index);
        Ok(())
    }
}

fn credential(reference: &str) -> keyring::Entry {
    keyring::Entry {
        reference: Some(reference.into()),
        target: Some("default".into()),
        collection: Some("/org/freedesktop/secrets/collection/default".into()),
        identity: Some(format!(
            "/org/freedesktop/secrets/collection/default/{reference}"
        )),
        in_daemon_scope: true,
    }
}

fn out_of_scope_credential(reference: &str) -> keyring::Entry {
    keyring::Entry {
        in_daemon_scope: false,
        target: Some("custom".into()),
        ..credential(reference)
    }
}

fn private(path: &Path) {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .unwrap();
}

fn put(path: &Path, text: &str) {
    private(path.parent().unwrap());
    fs::write(path, text).unwrap();
}

type Snapshot = BTreeMap<PathBuf, Vec<u8>>;

/// Todo lo que hay en `dir`, con rutas desde ella y el contenido de cada fichero o enlace.
fn snapshot(dir: &Path) -> Snapshot {
    fn walk(root: &Path, dir: &Path, out: &mut Snapshot) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let content = if meta.is_file() {
                fs::read(&path).unwrap()
            } else if meta.is_symlink() {
                fs::read_link(&path).unwrap().into_os_string().into_vec()
            } else {
                Vec::new()
            };
            out.insert(path.strip_prefix(root).unwrap().to_owned(), content);
            if meta.is_dir() {
                walk(root, &path, out);
            }
        }
    }
    let mut out = Snapshot::new();
    walk(dir, dir, &mut out);
    out
}

impl Sandbox {
    /// Cuenta ficticia con datos marcados, y sin papelera todavía.
    fn new() -> Self {
        Self::named("omabot")
    }

    fn named(name: &str) -> Self {
        let temp = tempfile::Builder::new()
            .prefix("omabot-purge-")
            .tempdir()
            .unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let share = home.join(".local/share");
        private(&share);
        put(&root.join("proc/7/comm"), "init\n");
        put(
            &root.join("proc/self/mountinfo"),
            "22 1 0:21 / / rw - ext4 /dev/x rw\n",
        );
        private(&root.join("run"));
        let data = share.join(name);
        assert!(ownership::create_for_new_directory(&data).unwrap());
        let world = World {
            trash: Some(share.join("Trash")),
            protected: Ok(vec![home.clone(), home.join(".local"), share]),
            data,
            socket: root.join("run/omabot/omabotd.sock"),
            proc_root: root.join("proc"),
            retained: Vec::new(),
            omabot: "omabot".into(),
        };
        let s = Self {
            temp,
            world,
            service: FakeService::default(),
            keyring: FakeKeyring::default(),
        };
        create_profile_database(&s.data("omabot.sqlite"));
        put(&s.data("bots/uno/SOUL.md"), "x");
        put(&s.data("notas mías.txt"), "mío");
        put(&s.data("worktrees/tarea/nuevo.txt"), "trabajo sin subir");
        put(&s.home().join("fuera/x"), "ajeno");
        symlink(s.home().join("fuera"), s.data("enlace")).unwrap();
        s
    }

    fn root(&self) -> PathBuf {
        self.temp.path().canonicalize().unwrap()
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    fn data(&self, path: &str) -> PathBuf {
        self.world.data.join(path)
    }

    fn trash(&self) -> PathBuf {
        self.world.trash.clone().unwrap()
    }

    fn run(&mut self, console: &mut Script) -> Res<String> {
        self.run_with(console, &mut |_| Ok(()))
    }

    fn run_with(&mut self, console: &mut Script, hook: Hook) -> Res<String> {
        assert_sandbox(&self.root(), &self.world);
        run_with(
            &self.world,
            console,
            &mut self.service,
            &mut self.keyring,
            hook,
        )
    }

    /// Ejecuta `act` al llegar a ese momento del traslado, que tiene que acabar en error.
    fn fails_at(&mut self, step: Step, act: &mut dyn FnMut() -> io::Result<()>) -> String {
        let mut reached = false;
        let mut hook = |now| {
            if now != step {
                return Ok(());
            }
            reached = true;
            act()
        };
        let err = self
            .run_with(&mut Script::new(CONFIRM), &mut hook)
            .unwrap_err();
        assert!(reached, "{step:?}: {err}");
        assert_eq!(self.service.removed, 0, "{step:?}");
        err
    }

    /// Un corte en ese momento del traslado o, sin él, al ir a quitar el servicio.
    fn cut_at(&mut self, step: Option<Step>) {
        self.service.dies = step.is_none();
        let mut hook = |now| {
            if Some(now) == step {
                die();
            }
            Ok(())
        };
        let run =
            std::panic::AssertUnwindSafe(|| self.run_with(&mut Script::new(CONFIRM), &mut hook));
        assert!(std::panic::catch_unwind(run).is_err(), "{step:?}");
        self.service.dies = false;
        assert_eq!(self.service.removed, 0);
    }

    fn reserve(&self) -> PathBuf {
        reserve_path(&self.world.data).unwrap()
    }

    /// Ni carpetas ni apuntes en la papelera.
    fn assert_empty_trash(&self) {
        for dir in ["files", "info"] {
            assert_eq!(fs::read_dir(self.trash().join(dir)).unwrap().count(), 0);
        }
    }

    /// Falla con ese motivo, sin mover nada ni quitar el servicio.
    fn refused(&mut self, why: &str) {
        let before = snapshot(&self.home());
        let err = self.run(&mut Script::new(CONFIRM)).unwrap_err();
        assert!(err.contains(why), "{why}: {err}");
        assert_eq!(snapshot(&self.home()), before, "{why}");
        assert_eq!(self.service.removed, 0);
    }

    /// Lo que hace un gestor de archivos: lee el apunte y devuelve la carpeta a donde dice.
    fn restore(&self, name: &str) -> PathBuf {
        let note = self.trash().join(format!("info/{name}.trashinfo"));
        let text = fs::read_to_string(&note).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("[Trash Info]"));
        let path = lines.next().unwrap().strip_prefix("Path=").unwrap();
        let date = lines.next().unwrap().strip_prefix("DeletionDate=").unwrap();
        date.parse::<jiff::civil::DateTime>().unwrap();
        let mut bytes = Vec::new();
        let mut parts = path.split('%');
        bytes.extend(parts.next().unwrap().bytes());
        for part in parts {
            bytes.push(u8::from_str_radix(&part[..2], 16).unwrap());
            bytes.extend(part[2..].bytes());
        }
        let target = PathBuf::from(OsString::from_vec(bytes));
        assert!(target.starts_with(self.root()));
        fs::rename(self.trash().join("files").join(name), &target).unwrap();
        fs::remove_file(note).unwrap();
        target
    }
}

fn create_profile_database(path: &Path) {
    private(path.parent().unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE engine_configs (engine_id TEXT PRIMARY KEY, secret_ref TEXT);
         CREATE TABLE plugins (id TEXT PRIMARY KEY, kind TEXT, secret_refs TEXT NOT NULL);
         CREATE TABLE bot_secrets (secret_ref TEXT NOT NULL);
         CREATE TABLE connections (provider TEXT, credential_ref TEXT);
         CREATE TABLE daemon_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
    .unwrap();
}

#[test]
#[should_panic(expected = "no es de la prueba")]
fn the_guard_rejects_paths_of_the_real_account() {
    let mut s = Sandbox::new();
    s.world.trash = Some(PathBuf::from("/home/cuenta-real/.local/share/Trash"));
    let _ = s.run(&mut Script::new(CONFIRM));
}

#[test]
fn the_whole_folder_goes_to_the_trash_and_can_be_restored() {
    // Con espacios, tildes y un `%`, que el apunte tiene que escapar.
    for name in ["omabot", "mis datos 100% ñ"] {
        let mut s = Sandbox::named(name);
        let (data, all) = (snapshot(&s.world.data), snapshot(&s.home()));
        let mut console = Script::new(CONFIRM);
        let out = s.run(&mut console).unwrap();
        let place = s.trash().join("files").join(name);
        assert!(out.contains(&format!("{place:?}")), "{out}");
        for text in [&console.said, &out] {
            assert!(text.contains("llavero"), "{text}");
            assert!(text.contains("ocupando espacio"), "{text}");
            assert!(text.contains("para siempre"), "{text}");
        }
        assert!(console.said.contains("trabajo de los bots sin subir"));
        assert!(out.contains("omabot service enable --ahora"), "{out}");
        assert!(!s.world.data.exists());
        assert_eq!(snapshot(&place), data);
        assert_eq!(s.service.removed, 1);
        let mode = fs::metadata(s.trash()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        // Repetir no es un error.
        let again = s.run(&mut Script::new(CONFIRM)).unwrap();
        assert!(again.contains("No hay datos que mover"), "{again}");

        assert_eq!(s.restore(name), s.world.data);
        for empty in ["files", "info", ""] {
            fs::remove_dir(s.trash().join(empty)).unwrap();
        }
        assert_eq!(snapshot(&s.home()), all);
        // La marca sigue valiendo: se puede repetir.
        s.run(&mut Script::new(CONFIRM)).unwrap();
    }
}

#[test]
fn recovery_steps_use_the_full_path_outside_the_path() {
    let mut s = Sandbox::new();
    s.world.omabot = "'/opt/mi app/omabot'".into();
    let out = s.run(&mut Script::new(CONFIRM)).unwrap();
    for order in ["install\n", "status. ", "enable --ahora\n"] {
        let order = format!("'/opt/mi app/omabot' service {order}");
        assert!(out.contains(&order), "falta {order:?} en {out}");
    }
    assert!(!out.contains("omabot service"), "{out}");
}

#[test]
fn nothing_moves_without_a_terminal_or_the_exact_words() {
    let mut s = Sandbox::new();
    let before = snapshot(&s.home());
    let mut blind = Script::new(CONFIRM);
    blind.terminal = false;
    let err = s.run(&mut blind).unwrap_err();
    assert!(err.contains("solo funciona en una terminal"), "{err}");
    assert!(blind.said.is_empty());
    for answer in [
        None,
        Some(""),
        Some("sí"),
        Some("MOVER MIS DATOS"),
        Some("borrar mis datos"),
    ] {
        let mut console = Script::new("");
        console.answer = answer;
        let err = s.run(&mut console).unwrap_err();
        assert!(err.contains("no se ha movido nada"), "{err}");
    }
    assert_eq!(snapshot(&s.home()), before);
    assert_eq!(s.service.removed, 0);
}

#[test]
fn the_preview_shows_what_matters_and_touches_nothing() {
    let mut s = Sandbox::new();
    let config = s.home().join(".config/omabot");
    s.world
        .retained
        .push((config.clone(), "no tiene marca de propiedad".into()));
    let before = snapshot(&s.home());
    let out = preview(&s.world);
    let size = human_size(used(&s.world.data).unwrap());
    for part in [
        format!("{:?} ({size})", s.world.data),
        format!("Papelera: {:?}", s.trash()),
        "puede haber trabajo de los bots sin subir".to_owned(),
        "La carpeta de datos no se borra todavía".to_owned(),
        "Si la orden se corta a medias".to_owned(),
        format!("{:?}", s.reserve()),
        "entradas del llavero".to_owned(),
        format!("{:?}", config),
        "no tiene marca de propiedad".to_owned(),
    ] {
        assert!(out.contains(&part), "falta «{part}» en:\n{out}");
    }
    assert_eq!(snapshot(&s.home()), before);
    assert!(!s.trash().exists(), "ni la papelera");
    assert!(!s.world.socket.parent().unwrap().exists(), "ni el cerrojo");
}

#[test]
fn confirmed_purge_keeps_unmarked_config_logs_and_runtime_resources() {
    let mut s = Sandbox::new();
    let config = s.home().join(".config/omabot");
    let logs = s.home().join(".local/state/omabot/logs");
    let runtime = s.world.socket.parent().unwrap().to_path_buf();
    put(&config.join("config.toml"), "config ficticia");
    put(&logs.join("omabotd.log"), "registro ficticio");
    put(&runtime.join("dato-ajeno"), "recurso sin marca");
    s.world.retained = vec![
        (config.clone(), "sin marca de propiedad".into()),
        (
            logs.parent().unwrap().to_path_buf(),
            "sin marca de propiedad".into(),
        ),
        (runtime.clone(), "sin marca de propiedad".into()),
    ];
    let mut console = Script::new(CONFIRM);

    let out = s.run(&mut console).unwrap();

    assert!(out.contains("Credenciales retiradas: 0"), "{out}");
    assert!(console.said.contains(&format!("{config:?}")));
    assert!(
        console
            .said
            .contains(&format!("{:?}", logs.parent().unwrap()))
    );
    assert!(console.said.contains(&format!("{runtime:?}")));
    assert_eq!(
        fs::read(config.join("config.toml")).unwrap(),
        b"config ficticia"
    );
    assert_eq!(
        fs::read(logs.join("omabotd.log")).unwrap(),
        b"registro ficticio"
    );
    assert_eq!(
        fs::read(runtime.join("dato-ajeno")).unwrap(),
        b"recurso sin marca"
    );
}

#[test]
fn the_isolated_preview_lists_metadata_and_keeps_unattributed_credentials() {
    let mut s = Sandbox::new();
    let db = rusqlite::Connection::open(s.data("omabot.sqlite")).unwrap();
    db.execute(
        "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', ?1)",
        ["referencia-propia"],
    )
    .unwrap();
    s.keyring.entries = vec![
        credential("referencia-propia"),
        credential("referencia-otro-perfil"),
    ];
    drop(db);
    let before = snapshot(&s.home());

    let out = preview_with(&s.world, &mut s.keyring);

    assert!(out.contains("Motor Claude"), "{out}");
    assert!(out.contains("entrada #2"), "{out}");
    assert!(
        !out.contains("referencia-propia"),
        "no expone referencias: {out}"
    );
    assert!(
        !out.contains("referencia-otro-perfil"),
        "no expone referencias: {out}"
    );
    assert!(
        out.contains("se conserva (la base del perfil no acredita"),
        "{out}"
    );
    assert!(out.contains("nunca se leen los valores"), "{out}");
    assert!(s.keyring.deleted.is_empty());
    assert_eq!(snapshot(&s.home()), before);
    assert!(!s.trash().exists());
}

#[test]
fn profile_credentials_are_attributed_from_every_store_reference_source() {
    let s = Sandbox::new();
    let db = rusqlite::Connection::open(s.data("omabot.sqlite")).unwrap();
    db.execute_batch(
        "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', 'engine-ref');
         INSERT INTO plugins (id, kind, secret_refs) VALUES ('plugin-uno', 'github', '{\"token\":\"plugin-ref\"}');
         INSERT INTO bot_secrets (secret_ref) VALUES ('bot-ref');
         INSERT INTO connections (provider, credential_ref) VALUES ('google', 'connection-ref');
         INSERT INTO daemon_settings (key, value)
             VALUES ('forge_webhook', '{\"secret_ref\":\"webhook-ref\"}');",
    )
    .unwrap();
    drop(db);
    let mut keyring = FakeKeyring {
        entries: [
            "engine-ref",
            "plugin-ref",
            "bot-ref",
            "connection-ref",
            "webhook-ref",
            "untracked-ref",
        ]
        .into_iter()
        .map(credential)
        .collect(),
        ..FakeKeyring::default()
    };

    let plan = keyring::plan(&s.world.data, &mut keyring).unwrap();

    assert_eq!(
        plan.iter()
            .filter(|entry| matches!(&entry.ownership, keyring::Ownership::Profile(_)))
            .count(),
        4
    );
    assert_eq!(
        plan.iter()
            .filter(|entry| matches!(&entry.ownership, keyring::Ownership::Ambiguous(_)))
            .count(),
        2
    );
    assert!(plan.iter().any(|entry| matches!(
        &entry.ownership,
        keyring::Ownership::Ambiguous(reason) if reason.contains("etiqueta segura")
    )));
    assert!(plan.iter().any(|entry| matches!(
        &entry.ownership,
        keyring::Ownership::Ambiguous(reason) if reason.contains("base del perfil no acredita")
    )));
}

#[test]
fn confirmed_purge_deletes_only_selected_profile_references_and_keeps_another_profile_key() {
    let mut s = Sandbox::new();
    let other_profile = s.home().join(".local/share/omabot-otro");
    assert!(ownership::create_for_new_directory(&other_profile).unwrap());
    create_profile_database(&other_profile.join("omabot.sqlite"));
    rusqlite::Connection::open(other_profile.join("omabot.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', ?1)",
            ["referencia-otro-perfil"],
        )
        .unwrap();
    let db = rusqlite::Connection::open(s.data("omabot.sqlite")).unwrap();
    db.execute(
        "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', ?1)",
        ["referencia-propia"],
    )
    .unwrap();
    drop(db);
    s.keyring.entries = vec![
        credential("referencia-propia"),
        credential("referencia-otro-perfil"),
    ];
    let mut console = Script::new(CONFIRM);
    console.answers = vec!["borrar"];

    let out = s.run(&mut console).unwrap();

    assert!(out.contains("Credenciales retiradas: 1"), "{out}");
    assert_eq!(s.keyring.deleted, ["referencia-propia"]);
    assert_eq!(s.keyring.entries.len(), 1);
    assert_eq!(
        s.keyring.entries[0].reference.as_deref(),
        Some("referencia-otro-perfil")
    );
    assert!(console.said.contains("Si la usa otro programa o perfil"));
    assert!(other_profile.join(ownership::MARKER_FILE).exists());
    assert!(other_profile.join("omabot.sqlite").exists());
    assert_eq!(s.service.removed, 1);
    assert!(!s.world.data.exists());
}

#[test]
fn two_profile_credentials_have_stable_labels_and_only_the_selected_one_is_deleted() {
    let mut s = Sandbox::new();
    rusqlite::Connection::open(s.data("omabot.sqlite"))
        .unwrap()
        .execute_batch(
            "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', 'motor-uno');
             INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('codex', 'motor-dos');",
        )
        .unwrap();
    s.keyring.entries = vec![credential("motor-uno"), credential("motor-dos")];
    let mut console = Script::new(CONFIRM);
    console.answers = vec!["borrar"];

    let out = s.run(&mut console).unwrap();

    assert!(console.said.contains("Motor Claude"));
    assert!(console.said.contains("Motor Codex"));
    assert_eq!(s.keyring.deleted, ["motor-uno"]);
    assert!(out.contains("Credenciales retiradas: 1"));
}

#[test]
fn declining_the_final_confirmation_keeps_selected_credentials_and_profile_data() {
    let mut s = Sandbox::new();
    rusqlite::Connection::open(s.data("omabot.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', ?1)",
            ["referencia-propia"],
        )
        .unwrap();
    s.keyring.entries.push(credential("referencia-propia"));
    let before = snapshot(&s.home());
    let mut console = Script::new("");
    console.answers = vec!["borrar"];

    let err = s.run(&mut console).unwrap_err();

    assert!(err.contains("cancelado"), "{err}");
    assert!(s.keyring.deleted.is_empty());
    assert_eq!(snapshot(&s.home()), before);
    assert_eq!(s.service.removed, 0);
}

#[test]
fn a_keyring_failure_keeps_data_for_retry_and_reports_prior_deletions() {
    let mut s = Sandbox::new();
    let db = rusqlite::Connection::open(s.data("omabot.sqlite")).unwrap();
    db.execute_batch(
        "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', 'referencia-uno');
         INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('codex', 'referencia-dos');",
    )
    .unwrap();
    drop(db);
    s.keyring.entries = ["referencia-uno", "referencia-dos"]
        .into_iter()
        .map(credential)
        .collect();
    s.keyring.fail_on = Some("referencia-dos".into());
    let mut console = Script::new(CONFIRM);
    console.answers = vec!["borrar", "borrar"];

    let err = s.run(&mut console).unwrap_err();

    assert!(err.contains("fallo parcial del llavero"), "{err}");
    assert!(
        err.contains("se confirmaron 1 credenciales retiradas"),
        "{err}"
    );
    assert_eq!(s.keyring.deleted, ["referencia-uno"]);
    assert_eq!(s.keyring.attempted, ["referencia-uno", "referencia-dos"]);
    assert!(s.world.data.exists());
    assert_eq!(s.service.removed, 0);
    assert!(!s.trash().exists());

    s.keyring.fail_on = None;
    let mut retry = Script::new(CONFIRM);
    retry.answers = vec!["borrar"];
    s.run(&mut retry).unwrap();
    assert_eq!(
        s.keyring.attempted,
        ["referencia-uno", "referencia-dos", "referencia-dos"]
    );
    assert_eq!(s.keyring.deleted, ["referencia-uno", "referencia-dos"]);
    assert_eq!(s.service.removed, 1);
}

#[test]
fn duplicate_safe_labels_and_entries_outside_daemon_scope_are_preserved() {
    let s = Sandbox::new();
    let db = rusqlite::Connection::open(s.data("omabot.sqlite")).unwrap();
    db.execute_batch(
        "INSERT INTO plugins (id, kind, secret_refs) VALUES ('github-uno', 'github', '{\"token\":\"primera\"}');
         INSERT INTO plugins (id, kind, secret_refs) VALUES ('github-dos', 'github', '{\"token\":\"segunda\"}');",
    )
    .unwrap();
    drop(db);
    let mut keyring = FakeKeyring {
        entries: vec![credential("primera"), credential("segunda")],
        ..FakeKeyring::default()
    };

    let plan = keyring::plan(&s.world.data, &mut keyring).unwrap();

    assert!(plan.iter().all(|item| matches!(
        &item.ownership,
        keyring::Ownership::Ambiguous(reason) if reason.contains("etiqueta segura")
            || reason.contains("etiqueta segura se repite")
    )));
    let mut keyring = FakeKeyring {
        entries: vec![out_of_scope_credential("primera")],
        ..FakeKeyring::default()
    };
    let plan = keyring::plan(&s.world.data, &mut keyring).unwrap();
    assert!(matches!(
        &plan[0].ownership,
        keyring::Ownership::Ambiguous(reason) if reason.contains("colección o target")
    ));
}

#[test]
fn one_available_credential_with_a_duplicate_plugin_label_is_not_offered_or_deleted() {
    for available in [&["github-ref-b"][..], &["github-ref-a", "github-ref-b"][..]] {
        let mut s = Sandbox::new();
        rusqlite::Connection::open(s.data("omabot.sqlite"))
            .unwrap()
            .execute_batch(
                "INSERT INTO plugins (id, kind, secret_refs) VALUES ('plugin-a-uno', 'github', '{\"token\":\"github-ref-a\"}');
                 INSERT INTO plugins (id, kind, secret_refs) VALUES ('plugin-a-dos', 'github', '{\"token\":\"github-ref-a\"}');
                 INSERT INTO plugins (id, kind, secret_refs) VALUES ('plugin-b', 'github', '{\"token\":\"github-ref-b\"}');",
            )
            .unwrap();
        s.keyring.entries = available.iter().copied().map(credential).collect();
        let mut console = Script::new(CONFIRM);

        let out = s.run(&mut console).unwrap();

        assert!(!console.said.contains("¿Borrar «"), "{}", console.said);
        assert!(
            console.said.lines().any(|line| {
                line.starts_with("  entrada #1: se conserva (")
                    && line.contains(
                        "el perfil no tiene una etiqueta segura y única para identificarla",
                    )
            }),
            "{}",
            console.said
        );
        let diagnoses = console
            .said
            .lines()
            .filter(|line| {
                line.contains("entrada #")
                    && line.contains(
                        "se conserva (el perfil no tiene una etiqueta segura y única para identificarla)",
                    )
            })
            .count();
        assert_eq!(diagnoses, available.len(), "{}", console.said);
        assert_eq!(s.keyring.attempted.len(), 0);
        assert!(s.keyring.deleted.is_empty());
        assert_eq!(
            s.keyring
                .entries
                .iter()
                .filter_map(|entry| entry.reference.as_deref())
                .collect::<Vec<_>>(),
            available.to_vec()
        );
        assert!(
            out.contains(&format!(
                "credenciales conservadas o ambiguas: {}",
                available.len()
            )),
            "{out}"
        );
    }
}

#[test]
fn replacement_after_confirmation_is_not_deleted() {
    for changed in ["object", "collection", "target"] {
        let mut s = Sandbox::new();
        rusqlite::Connection::open(s.data("omabot.sqlite"))
            .unwrap()
            .execute(
                "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', 'referencia-propia')",
                [],
            )
            .unwrap();
        s.keyring.entries.push(credential("referencia-propia"));
        let mut replacement = credential("referencia-propia");
        match changed {
            "object" => replacement.identity = Some("/objeto/sustituto".into()),
            "collection" => replacement.collection = Some("/otra/coleccion".into()),
            "target" => replacement.target = Some("otro-target".into()),
            _ => unreachable!(),
        }
        s.keyring.replace_on_delete = Some(replacement);
        let mut console = Script::new(CONFIRM);
        console.answers = vec!["borrar"];

        let err = s.run(&mut console).unwrap_err();

        assert!(err.contains("fallo parcial del llavero"), "{err}");
        assert!(err.contains("cambió de objeto o ámbito"), "{err}");
        assert!(s.keyring.deleted.is_empty());
        assert_eq!(
            s.keyring.entries[0].reference.as_deref(),
            Some("referencia-propia")
        );
        assert!(s.world.data.exists());
        assert_eq!(s.service.removed, 0);
    }
}

#[test]
fn an_occupied_name_in_the_trash_is_never_replaced() {
    let mut s = Sandbox::new();
    // Uno completo, otro sin apunte, un enlace roto y un apunte suelto.
    put(&s.trash().join("files/omabot/x"), "anterior");
    put(&s.trash().join("info/omabot.trashinfo"), "apunte anterior");
    put(&s.trash().join("files/omabot.2"), "sin apunte");
    symlink("/no/existe", s.trash().join("files/omabot.3")).unwrap();
    put(&s.trash().join("info/omabot.4.trashinfo"), "suelto");
    let before = snapshot(&s.trash());
    let out = s.run(&mut Script::new(CONFIRM)).unwrap();
    assert!(out.contains("files/omabot.5"), "{out}");
    let mut after = snapshot(&s.trash());
    after.retain(|path, _| !path.to_string_lossy().contains("omabot.5"));
    assert_eq!(after, before);
    assert_eq!(s.restore("omabot.5"), s.world.data);
}

#[test]
fn a_trash_that_cannot_be_used_leaves_everything_alone() {
    let mut s = Sandbox::new();
    let elsewhere = s.home().join("otra");
    private(&elsewhere);
    symlink(&elsewhere, s.trash()).unwrap();
    s.refused("es un enlace");
    assert!(preview(&s.world).contains("es un enlace"));
    fs::remove_file(s.trash()).unwrap();

    private(&s.trash());
    fs::set_permissions(s.trash(), fs::Permissions::from_mode(0o777)).unwrap();
    s.refused("otras cuentas pueden modificarla");
    fs::set_permissions(s.trash(), fs::Permissions::from_mode(0o700)).unwrap();
    put(&s.trash().join("files"), "no es una carpeta");
    s.refused("no es una carpeta");

    s.world.trash = Some(s.home().join("no/existe/Trash"));
    s.refused("no existe la carpeta que la contiene");
    s.world.trash = None;
    s.refused("no se sabe dónde está tu papelera");
}

/// Los datos pueden ser legibles por otros y estar protegidos solo por la carpeta de la que salen:
/// se cierran antes de moverlos, y la papelera puede estar a la vista.
#[test]
fn the_folder_is_closed_to_other_accounts_before_it_moves() {
    let mut s = Sandbox::new();
    let chmod = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    for dir in ["files", "info"] {
        private(&s.trash().join(dir));
        chmod(&s.trash().join(dir), 0o755);
    }
    chmod(&s.trash(), 0o755);
    chmod(&s.world.data, 0o755);
    chmod(&s.data("omabot.sqlite"), 0o644);

    let data = s.world.data.clone();
    let mut before = None;
    let mut hook = |step| {
        if step == Step::Reserve {
            before = Some(mode(&data));
        }
        Ok(())
    };
    s.run_with(&mut Script::new(CONFIRM), &mut hook).unwrap();
    assert_eq!(before, Some(0o700), "cerrada antes de moverla");
    assert_eq!(mode(&s.trash().join("files/omabot")), 0o700);
    // La papelera es de la persona: no se le cambian los permisos.
    assert_eq!(mode(&s.trash()), 0o755);
    assert_eq!(mode(&s.trash().join("files")), 0o755);
}

/// Falle donde falle antes de la papelera: no queda ni el apunte ni la reserva, y el servicio sigue.
#[test]
fn a_failed_move_leaves_the_data_and_the_service() {
    for step in [Step::Reserve, Step::SyncNote, Step::Check, Step::Publish] {
        let mut s = Sandbox::new();
        let data = snapshot(&s.world.data);
        let err = s.fails_at(step, &mut || Err(io::Error::other("fallo ficticio")));
        assert!(err.contains("no se han movido los datos"), "{err}");
        assert!(err.contains("fallo ficticio"), "{err}");
        assert!(err.contains("El servicio sigue igual"), "{err}");
        assert_eq!(snapshot(&s.world.data), data);
        s.assert_empty_trash();
        assert!(!s.reserve().exists());
        // Y se puede repetir.
        s.run(&mut Script::new(CONFIRM)).unwrap();
    }
}

#[test]
fn a_replacement_at_publish_is_returned_and_the_credited_folder_is_preserved() {
    let mut s = Sandbox::new();
    let original = snapshot(&s.world.data);
    let reserve = s.reserve();
    let saved = reserve.join("original-acreditada");
    let substitute = reserve.join("omabot");
    let mut hook = |step| {
        if step == Step::Publish {
            fs::rename(&substitute, &saved)?;
            private(&substitute);
            put(&substitute.join("sustituta.txt"), "ficticio");
        }
        Ok(())
    };

    let err = s
        .run_with(&mut Script::new(CONFIRM), &mut hook)
        .unwrap_err();

    assert!(err.contains(&format!("{:?}", s.world.data)), "{err}");
    assert!(err.contains(&format!("{saved:?}")), "{err}");
    assert!(err.contains("no es la carpeta acreditada"), "{err}");
    assert_eq!(
        snapshot(&s.world.data),
        BTreeMap::from([(PathBuf::from("sustituta.txt"), b"ficticio".to_vec()),])
    );
    assert_eq!(snapshot(&saved), original);
    s.assert_empty_trash();
    assert_eq!(s.service.removed, 0);
}

#[test]
fn a_replacement_between_the_last_check_and_rename_is_rolled_back() {
    let mut s = Sandbox::new();
    let original = snapshot(&s.world.data);
    let reserve = s.reserve();
    let saved = reserve.join("original-acreditada");
    let substitute = reserve.join("omabot");
    let mut hook = |step| {
        if step == Step::Rename {
            fs::rename(&substitute, &saved)?;
            private(&substitute);
            put(&substitute.join("sustituta.txt"), "ficticio");
        }
        Ok(())
    };

    let err = s
        .run_with(&mut Script::new(CONFIRM), &mut hook)
        .unwrap_err();

    assert!(err.contains(&format!("{:?}", s.world.data)), "{err}");
    assert!(err.contains(&format!("{saved:?}")), "{err}");
    assert!(err.contains("no es la carpeta acreditada"), "{err}");
    assert_eq!(
        snapshot(&s.world.data),
        BTreeMap::from([(PathBuf::from("sustituta.txt"), b"ficticio".to_vec()),])
    );
    assert_eq!(snapshot(&saved), original);
    s.assert_empty_trash();
    assert_eq!(s.service.removed, 0);
}

#[test]
fn a_move_verification_error_restores_the_original_without_mentioning_the_reserve() {
    let mut s = Sandbox::new();
    let before = snapshot(&s.world.data);
    let reserve = s.reserve();
    let err = s.fails_at(Step::Moved, &mut || Err(io::Error::other("fallo ficticio")));

    assert!(err.contains("no se pudo comprobar la identidad"), "{err}");
    assert!(err.contains("fallo ficticio"), "{err}");
    assert!(!err.contains(&format!("{reserve:?}")), "{err}");
    assert_eq!(snapshot(&s.world.data), before);
    assert!(!reserve.exists());
    s.assert_empty_trash();
    assert_eq!(s.service.removed, 0);
}

#[test]
fn a_replacement_with_an_occupied_return_slot_is_kept_out_of_the_trash() {
    check_occupied_return_slot(false, false);
    check_occupied_return_slot(true, false);
}

#[test]
fn a_failed_rescue_keeps_the_trash_note_and_identifies_each_folder() {
    check_occupied_return_slot(false, true);
}

fn check_occupied_return_slot(extra_collision: bool, fail_rescue: bool) {
    let mut s = Sandbox::new();
    let original = snapshot(&s.world.data);
    let reserve = s.reserve();
    let saved = reserve.join("original-acreditada");
    let slot = reserve.join("omabot");
    let first = reserve.join("rescatada-1");
    let place = s.trash().join("files/omabot");
    let note = s.trash().join("info/omabot.trashinfo");
    let mut hook = |step| {
        if step == Step::Rename {
            fs::rename(&slot, &saved)?;
            put(&slot.join("sustituta.txt"), "ficticio");
        }
        if step == Step::Moved {
            put(&slot.join("bloqueo.txt"), "ocupada");
            if extra_collision {
                put(&first.join("ajeno.txt"), "conservar");
            }
        }
        if step == Step::Rescue && fail_rescue {
            return Err(io::Error::other("fallo de disco ficticio"));
        }
        Ok(())
    };

    let err = s
        .run_with(&mut Script::new(CONFIRM), &mut hook)
        .unwrap_err();

    let substitute = if fail_rescue {
        assert!(err.contains("fallo de disco ficticio"), "{err}");
        assert!(err.contains(&format!("{note:?}")), "{err}");
        assert!(note.exists());
        place
    } else {
        s.assert_empty_trash();
        if extra_collision {
            assert_eq!(
                fs::read_to_string(first.join("ajeno.txt")).unwrap(),
                "conservar"
            );
            reserve.join("rescatada-2")
        } else {
            first
        }
    };
    assert!(err.contains("No se ha quitado el servicio"), "{err}");
    assert!(!s.world.data.exists());
    assert_eq!(
        snapshot(&substitute),
        BTreeMap::from([(PathBuf::from("sustituta.txt"), b"ficticio".to_vec())])
    );
    assert_eq!(snapshot(&saved), original);
    assert_eq!(
        fs::read_to_string(slot.join("bloqueo.txt")).unwrap(),
        "ocupada"
    );
    assert_eq!(s.service.removed, 0);

    // Tampoco tras reiniciar se ofrece trasladar el bloqueo al sitio del perfil.
    for text in [err, preview(&s.world)] {
        assert!(
            text.contains(&format!("La carpeta acreditada está en {saved:?}")),
            "{text}"
        );
        assert!(text.contains(&format!("{substitute:?}")), "{text}");
        assert!(text.contains(&format!("{slot:?}")), "{text}");
        assert!(!text.contains("mv -nT"), "{text}");
    }
    s.refused("La reserva ha cambiado");
}

/// La carpeta ya está en la papelera, pero el disco no lo confirma: no es un éxito.
#[test]
fn an_unconfirmed_move_says_where_the_data_is_and_keeps_the_service() {
    let mut s = Sandbox::named("mis 'datos'");
    let data = snapshot(&s.world.data);
    let err = s.fails_at(Step::Settle, &mut || {
        Err(io::Error::other("fallo ficticio"))
    });
    let place = s.trash().join("files/mis 'datos'");
    let note = s.trash().join("info/mis 'datos'.trashinfo");
    for part in [
        "ya ha cambiado de sitio".to_owned(),
        format!("{place:?}"),
        quoted(&note),
        "El servicio no se ha quitado".to_owned(),
    ] {
        assert!(err.contains(&part), "falta «{part}» en:\n{err}");
    }
    assert!(!err.contains("no se han movido"), "{err}");
    assert_eq!(snapshot(&place), data);

    // La orden que da devuelve los datos, y no reemplaza ni se mete en lo que haya.
    paste_over_something(&s, &err);
    assert!(note.exists() && s.reserve().exists());
    assert_eq!(paste(&err, &["mv "]), "");
    assert_eq!(snapshot(&s.world.data), data);
    assert!(!s.reserve().exists());
    s.assert_empty_trash();
    s.run(&mut Script::new(CONFIRM)).unwrap();
}

#[test]
fn a_post_move_failure_keeps_its_recovery_diagnostic_and_counts_one_credential() {
    let mut s = Sandbox::new();
    rusqlite::Connection::open(s.data("omabot.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO engine_configs (engine_id, secret_ref) VALUES ('claude', 'credencial-prueba')",
            [],
        )
        .unwrap();
    s.keyring.entries.push(credential("credencial-prueba"));
    let mut console = Script::new(CONFIRM);
    console.answers = vec!["borrar"];
    let mut hook = |step| {
        if step == Step::Settle {
            Err(io::Error::other("fallo ficticio"))
        } else {
            Ok(())
        }
    };

    let err = s.run_with(&mut console, &mut hook).unwrap_err();

    assert!(
        err.contains("La carpeta de datos ya ha cambiado de sitio"),
        "{err}"
    );
    assert!(
        err.contains("Credenciales retiradas antes del fallo: 1"),
        "{err}"
    );
    assert!(!err.contains("no se ha movido nada"), "{err}");
    assert_eq!(s.keyring.deleted, ["credencial-prueba"]);
}

/// Un corte con la carpeta ya en la papelera, antes de quitar el servicio: la siguiente ejecución
/// dice su nombre definitivo y cómo terminar o volver atrás.
#[test]
fn after_a_cut_the_next_run_knows_where_the_data_went() {
    for step in [Some(Step::Settle), None] {
        let mut s = Sandbox::named("mis 'datos'");
        put(&s.trash().join("files/mis 'datos'/x"), "de otra vez");
        let all = snapshot(&s.home());
        s.cut_at(step);
        let place = s.trash().join("files/mis 'datos'.2");
        assert!(place.join("omabot.sqlite").exists());

        for part in [format!("{place:?}"), "omabot uninstall".to_owned()] {
            s.refused(&part);
            assert!(preview(&s.world).contains(&part), "{part}");
        }
        // Tampoco lo tapa un servicio en marcha, que habrá creado una carpeta vacía.
        private(&s.world.data);
        s.service.running = true;
        s.refused("en marcha");
        s.refused(&format!("{place:?}"));
        s.service.running = false;
        s.refused(&format!("{place:?}"));
        fs::remove_dir(&s.world.data).unwrap();

        // Las órdenes que da lo dejan todo como estaba.
        paste_over_something(&s, &preview(&s.world));
        assert_eq!(paste(&preview(&s.world), &["mv "]), "");
        fs::remove_dir(s.trash().join("info")).unwrap();
        assert_eq!(snapshot(&s.home()), all);
        s.run(&mut Script::new(CONFIRM)).unwrap();
    }
}

/// Terminar no toca lo que hay en la papelera, y la pista solo se va si el servicio se ha quitado.
#[test]
fn finishing_after_a_cut_keeps_the_data_and_its_note() {
    let mut s = Sandbox::named("mis 'datos'");
    s.cut_at(None);
    let (cut, trash) = (snapshot(&s.home()), snapshot(&s.trash()));
    paste_finish(&preview(&s.world), false);
    assert_eq!(snapshot(&s.home()), cut);
    paste_finish(&preview(&s.world), true);
    assert!(!s.reserve().exists());
    assert_eq!(snapshot(&s.trash()), trash);
    assert_eq!(s.restore("mis 'datos'"), s.world.data);
}

#[test]
fn after_a_cut_a_folder_that_is_not_in_the_trash_is_explained_too() {
    let tidy = ["rm ", "rmdir "];
    // Antes de apartarla: sigue en su sitio.
    let mut s = Sandbox::new();
    s.cut_at(Some(Step::Reserve));
    s.refused("Hay una carpeta de datos en su sitio");
    paste(&preview(&s.world), &tidy);
    s.run(&mut Script::new(CONFIRM)).unwrap();

    // Apartada, con la pista ya escrita o sin ella.
    for step in [Step::SyncNote, Step::Publish] {
        let mut s = Sandbox::new();
        let data = snapshot(&s.world.data);
        s.cut_at(Some(step));
        s.refused(&format!("{:?}", s.reserve().join("omabot")));
        paste_over_something(&s, &preview(&s.world));
        assert_eq!(paste(&preview(&s.world), &["mv "]), "");
        assert_eq!(snapshot(&s.world.data), data);
        assert!(!s.reserve().exists());
        s.run(&mut Script::new(CONFIRM)).unwrap();
    }

    // La persona la restauró, o ya no está en la papelera y su nombre lo tiene otra.
    let mut s = Sandbox::new();
    s.cut_at(None);
    s.restore("omabot");
    s.refused("Tus datos están en su sitio");
    paste(&preview(&s.world), &tidy);
    s.cut_at(None);
    let place = s.trash().join("files/omabot");
    fs::rename(&place, s.home().join("en otro sitio")).unwrap();
    private(&place);
    s.refused("ya no están ahí");
    s.refused(&format!("{place:?}"));
    paste(&preview(&s.world), &tidy);
    assert!(!s.reserve().exists());
}

/// Con la carpeta ya apartada cambia la marca o aparece un montaje: no llega a la papelera.
#[test]
fn the_mark_and_the_mounts_are_checked_again_before_the_trash() {
    let mut s = Sandbox::new();
    let marker = s.reserve().join("omabot").join(ownership::MARKER_FILE);
    let err = s.fails_at(Step::Check, &mut || fs::write(&marker, "otra cosa\n"));
    assert!(err.contains("la marca o los permisos cambiaron"), "{err}");
    assert!(s.data("omabot.sqlite").exists());
    s.assert_empty_trash();

    let mut s = Sandbox::new();
    let list = s.root().join("proc/self/mountinfo");
    let point = s.reserve().join("omabot/bots");
    let err = s.fails_at(Step::Check, &mut || {
        let line = format!("9 22 8:1 / {} rw - ext4 y rw\n", point.display());
        fs::write(&list, line)
    });
    assert!(err.contains("hay algo montado en"), "{err}");
    assert!(s.data("omabot.sqlite").exists());
    s.assert_empty_trash();
}

/// Los datos ya se han movido, pero el servicio no se deja quitar.
#[test]
fn a_failure_after_the_move_says_where_the_data_is() {
    let mut s = Sandbox::new();
    s.service.stuck = true;
    let data = snapshot(&s.world.data);
    let err = s.run(&mut Script::new(CONFIRM)).unwrap_err();
    let place = s.trash().join("files/omabot");
    assert!(err.contains(&format!("{place:?}")), "{err}");
    assert!(err.contains("fallo ficticio de systemd"), "{err}");
    assert_eq!(snapshot(&place), data);
    // La pista sigue mientras el servicio no esté quitado.
    s.refused(&format!("{place:?}"));
    s.restore("omabot");
    assert_eq!(snapshot(&s.world.data), data);
}

/// Otra carpeta ocupa el sitio justo antes de mover: vuelve a donde estaba.
#[test]
fn a_swap_at_the_last_instant_gives_the_newcomer_back() {
    let mut s = Sandbox::new();
    let data = s.world.data.clone();
    let aside = data.with_file_name("apartada");
    let err = s.fails_at(Step::Reserve, &mut || {
        fs::rename(&data, &aside)?;
        put(&data.join("ajeno"), "ajeno");
        Ok(())
    });
    assert!(err.contains("cambió en el último momento"), "{err}");
    assert!(
        !err.contains(&format!("{:?}", s.reserve())),
        "no debe mencionar una reserva que ya se eliminó: {err}"
    );
    assert!(err.contains("no se sabe dónde está"), "{err}");
    assert_eq!(fs::read_to_string(data.join("ajeno")).unwrap(), "ajeno");
    assert!(aside.join("omabot.sqlite").exists());
    s.assert_empty_trash();
    assert!(!s.reserve().exists());
}

/// Además, el sitio se vuelve a ocupar y no se puede devolver: se conserva fuera de la papelera, y
/// la siguiente ejecución no sigue hasta que se resuelva.
#[test]
fn what_cannot_be_given_back_is_kept_out_of_the_trash() {
    for foreign in [true, false] {
        let mut s = Sandbox::new();
        let data = s.world.data.clone();
        let mut hook = |step| {
            if step == Step::Reserve && foreign {
                fs::rename(&data, data.with_file_name("apartada"))?;
                put(&data.join("ajeno"), "ajeno");
            }
            if step == Step::Check {
                put(&data.join("nuevo"), "nuevo");
                if !foreign {
                    return Err(io::Error::other("fallo ficticio"));
                }
            }
            Ok(())
        };
        let err = s
            .run_with(&mut Script::new(CONFIRM), &mut hook)
            .unwrap_err();
        let kept = s.reserve().join("omabot");
        assert!(err.contains(&format!("{kept:?}")), "{err}");
        assert!(err.contains("No está en la papelera"), "{err}");
        assert!(!err.contains("no se han movido"), "{err}");
        let inside = if foreign { "ajeno" } else { "omabot.sqlite" };
        assert!(kept.join(inside).exists());
        assert_eq!(fs::read_to_string(data.join("nuevo")).unwrap(), "nuevo");
        s.assert_empty_trash();
        assert_eq!(s.service.removed, 0);

        s.refused("se quedó a medias");
        assert!(preview(&s.world).contains(&format!("{:?}", s.reserve())));
    }
}

#[test]
fn everything_is_checked_again_after_the_confirmation() {
    let mut s = Sandbox::new();
    let data = s.world.data.clone();
    let proc = s.root().join("proc/4242/comm");
    let started = {
        let proc = proc.clone();
        move || put(&proc, "omabotd\n")
    };
    let replaced = {
        let data = data.clone();
        move || {
            fs::rename(&data, data.with_file_name("apartada")).unwrap();
            assert!(ownership::create_for_new_directory(&data).unwrap());
        }
    };
    let acts: [Box<dyn FnMut()>; 2] = [Box::new(started), Box::new(replaced)];
    for (why, act) in ["en marcha", "ha cambiado"].into_iter().zip(acts) {
        let mut console = Script::new(CONFIRM);
        console.meanwhile = Some(act);
        let err = s.run(&mut console).unwrap_err();
        assert!(err.contains(why), "{err}");
        let _ = fs::remove_file(&proc);
        let _ = fs::remove_dir(proc.parent().unwrap());
    }
    assert!(data.exists() && data.with_file_name("apartada/omabot.sqlite").exists());
    assert!(!s.trash().exists());
    assert_eq!(s.service.removed, 0);
}

#[test]
fn refuses_while_omabot_runs_or_when_it_cannot_tell() {
    let mut s = Sandbox::new();
    s.service.running = true;
    s.refused("en marcha");
    s.service.running = false;

    // El cerrojo de cualquiera de los dos sockets.
    for lock in ["omabotd.sock.lock", "omabotd.sock.mcp.lock"] {
        let path = s.root().join("run/omabot").join(lock);
        put(&path, "");
        let held = File::open(&path).unwrap();
        held.try_lock().unwrap();
        s.refused("en marcha");
        held.unlock().unwrap();
    }

    // Un daemon con otro socket reserva la carpeta, aunque no salga en `/proc`.
    let held = ownership::lock_data_dir(&s.world.data).unwrap();
    s.refused("en marcha");
    held.unlock().unwrap();

    // Otro omabotd anterior al cerrojo, o un motor que sigue dentro.
    let proc = s.root().join("proc/4242");
    put(&proc.join("comm"), "omabotd\n");
    s.refused("en marcha");
    put(&proc.join("comm"), "renombrado\n");
    put(&proc.join("cmdline"), "/opt/omabotd\0--x\0");
    s.refused("en marcha");
    put(&proc.join("cmdline"), "node\0");
    symlink(s.data("bots"), proc.join("cwd")).unwrap();
    s.refused("está usando la carpeta de datos");
    fs::remove_file(proc.join("cwd")).unwrap();
    private(&proc.join("fd"));
    symlink(s.data("omabot.sqlite"), proc.join("fd/3")).unwrap();
    s.refused("está usando la carpeta de datos");
    fs::remove_dir_all(&proc).unwrap();
    private(&proc);
    s.refused("no se puede identificar el proceso 4242");
    // Terminado, pero sin recoger: no cuenta.
    put(&proc.join("comm"), "omabotd\n");
    put(&proc.join("stat"), "4242 (omabotd) Z 1");
    check_processes(&s.world, &File::open(&s.world.data).unwrap()).unwrap();

    for pid in ["7", "4242"] {
        fs::remove_dir_all(s.root().join("proc").join(pid)).unwrap();
    }
    s.refused("no se puede confirmar");
}

#[test]
fn only_the_marked_folder_can_be_moved() {
    let mut s = Sandbox::new();
    let original = s.world.data.clone();
    let home = s.home();

    // Una carpeta protegida o su contenedora, aunque tuvieran una marca válida.
    for base in [original.clone(), original.join("bots")] {
        s.world.protected = Ok(vec![base]);
        s.refused("carpeta compartida con otros programas");
    }
    s.world.protected = Err(());
    s.refused("no se pudieron comprobar las carpetas protegidas");
    s.world.protected = Ok(vec![home.clone()]);
    s.world.data = home.clone();
    s.refused("no hay marca");

    // Un enlace a la de verdad.
    s.world.data = home.join("enlace");
    symlink(&original, &s.world.data).unwrap();
    s.refused("pasa por un enlace");
    assert!(preview(&s.world).contains("pasa por un enlace"));

    s.world.data = original.clone();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o777)).unwrap();
    s.refused("otras cuentas pueden modificar");
    fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(original.join(ownership::MARKER_FILE)).unwrap();
    s.refused("no hay marca");
}

/// Mover la carpeta se llevaría lo montado, y vaciar la papelera lo borraría.
#[test]
fn a_mount_inside_stops_it() {
    let mut s = Sandbox::named("con espacio");
    let list = s.root().join("proc/self/mountinfo");
    let point = s.data("bots/disco");
    let escaped = point.to_str().unwrap().replace(' ', "\\040");
    put(
        &list,
        &format!("22 1 0:21 / / rw - ext4 x rw\n9 22 8:1 / {escaped} rw - ext4 y rw\n"),
    );
    s.refused("hay algo montado en");
    fs::remove_file(&list).unwrap();
    s.refused("no se pudo leer");
}

/// Montajes de verdad, en un espacio de nombres propio de la prueba.
#[test]
fn a_trash_on_another_disk_is_not_used() {
    const INSIDE: &str = "OMABOT_TEST_PURGE_MOUNTS";
    if std::env::var_os(INSIDE).is_some() {
        return other_disk_inside_namespace();
    }
    let unshare = || {
        let mut c = Command::new("unshare");
        c.args(["--user", "--map-root-user", "--mount", "--"]);
        c
    };
    if !unshare()
        .arg("true")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("OMITIDA la prueba con otro disco: este sistema no deja crear el espacio");
        return;
    }
    let out = unshare()
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "purge::tests::a_trash_on_another_disk_is_not_used",
        ])
        .args(["--nocapture", "--test-threads=1"])
        .env(INSIDE, "1")
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(shown.contains("otro disco probado"), "{shown}");
}

fn other_disk_inside_namespace() {
    // La papelera entera, o solo donde van los ficheros.
    for at in ["", "files"] {
        let mut s = Sandbox::new();
        let target = s.trash().join(at);
        private(&target);
        let path = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
        // SAFETY: cadenas vivas durante la llamada; las opciones pueden ser nulas.
        let done = unsafe {
            libc::mount(
                c"tmpfs".as_ptr(),
                path.as_ptr(),
                c"tmpfs".as_ptr(),
                0,
                c"mode=700".as_ptr().cast(),
            )
        };
        assert_eq!(done, 0, "{}", io::Error::last_os_error());
        assert!(preview(&s.world).contains("otro disco"));
        s.refused("está en otro disco o volumen que los datos");
        // SAFETY: la misma cadena. Desmonta para que se pueda quitar la carpeta temporal.
        unsafe { libc::umount2(path.as_ptr(), libc::MNT_DETACH) };
    }
    println!("otro disco probado");
}

/// Solo bajo la cuenta ficticia. La limpieza de TempDir usa rmdir sobre el subvolumen vacío.
fn btrfs_subvolume(s: &Sandbox, path: &Path, source: Option<&Path>) {
    assert!(
        Path::new("/sys/fs/btrfs/features/rmdir_subvol").is_file(),
        "se necesita soporte para retirar subvolúmenes vacíos con rmdir"
    );
    let parent = path.parent().unwrap();
    assert!(parent.canonicalize().unwrap().starts_with(s.home()));
    assert!(!path.try_exists().unwrap());
    let mut command = Command::new("btrfs");
    command.arg("subvolume");
    if let Some(source) = source {
        assert!(source.canonicalize().unwrap().starts_with(s.home()));
        command.arg("snapshot").arg(source);
    } else {
        command.arg("create");
    }
    let out = command.arg(path).output().unwrap();
    assert!(out.status.success(), "se necesita TMPDIR en Btrfs: {out:?}");
    let child = File::open(path).unwrap();
    let parent = File::open(parent).unwrap();
    // Debe ser el mismo montaje. Otro montaje ya lo cubre a_trash_on_another_disk_is_not_used.
    assert_eq!(volume(&child).unwrap().2, volume(&parent).unwrap().2);
    assert_ne!(
        child.metadata().unwrap().dev(),
        parent.metadata().unwrap().dev()
    );
    assert_eq!(child.metadata().unwrap().uid(), me());
    // La privacidad del padre del perfil no debe depender de la umask de la cuenta.
    child
        .set_permissions(fs::Permissions::from_mode(0o700))
        .unwrap();
}

#[test]
#[ignore = "necesita TMPDIR en Btrfs y btrfs-progs"]
fn btrfs_rejects_trash_in_another_subvolume_before_confirmation() {
    // Comprueba también el caso de que solo una parte de la papelera cambie de subvolumen.
    for at in ["", "Trash", "Trash/files", "Trash/info"] {
        let mut s = Sandbox::new();
        let share = s.home().join("otro destino");
        let target = share.join(at);
        private(target.parent().unwrap());
        btrfs_subvolume(&s, &target, None);
        s.world.trash = Some(share.join("Trash"));
        put(&s.trash().join("files/conservar"), "fichero ajeno");
        put(&s.trash().join("info/conservar.trashinfo"), "apunte ajeno");

        let before = snapshot(&s.home());
        let plan = preview(&s.world);
        assert!(plan.contains("otro disco o volumen"), "{at}: {plan}");
        assert_eq!(snapshot(&s.home()), before);
        let mut console = Script::new(CONFIRM);
        let err = s.run(&mut console).unwrap_err();
        assert_eq!(err, plan);
        assert!(console.said.is_empty(), "se pidió confirmación para {at}");
        assert_eq!(snapshot(&s.home()), before);
        assert_eq!(s.service.removed, 0);
        s.temp.close().unwrap();
    }
}

#[test]
#[ignore = "necesita TMPDIR en Btrfs y btrfs-progs"]
fn btrfs_rejects_a_snapshot_swapped_in_during_confirmation() {
    let mut s = Sandbox::new();
    let active = s.home().join("volumen");
    let other = s.home().join("instantánea");
    let saved = s.home().join("original");
    btrfs_subvolume(&s, &active, None);
    s.world.data = active.join("omabot");
    s.world.trash = Some(active.join("Trash"));
    assert!(ownership::create_for_new_directory(&s.world.data).unwrap());
    put(&s.data("omabot.sqlite"), "base original");
    btrfs_subvolume(&s, &other, Some(&active));
    let copied = other.join("omabot");
    put(&copied.join("omabot.sqlite"), "base de la instantánea");

    // Ambas carpetas se acreditarían por separado. La segunda conserva la marca y el inodo.
    let original = fs::metadata(&s.world.data).unwrap();
    let replacement = fs::metadata(&copied).unwrap();
    assert_eq!(original.ino(), replacement.ino());
    assert_ne!(original.dev(), replacement.dev());
    assert_eq!(
        fs::read(s.data(ownership::MARKER_FILE)).unwrap(),
        fs::read(copied.join(ownership::MARKER_FILE)).unwrap()
    );
    assert!(matches!(ownership::read(&copied), Ok(ReadResult::Valid(_))));

    let before = snapshot(&active);
    let alternative = snapshot(&other);
    let mut console = Script::new(CONFIRM);
    console.meanwhile = Some(Box::new({
        let active = active.clone();
        let saved = saved.clone();
        move || {
            fs::rename(&active, &saved).unwrap();
            fs::rename(&other, &active).unwrap();
        }
    }));
    let err = s.run(&mut console).unwrap_err();
    assert!(err.contains("ha cambiado"), "{err}");
    assert_eq!(snapshot(&saved), before);
    assert_eq!(snapshot(&active), alternative);
    assert_eq!(s.service.removed, 0);
    s.temp.close().unwrap();
}
