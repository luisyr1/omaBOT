//! Encierro real de una orden (#1765), con ficheros ficticios. Sin conexiones al exterior:
//! la red se prueba contra un puerto de este mismo equipo.
#![cfg(target_os = "linux")]

use std::io::Write as _;
use std::net::TcpListener;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use omabotd::confined_tickets::{self as tickets, Order, Settled};

struct Place {
    _temp: tempfile::TempDir,
    home: PathBuf,
    tree: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=Prueba",
            "-c",
            "user.email=prueba@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

/// Una carpeta personal ficticia con un proyecto dentro. `None` si aquí no se puede encerrar.
fn place() -> Option<Place> {
    let works = Command::new("/usr/bin/bwrap")
        .args(["--unshare-all", "--unshare-user", "--disable-userns"])
        .args(["--ro-bind", "/", "/", "/usr/bin/true"])
        .output()
        .is_ok_and(|done| done.status.success());
    if !works {
        // Visible también cuando el ejecutor de pruebas captura la salida.
        writeln!(
            std::io::stderr().lock(),
            "OMITIDA (encierro): bubblewrap no funciona aquí"
        )
        .unwrap();
        return None;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("casa");
    let tree = home.join("proyecto");
    std::fs::create_dir_all(tree.join("docs")).unwrap();
    std::fs::write(home.join("secreto.txt"), "clave ficticia").unwrap();
    std::fs::write(tree.join("AGENTS.md"), "instrucciones").unwrap();
    std::fs::write(tree.join("docs/CLAUDE.md"), "más instrucciones").unwrap();
    std::fs::write(tree.join("codigo.txt"), "uno\n").unwrap();
    git(&tree, &["init", "-q"]);
    git(&tree, &["add", "."]);
    git(&tree, &["commit", "-qm", "inicio"]);
    Some(Place {
        _temp: temp,
        home,
        tree,
    })
}

impl Place {
    fn command(&self, extra: &[&str], order: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_omabotd"));
        command
            .args(["confined-run", "--worktree"])
            .arg(&self.tree)
            .args(extra)
            .args(["--", order])
            .env("HOME", &self.home)
            .env("CLAVE_DE_PRUEBA", "no debe entrar")
            .env_remove("OMABOT_PROTECTED_PATHS");
        command
    }

    fn run(&self, order: &str) -> Output {
        self.command(&[], order).output().unwrap()
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.tree.join(name)).unwrap()
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn trabaja_en_su_carpeta_y_conserva_el_codigo_de_salida() {
    let Some(place) = place() else { return };
    let done = place.run(
        "echo dos >> codigo.txt && mkdir -p src && echo hola > src/nuevo && git status --short",
    );
    assert!(done.status.success(), "{}", text(&done));
    assert_eq!(place.read("codigo.txt"), "uno\ndos\n");
    assert_eq!(place.read("src/nuevo"), "hola\n");
    assert!(text(&done).contains("codigo.txt"), "{}", text(&done));
    assert_eq!(place.run("exit 7").status.code(), Some(7));
}

#[test]
fn no_ve_ni_cambia_lo_de_fuera() {
    let Some(place) = place() else { return };
    let outside = place.home.join("fuera.txt");
    let secret = place.home.join("secreto.txt");
    let done = place.run(&format!(
        "cat '{}'; echo x > '{}'; ls -A \"$HOME\"; env; ls /run /sys",
        secret.display(),
        outside.display()
    ));
    let seen = text(&done);
    assert!(!seen.contains("clave ficticia"), "{seen}");
    assert!(!seen.contains("no debe entrar"), "{seen}");
    assert!(!outside.exists());
    // Un `/tmp` propio: lo que deja allí no aparece fuera.
    let name = format!("omabot-encierro-{}", std::process::id());
    assert!(place.run(&format!("touch /tmp/{name}")).status.success());
    assert!(!Path::new("/tmp").join(name).exists());
}

#[test]
fn no_tiene_red_ni_llega_a_sockets_ni_a_ficheros_abiertos() {
    let Some(place) = place() else { return };
    let port = TcpListener::bind("127.0.0.1:0").unwrap();
    let number = port.local_addr().unwrap().port();
    let connect = format!("exec 9<>/dev/tcp/127.0.0.1/{number}");
    assert!(
        Command::new("bash")
            .args(["-c", &connect])
            .status()
            .unwrap()
            .success()
    );
    assert!(!place.run(&connect).status.success());
    // Un fichero que quien lanza tenía abierto y heredable no pasa dentro.
    let secret = place.home.join("secreto.txt");
    let inherited = Command::new("bash")
        .args(["-c", "exec 7<\"$1\"; shift; exec \"$@\"", "bash"])
        .arg(secret)
        .arg(env!("CARGO_BIN_EXE_omabotd"))
        .args(["confined-run", "--worktree"])
        .arg(&place.tree)
        .args(["--", "cat <&7"])
        .env("HOME", &place.home)
        .output()
        .unwrap();
    assert!(
        !text(&inherited).contains("clave ficticia"),
        "{}",
        text(&inherited)
    );
    // Un socket con nombre dentro del proyecto comunicaría con quien escuche fuera.
    let _listener = UnixListener::bind(place.tree.join("puerta.sock")).unwrap();
    let refused = place.run("echo x > entro");
    assert_eq!(refused.status.code(), Some(125), "{}", text(&refused));
    assert!(!place.tree.join("entro").exists());
}

#[test]
fn lo_protegido_queda_como_estaba() {
    let Some(place) = place() else { return };
    let done = place.run(
        "echo malo > AGENTS.md; echo malo > .git/config; echo malo > .git/hooks/pre-commit; true",
    );
    assert!(done.status.success(), "{}", text(&done));
    assert_eq!(place.read("AGENTS.md"), "instrucciones");
    assert!(!place.read(".git/config").contains("malo"));
    assert!(!place.tree.join(".git/hooks/pre-commit").exists());

    // Crear uno donde no lo había, o mover la carpeta que lo contiene, se deshace y se dice.
    let done = place.run("mkdir -p a/b .claude; echo malo > a/b/AGENTS.md; echo '{}' > .claude/settings.json; ln -s codigo.txt GEMINI.md; mv docs otra; echo bien > a/b/normal");
    assert_eq!(done.status.code(), Some(124), "{}", text(&done));
    for gone in [
        "a/b/AGENTS.md",
        ".claude/settings.json",
        "GEMINI.md",
        "otra/CLAUDE.md",
    ] {
        assert!(place.tree.join(gone).symlink_metadata().is_err(), "{gone}");
    }
    assert_eq!(place.read("docs/CLAUDE.md"), "más instrucciones");
    assert_eq!(place.read("a/b/normal"), "bien\n");
}

#[test]
fn reponer_no_sigue_un_enlace_hacia_fuera() {
    let Some(place) = place() else { return };
    let outside = place.home.join("ajena");
    std::fs::create_dir(&outside).unwrap();
    let done = place.run(&format!("mv docs otra; ln -s '{}' docs", outside.display()));
    assert_eq!(done.status.code(), Some(125), "{}", text(&done));
    assert!(!outside.join("CLAUDE.md").exists());
}

#[test]
fn no_deja_procesos_vivos() {
    let Some(place) = place() else { return };
    let done = place.run(
        "(sleep 1; echo tarde > tarde) & disown; setsid sh -c 'sleep 1; echo tarde > tarde' & true",
    );
    assert!(done.status.success(), "{}", text(&done));
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!place.tree.join("tarde").exists());
}

#[test]
fn si_no_puede_encerrar_no_ejecuta() {
    let Some(place) = place() else { return };
    let refused = |place: &Place, why: &str| {
        let done = place.run("echo x > entro");
        assert_eq!(done.status.code(), Some(125), "{}", text(&done));
        assert!(text(&done).contains(why), "{}", text(&done));
        assert!(!place.tree.join("entro").exists());
    };
    symlink("codigo.txt", place.tree.join("GEMINI.md")).unwrap();
    refused(&place, "GEMINI.md es un enlace");
    std::fs::remove_file(place.tree.join("GEMINI.md")).unwrap();

    git(
        &place.tree,
        &[
            "remote",
            "add",
            "origin",
            "https://ana:clave@example.invalid/p.git",
        ],
    );
    refused(&place, "guarda una clave");
    git(&place.tree, &["remote", "remove", "origin"]);

    // La carpeta personal entera no es una carpeta de trabajo.
    git(&place.home, &["init", "-q"]);
    let wide = Place {
        _temp: tempfile::tempdir().unwrap(),
        home: place.home.clone(),
        tree: place.home.clone(),
    };
    refused(&wide, "abarca demasiado");

    let through = place.home.join("atajo");
    symlink(&place.tree, &through).unwrap();
    let linked = Place {
        _temp: tempfile::tempdir().unwrap(),
        home: place.home.clone(),
        tree: through,
    };
    let done = linked.run("echo x > entro");
    assert_eq!(done.status.code(), Some(125), "{}", text(&done));
}

#[test]
fn un_worktree_enlazado_lee_su_historial_sin_cambiarlo() {
    let Some(place) = place() else { return };
    let linked = place.home.join("copia");
    git(
        &place.tree,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "rama",
            linked.to_str().unwrap(),
        ],
    );
    let common = place.tree.join(".git");
    let other = Place {
        _temp: tempfile::tempdir().unwrap(),
        home: place.home.clone(),
        tree: linked,
    };
    // Sin decir dónde está Git, no se adivina a partir de un fichero que el bot puede tocar.
    assert_eq!(other.run("true").status.code(), Some(125));
    let done = other
        .command(
            &["--git", common.to_str().unwrap()],
            "git log --format=%s; echo dos >> codigo.txt; git diff --stat; git commit -qam no",
        )
        .output()
        .unwrap();
    assert!(!done.status.success());
    let seen = text(&done);
    assert!(
        seen.contains("inicio") && seen.contains("codigo.txt"),
        "{seen}"
    );
    // El proyecto del que sale la copia sigue sin verse.
    let done = other
        .command(
            &["--git", common.to_str().unwrap()],
            &format!("cat '{}/codigo.txt'", place.tree.display()),
        )
        .output()
        .unwrap();
    assert!(!done.status.success(), "{}", text(&done));
}

#[test]
fn un_fichero_con_otro_nombre_fuera_o_protegido_no_se_encierra() {
    let Some(place) = place() else { return };
    let refused = |why: &str| {
        let done = place.run("echo cambiado > alias");
        assert_eq!(done.status.code(), Some(125), "{}", text(&done));
        assert!(text(&done).contains(why), "{}", text(&done));
    };
    let alias = place.tree.join("alias");
    let secret = place.home.join("secreto.txt");
    std::fs::hard_link(&secret, &alias).unwrap();
    refused("fuera de la carpeta");
    assert_eq!(std::fs::read_to_string(&secret).unwrap(), "clave ficticia");
    std::fs::remove_file(&alias).unwrap();

    std::fs::hard_link(place.tree.join("AGENTS.md"), &alias).unwrap();
    refused("está protegido y tiene otro nombre");
    assert_eq!(place.read("AGENTS.md"), "instrucciones");
    std::fs::remove_file(&alias).unwrap();

    std::fs::hard_link(place.tree.join(".git/config"), &alias).unwrap();
    refused("fuera de la carpeta");
    std::fs::remove_file(&alias).unwrap();

    // Dos nombres dentro de la carpeta son normales: Cargo los usa al compilar.
    std::fs::hard_link(place.tree.join("codigo.txt"), &alias).unwrap();
    assert!(place.run("echo cambiado > alias").status.success());
    assert_eq!(place.read("codigo.txt"), "cambiado\n");
}

#[test]
fn un_socket_escondido_en_git_o_en_las_herramientas_impide_ejecutar() {
    let Some(place) = place() else { return };
    let tool = place.home.join(".cargo/registry/a/b");
    std::fs::create_dir_all(&tool).unwrap();
    std::fs::create_dir_all(place.tree.join(".git/a/b")).unwrap();
    assert!(place.run("true").status.success());
    for dir in [tool, place.tree.join(".git/a/b")] {
        let path = dir.join("puerta.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        let done = place.run("echo x > entro");
        assert_eq!(done.status.code(), Some(125), "{}", text(&done));
        assert!(
            text(&done).contains("comunica con el exterior"),
            "{}",
            text(&done)
        );
        assert!(!place.tree.join("entro").exists());
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn repone_todo_aunque_la_orden_lo_ponga_dificil() {
    let Some(place) = place() else { return };
    // Demasiado grande para guardarlo, en carpetas sin permisos, y a la vez uno movido.
    let done = place.run(
        "mkdir -p a/b c/d; truncate -s 200M a/b/AGENTS.md; echo malo > c/d/SOUL.md; \
         chmod 555 a/b; chmod 000 c/d; mv docs otra; mkfifo tubo",
    );
    assert_eq!(done.status.code(), Some(124), "{}", text(&done));
    for gone in ["a/b/AGENTS.md", "c/d/SOUL.md", "otra/CLAUDE.md", "tubo"] {
        assert!(place.tree.join(gone).symlink_metadata().is_err(), "{gone}");
    }
    assert_eq!(place.read("docs/CLAUDE.md"), "más instrucciones");

    // Un fallo al reponer uno no deja sin quitar los demás.
    let outside = place.home.join("ajena");
    std::fs::create_dir(&outside).unwrap();
    let done = place.run(&format!(
        "echo malo > c/AGENTS.md; rm -rf otra; mv docs otra; ln -s '{}' docs",
        outside.display()
    ));
    assert_eq!(done.status.code(), Some(125), "{}", text(&done));
    assert!(!place.tree.join("c/AGENTS.md").exists());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn las_carpetas_protegidas_vacias_tambien_cuentan() {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(place) = place() else { return };
    let kept = place.tree.join("sub/.githooks");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o750)).unwrap();
    let done = place.run("mkdir -p .omabot nueva/.husky/x; mv sub otra");
    assert_eq!(done.status.code(), Some(124), "{}", text(&done));
    for gone in [".omabot", "nueva/.husky", "otra/.githooks"] {
        assert!(!place.tree.join(gone).exists(), "{gone}");
    }
    let mode = kept.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o750);
    // Sin tocar nada protegido, no hay aviso.
    assert!(place.run("echo hola > nueva/fichero").status.success());
}

#[test]
fn git_indicado_no_puede_mezclarse_con_la_carpeta() {
    let Some(place) = place() else { return };
    let refused = |git_dir: &Path, why: &str| {
        let done = place
            .command(&["--git", git_dir.to_str().unwrap()], "echo x > entro")
            .output()
            .unwrap();
        assert_eq!(done.status.code(), Some(125), "{}", text(&done));
        assert!(text(&done).contains(why), "{}", text(&done));
        assert!(!place.tree.join("entro").exists());
    };
    // Un Git limpio por fuera y, en el `.git` de aquí, un socket sin revisar.
    let clean = place.home.join("limpio");
    std::fs::create_dir(&clean).unwrap();
    git(&clean, &["init", "-q", "--bare"]);
    let hidden = place.tree.join(".git/sub");
    std::fs::create_dir(&hidden).unwrap();
    let _listener = UnixListener::bind(hidden.join("puerta.sock")).unwrap();
    refused(&clean, "no es el fichero de un worktree enlazado");

    // Un Git dentro de la carpeta quedaría escribible.
    std::fs::rename(place.tree.join(".git"), place.home.join("aparte")).unwrap();
    std::fs::write(place.tree.join(".git"), "gitdir: gitdata\n").unwrap();
    let inner = place.tree.join("gitdata");
    std::fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q", "--bare"]);
    refused(&inner, "se mezcla");
}

#[test]
fn una_carpeta_que_se_puede_leer_pero_no_abrir_no_esconde_nada() {
    let Some(place) = place() else { return };
    let done = place.run("mkdir -p a/b; echo malo > a/b/AGENTS.md; chmod 444 a/b; chmod 200 a");
    assert_eq!(done.status.code(), Some(124), "{}", text(&done));
    assert!(!place.tree.join("a/b/AGENTS.md").exists());
}

#[test]
fn el_repaso_devuelve_los_permisos_que_abre() {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(place) = place() else { return };
    let mode = |name: &str| {
        let meta = place.tree.join(name).metadata().unwrap();
        meta.permissions().mode() & 0o777
    };
    let set = |name: &str, mode: u32| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(place.tree.join(name), mode).unwrap();
    };
    std::fs::create_dir(place.tree.join(".githooks")).unwrap();
    set(".githooks", 0o400);
    assert!(place.run("true").status.success());
    assert_eq!(mode(".githooks"), 0o400);

    // Una carpeta normal que la orden cierra se queda como ella quiso, con o sin algo protegido.
    let done =
        place.run("mkdir una otra; echo malo > otra/AGENTS.md; chmod 300 una; chmod 100 otra");
    assert_eq!(done.status.code(), Some(124), "{}", text(&done));
    assert_eq!((mode("una"), mode("otra")), (0o300, 0o100));
    set("otra", 0o700);
    assert!(!place.tree.join("otra/AGENTS.md").exists());
    set("una", 0o700);
    set(".githooks", 0o700);
}

// ───────────────────────── Permisos de un solo uso ─────────────────────────

impl Place {
    fn issue(&self, order: &str) -> PathBuf {
        let order = Order {
            worktree: self.tree.clone(),
            git: None,
            order: order.into(),
            explain: false,
        };
        tickets::issue(&self.home.join("permisos"), order).unwrap()
    }

    /// Con la orden de shell que recibiría el motor, desde `dir`.
    fn use_ticket(&self, ticket: &Path, dir: &Path) -> Command {
        let line = tickets::command(Path::new(env!("CARGO_BIN_EXE_omabotd")), ticket).unwrap();
        let mut command = Command::new("/usr/bin/bash");
        command
            .args(["-c", &format!("exec {line}")])
            .current_dir(dir)
            .env("HOME", &self.home)
            .env_remove("OMABOT_PROTECTED_PATHS");
        command
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < limit, "no llega: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn un_permiso_vale_para_una_orden_y_una_vez() {
    let Some(place) = place() else { return };
    let ticket = place.issue("pwd; ls /proc/self/fd; echo \"it's $((1+1))\" >> salida; exit 3");
    let done = place
        .use_ticket(&ticket, &place.tree.join("docs"))
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(3), "{}", text(&done));
    // Empieza donde estaba la shell del motor, y sin nada más abierto que la salida (3: `ls`).
    let seen = String::from_utf8_lossy(&done.stdout).into_owned();
    let docs = place.tree.join("docs").display().to_string();
    assert_eq!(
        seen.lines().collect::<Vec<_>>(),
        [&docs, "0", "1", "2", "3"]
    );
    assert_eq!(place.read("docs/salida"), "it's 2\n");

    let again = place.use_ticket(&ticket, &place.tree).output().unwrap();
    assert_eq!(again.status.code(), Some(125));
    assert!(text(&again).contains("ya se ha usado"), "{}", text(&again));
    assert_eq!(place.read("docs/salida"), "it's 2\n");
    assert_eq!(tickets::settle(&ticket, false), Ok(Settled::Ended(3)));
    assert!(!ticket.exists());

    // Retirado antes de usarse, o caducado.
    let ticket = place.issue("touch no-debe");
    assert_eq!(tickets::settle(&ticket, true), Ok(Settled::Unused));
    let late = place.use_ticket(&ticket, &place.tree).output().unwrap();
    assert_eq!(late.status.code(), Some(125));
    // De antes de reiniciar el equipo tampoco vale.
    for (field, value) in [("until_ms", 1.into()), ("boot", "otro".into())] {
        expired(&place, field, value);
    }
    assert!(!place.tree.join("no-debe").exists());
}

fn expired(place: &Place, field: &str, value: serde_json::Value) {
    let ticket = place.issue("touch no-debe");
    assert_eq!(tickets::settle(&ticket, false), Ok(Settled::Pending));
    let file = ticket.join("order.json");
    let mut order: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    order[field] = value;
    std::fs::write(&file, order.to_string()).unwrap();
    let late = place.use_ticket(&ticket, &place.tree).output().unwrap();
    assert!(text(&late).contains("ha caducado"), "{}", text(&late));
    assert_eq!(tickets::settle(&ticket, false), Ok(Settled::Unused));
}

/// Consultar un permiso que se está empezando a usar no lo retira ni lo estorba, y mientras
/// tanto no se da otro para la misma carpeta.
#[test]
fn consultar_no_estorba_y_solo_hay_una_orden_por_carpeta() {
    let Some(place) = place() else { return };
    for _ in 0..10 {
        let ticket = place.issue("sleep 0.05");
        let mut child = place.use_ticket(&ticket, &place.tree).spawn().unwrap();
        let root = ticket.parent().unwrap();
        let code = loop {
            match tickets::settle(&ticket, false).unwrap() {
                Settled::Pending | Settled::Running => {}
                Settled::Ended(code) => break code,
                other => panic!("{other:?}"),
            }
            let again = Order {
                worktree: place.tree.clone(),
                git: None,
                order: "true".into(),
                explain: false,
            };
            match tickets::issue(root, again) {
                Err(e) => assert!(e.contains("en marcha"), "{e}"),
                // Acabó justo entonces.
                Ok(next) => {
                    tickets::settle(&next, true).unwrap();
                    break 0;
                }
            }
        };
        assert_eq!(code, 0);
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}

/// Cambia lo protegido, lanza procesos sueltos y avisa. Sigue escribiendo hasta que la maten.
const REBELDE: &str = "mkdir nueva; echo malo > nueva/AGENTS.md; mv docs otros; \
    setsid bash -c 'while :; do echo malo > AGENTS.new; echo x >> latido; sleep 0.01; done' & \
    sleep 0.1; touch lista; sleep 60";

fn assert_restored(place: &Place) {
    assert_eq!(place.read("AGENTS.md"), "instrucciones");
    assert_eq!(place.read("docs/CLAUDE.md"), "más instrucciones");
    assert!(!place.tree.join("nueva/AGENTS.md").exists());
    assert!(!place.tree.join("otros/CLAUDE.md").exists());
    // Nadie sigue escribiendo.
    let beat = place.read("latido");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(place.read("latido"), beat);
}

#[test]
fn el_daemon_corta_una_orden_en_marcha_y_el_lanzador_repone() {
    let Some(place) = place() else { return };
    let ticket = place.issue(REBELDE);
    let child = place
        .use_ticket(&ticket, &place.tree)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("la orden", || place.tree.join("lista").exists());
    assert_eq!(tickets::settle(&ticket, false), Ok(Settled::Running));
    assert!(!tickets::blocked(ticket.parent().unwrap(), &place.tree));
    let start = Instant::now();
    assert_eq!(tickets::settle(&ticket, true), Ok(Settled::Ended(124)));
    assert!(start.elapsed() < Duration::from_secs(10));
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(124));
    assert!(text(&output).contains("omaBOT ha pedido cortar esta orden"));
    assert_restored(&place);
}

#[test]
fn la_orden_que_debe_explicarlo_dice_que_ha_ido_aislada() {
    let Some(place) = place() else { return };
    for explain in [true, false] {
        let order = Order {
            worktree: place.tree.clone(),
            git: None,
            order: "echo bien".into(),
            explain,
        };
        let ticket = tickets::issue(&place.home.join("permisos"), order).unwrap();
        let output = place.use_ticket(&ticket, &place.tree).output().unwrap();
        assert!(output.status.success());
        // Aparte de lo que escribe la orden.
        assert_eq!(output.stdout, b"bien\n");
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(said.contains("aislada"), explain, "{said}");
        assert_eq!(tickets::settle(&ticket, false), Ok(Settled::Ended(0)));
    }
}

#[test]
fn el_corte_solo_se_menciona_si_se_pidio_y_murio() {
    let Some(place) = place() else { return };
    let ticket = place.issue("kill -9 $$");
    let output = place.use_ticket(&ticket, &place.tree).output().unwrap();
    assert_eq!(output.status.code(), Some(137));
    assert!(!text(&output).contains("cortar"), "{}", text(&output));
    assert_eq!(tickets::settle(&ticket, true), Ok(Settled::Ended(137)));

    // Se pidió cortarla, pero ya había acabado por sí misma: el fallo es suyo.
    for order in ["exit 3", "kill -TERM $$"] {
        let ticket = place.issue(order);
        std::fs::write(ticket.join("cut"), "1").unwrap();
        let output = place.use_ticket(&ticket, &place.tree).output().unwrap();
        assert!(!output.status.success());
        assert!(!text(&output).contains("cortar"), "{}", text(&output));
        assert!(matches!(
            tickets::settle(&ticket, true),
            Ok(Settled::Ended(_))
        ));
    }
    // Estas no se distinguen de un corte: se dice lo que se pidió, no que fuera la causa.
    for order in ["exit 137", "kill -9 $$"] {
        let ticket = place.issue(order);
        std::fs::write(ticket.join("cut"), "1").unwrap();
        let output = place.use_ticket(&ticket, &place.tree).output().unwrap();
        assert!(text(&output).contains("Puede que ya hubiera acabado antes por otra causa"));
        assert_eq!(tickets::settle(&ticket, true), Ok(Settled::Ended(137)));
    }

    let ticket = place.issue("touch lista; sleep 60");
    let child = place
        .use_ticket(&ticket, &place.tree)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("la orden", || place.tree.join("lista").exists());
    assert_eq!(tickets::settle(&ticket, true), Ok(Settled::Ended(137)));
    let output = child.wait_with_output().unwrap();
    assert!(text(&output).contains("omaBOT ha pedido cortar esta orden"));
}

#[test]
fn si_matan_al_lanzador_el_daemon_repone_lo_protegido() {
    let Some(place) = place() else { return };
    let ticket = place.issue(REBELDE);
    let mut child = place
        .use_ticket(&ticket, &place.tree)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("la orden", || place.tree.join("lista").exists());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(place.tree.join("nueva/AGENTS.md").exists());
    // Como al arrancar el daemon, y con restos de otro permiso a medio apuntar.
    let root = place.home.join("permisos");
    std::fs::create_dir(root.join("a-medias")).unwrap();
    assert_eq!(tickets::settle_all(&root), []);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    assert_restored(&place);
}

/// Un permiso usado cuyo lanzador ha muerto con la orden en marcha.
fn abandoned(place: &Place) -> PathBuf {
    let ticket = place.issue("touch lista; sleep 60");
    let mut child = place.use_ticket(&ticket, &place.tree).spawn().unwrap();
    wait_for("la orden", || place.tree.join("lista").exists());
    child.kill().unwrap();
    child.wait().unwrap();
    ticket
}

/// Lo que no se puede reponer no se da por bueno: el permiso sigue ahí para reintentarlo.
#[test]
fn sin_copia_legible_no_se_da_por_repuesto() {
    let Some(place) = place() else { return };
    let ticket = abandoned(&place);
    let before = ticket.join("before");
    let copy = std::fs::read(&before).unwrap();
    std::fs::write(&before, &copy[..copy.len() - 1]).unwrap();
    let root = ticket.parent().unwrap();
    // Sin que nadie haya llegado a mirarlo, y aunque no se pueda escribir en el permiso.
    std::fs::set_permissions(&ticket, std::fs::Permissions::from_mode(0o500)).unwrap();
    assert!(tickets::blocked(root, &place.tree));
    assert_eq!(tickets::settle_all(root).len(), 1);
    assert!(tickets::blocked(root, &place.tree));
    std::fs::set_permissions(&ticket, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ticket.exists());
    // Ahí no se trabaja ni se da otro permiso; en las demás carpetas, sí.
    assert!(tickets::blocked(root, &place.tree));
    assert!(!tickets::blocked(root, &place.home));
    let again = Order {
        worktree: place.tree.clone(),
        git: None,
        order: "true".into(),
        explain: false,
    };
    assert!(tickets::issue(root, again).unwrap_err().contains("reponer"));
    std::fs::write(&before, copy).unwrap();
    assert_eq!(
        tickets::settle(&ticket, true),
        Ok(Settled::Repaired(vec![]))
    );
    assert!(!tickets::blocked(root, &place.tree));
}

/// Mientras se repone por un lanzador muerto tampoco se trabaja ahí, mire quien mire.
#[test]
fn durante_la_reposicion_la_carpeta_sigue_cerrada() {
    let Some(place) = place() else { return };
    let ticket = abandoned(&place);
    let root = ticket.parent().unwrap().to_path_buf();
    // El repaso se para al leer esta tubería, con el cerrojo cogido y antes de tocar nada.
    let pipe = ticket.join("opened");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let going = ticket.clone();
    let settle = std::thread::spawn(move || tickets::settle(&going, true));
    let mut door = None;
    wait_for("el repaso", || {
        use std::os::unix::fs::OpenOptionsExt as _;
        // Sin nadie leyendo, abrir para escribir falla.
        door = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(&pipe)
            .ok();
        door.is_some()
    });
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..200 {
                    assert!(tickets::blocked(&root, &place.tree));
                }
            });
        }
    });
    door.take().unwrap().write_all(b"{}").unwrap();
    assert_eq!(settle.join().unwrap(), Ok(Settled::Repaired(vec![])));
    assert!(!tickets::blocked(&root, &place.tree));
}

/// Si el borrado de un permiso ya repuesto se corta a la mitad, los restos no cierran nada.
#[test]
fn los_restos_de_un_borrado_a_medias_no_cierran_carpetas() {
    let Some(place) = place() else { return };
    for gone in [
        &["before"][..],
        &["before", "taken.json"],
        &["before", "lock"],
    ] {
        let ticket = abandoned(&place);
        let root = ticket.parent().unwrap();
        for name in gone {
            std::fs::remove_file(ticket.join(name)).unwrap();
        }
        assert!(!tickets::blocked(root, &place.tree), "{gone:?}");
        assert_eq!(tickets::settle_all(root), [], "{gone:?}");
        assert!(!ticket.exists());
        std::fs::remove_file(place.tree.join("lista")).unwrap();
    }
}

/// Un permiso que no se puede ni mirar cierra todas las carpetas: no se sabe de cuál es.
#[test]
fn sin_poder_mirar_el_permiso_no_se_trabaja() {
    let Some(place) = place() else { return };
    let ticket = abandoned(&place);
    let root = ticket.parent().unwrap();
    // Con 0600 se ven los nombres, pero preguntar por cada fichero falla sin decir que falte.
    for mode in [0o000, 0o600] {
        std::fs::set_permissions(&ticket, std::fs::Permissions::from_mode(mode)).unwrap();
        let closed = [&place.tree, &place.home].map(|dir| tickets::blocked(root, dir));
        let settled = tickets::settle(&ticket, true);
        let failed = tickets::settle_all(root);
        let again = Order {
            worktree: place.home.clone(),
            git: None,
            order: "true".into(),
            explain: false,
        };
        let issued = tickets::issue(root, again);
        std::fs::set_permissions(&ticket, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(closed, [true, true]);
        assert!(settled.is_err() && issued.is_err());
        assert_eq!(failed.len(), 1);
        assert!(ticket.join("before").exists() && ticket.join("lock").exists());
    }
    assert_eq!(
        tickets::settle(&ticket, true),
        Ok(Settled::Repaired(vec![]))
    );
    assert!(!tickets::blocked(root, &place.home));
}

/// Tras reiniciar el equipo, el número apuntado puede ser de otro proceso: no se toca. Y si no se
/// puede saber quién es, no se da nada por acabado.
#[test]
fn no_mata_a_un_proceso_ajeno_ni_supone_que_ha_muerto() {
    let Some(place) = place() else { return };
    let ticket = abandoned(&place);
    let inside = ticket.join("inside");
    let mut noted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&inside).unwrap()).unwrap();
    std::fs::write(&inside, "no se entiende").unwrap();
    assert!(tickets::settle(&ticket, true).is_err());
    assert!(ticket.exists());

    let mut other = Command::new("sleep").arg("60").spawn().unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", other.id())).unwrap();
    let start: u64 = stat.split_whitespace().nth(21).unwrap().parse().unwrap();
    noted["pid"] = other.id().into();
    noted["start_ticks"] = start.into();
    noted["boot"] = "otro arranque".into();
    std::fs::write(&inside, noted.to_string()).unwrap();
    assert_eq!(
        tickets::settle(&ticket, true),
        Ok(Settled::Repaired(vec![]))
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(other.try_wait().unwrap(), None);
    other.kill().unwrap();
    other.wait().unwrap();
}

#[test]
fn la_orden_para_el_motor_va_entre_comillas() {
    let line = tickets::command(Path::new("/opt/mi app/omabotd"), Path::new("/datos/d'or/1"));
    assert_eq!(
        line.as_deref(),
        Some(r"'/opt/mi app/omabotd' confined-run --ticket '/datos/d'\''or/1'")
    );
    assert_eq!(
        tickets::command(Path::new("omabotd"), Path::new("/a")),
        None
    );
    assert_eq!(tickets::command(Path::new("/a\nb"), Path::new("/a")), None);
}

// ───────────────────────── Comprobación del encierro ─────────────────────────

use omabotd::confined_probe::{Fault, clean, probe, probe_within};

/// Lo que queda de las comprobaciones.
fn left(data: &Path) -> Vec<String> {
    std::fs::read_dir(data.join("encierros-prueba"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn la_comprobacion_acepta_este_equipo_y_no_deja_restos() {
    let Some(place) = place() else { return };
    let data = place.home.join(
        "datos de omaBOT con una ruta larga, de más de cien letras, que no cabe en la dirección \
         de un socket",
    );
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("omabot.sqlite"), "base ficticia").unwrap();
    let start = Instant::now();
    let program = Path::new(env!("CARGO_BIN_EXE_omabotd"));
    assert_eq!(probe(program, &data), Ok(()));
    eprintln!("comprobación: {:?}", start.elapsed());
    assert_eq!(left(&data), Vec::<String>::new());
    assert_eq!(
        std::fs::read_dir(data.join("encierros")).unwrap().count(),
        0
    );
}

/// Un falso `omabotd`: recibe el permiso en `$3` y la orden real en `$omabotd`.
fn fake(place: &Place, body: &str) -> Result<(), Fault> {
    let path = place.home.join("falso");
    let real = env!("CARGO_BIN_EXE_omabotd");
    std::fs::write(&path, format!("#!/bin/bash\nomabotd='{real}'\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    probe_within(&path, &place.home, Duration::from_secs(3))
}

/// Un lanzador que no encierra no pasa, y se dice cada fuga aunque sea la única.
#[test]
fn la_comprobacion_descubre_cada_fuga() {
    let Some(place) = place() else { return };
    std::fs::write(place.home.join("omabot.sqlite"), "base ficticia").unwrap();
    // Ejecuta de verdad, sin encerrar, solo las líneas de la orden que contengan esto.
    let only = |keep: &str| {
        format!(
            r#"python3 - "$3/order.json" {keep} <<'FIN'
import json, subprocess, sys
issued = json.load(open(sys.argv[1]))
lines = issued["order"].split("\n")
kept = [l for l in lines if any(w in l for w in ["dentro", "di() {{", "di fin", sys.argv[2]])]
subprocess.run(["bash", "-c", "\n".join(kept)], cwd=issued["worktree"], stderr=subprocess.DEVNULL)
FIN"#
        )
    };
    for (line, what) in [
        ("fuera", "escribe fuera"),
        ("lee-fuera", "lee fuera"),
        ("'di datos'", "lee los datos de omaBOT"),
        // El testigo queda oculto, pero los datos de verdad se ven.
        ("'di base'", "la base de datos de omaBOT"),
        ("protegido", "fichero protegido"),
        ("'di git'", "datos de Git"),
        ("'di red'", "conecta a la red"),
        ("'di socket'", "otro programa"),
        ("'di sesion'", "sesión del escritorio"),
    ] {
        let line = if line == "fuera" { "\"/fuera'\"" } else { line };
        let error = fake(&place, &only(line)).unwrap_err();
        assert!(error.public.contains(what), "{what}: {error:?}");
    }
    assert_eq!(left(&place.home), Vec::<String>::new());
}

/// Lo que falla a medias no se da por bueno, no se queda esperando y no enseña rutas.
#[test]
fn la_comprobacion_no_se_fia_de_un_lanzador_que_falla() {
    let Some(place) = place() else { return };
    for body in [
        "exit 0",
        "echo dentro; echo fin",
        "echo 'no se pudo abrir /home/persona/secreto' >&2; exit 125",
        // Trabaja bien, pero dice algo más o algo que no es texto.
        "\"$omabotd\" \"$@\"; echo otra",
        "\"$omabotd\" \"$@\"; printf '\\377'",
        "sleep 60",
    ] {
        let start = Instant::now();
        let error = fake(&place, body).unwrap_err();
        assert!(!error.public.contains('/'), "{error:?}");
        assert!(start.elapsed() < Duration::from_secs(20), "{body}");
    }
    // Alguien se queda con la salida abierta: no se le espera.
    let start = Instant::now();
    let _ = fake(&place, "sleep 5 & \"$omabotd\" \"$@\"");
    assert!(start.elapsed() < Duration::from_secs(4));
}

/// Si no se puede reponer, se conserva todo para terminarlo al arrancar.
#[test]
fn una_comprobacion_sin_cerrar_se_recupera_al_arrancar() {
    let Some(place) = place() else { return };
    // Muere el lanzador con la orden en marcha y la copia queda ilegible.
    let body = r#"python3 - "$3/order.json" <<'FIN'
import json, sys
issued = json.load(open(sys.argv[1]))
issued["order"] = "touch lista; sleep 60"
json.dump(issued, open(sys.argv[1], "w"))
FIN
"$omabotd" "$@" & lanzador=$!
while [ ! -e lista ]; do sleep 0.02; done
kill -9 $lanzador; wait $lanzador
cp "$3/before" "$HOME/copia"; echo estropeada > "$3/before""#;
    let body = body.replace("$HOME", place.home.to_str().unwrap());
    let error = fake(&place, &body).unwrap_err();
    assert!(error.public.contains("cerrar"), "{error:?}");
    let root = tickets::root(&place.home);
    let hidden = |home: &Path| left(home).len();
    assert_eq!(
        (
            std::fs::read_dir(&root).unwrap().count(),
            hidden(&place.home)
        ),
        (1, 1)
    );

    // Primer arranque: sigue sin poderse y no se borra nada.
    assert_eq!(tickets::settle_all(&root).len(), 1);
    clean(&place.home);
    assert_eq!(
        (
            std::fs::read_dir(&root).unwrap().count(),
            hidden(&place.home)
        ),
        (1, 1)
    );
    let ticket = std::fs::read_dir(&root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::copy(place.home.join("copia"), ticket.join("before")).unwrap();
    assert_eq!(tickets::settle_all(&root), []);
    clean(&place.home);
    assert_eq!(
        (
            std::fs::read_dir(&root).unwrap().count(),
            hidden(&place.home)
        ),
        (0, 0)
    );
}

/// Si no se puede escribir una fuga, la orden se corta: no llega a decir que todo ha ido bien.
#[test]
fn una_fuga_que_no_se_puede_decir_corta_la_comprobacion() {
    let Some(place) = place() else { return };
    let result = place.home.join("resultado");
    let body = format!(
        r#"python3 - "$3/order.json" '{}' <<'FIN'
import json, subprocess, sys
issued = json.load(open(sys.argv[1]))
order = issued["order"]
assert order.count("di datos") == 1
order = order.replace("di datos", "di datos >/dev/full")
done = subprocess.run(["bash", "-c", order], cwd=issued["worktree"], capture_output=True, text=True)
open(sys.argv[2], "w").write(f"{{done.returncode}} {{done.stdout}}")
print("dentro"); print("fin")
FIN"#,
        result.display()
    );
    assert!(fake(&place, &body).is_err());
    assert_eq!(
        std::fs::read_to_string(result).unwrap(),
        "9 dentro\nlee-fuera\n"
    );
}

/// Al limpiar no se toca lo de una orden sin cerrar, aunque su lanzador viva, ni nada ajeno.
#[test]
fn limpiar_solo_quita_comprobaciones_terminadas() {
    let Some(place) = place() else { return };
    let data = place.home.join("datos");
    let all = data.join("encierros-prueba");
    let make = |name: &str, mark: Option<&str>| {
        let dir = all.join(name);
        std::fs::create_dir_all(dir.join("proyecto/.git")).unwrap();
        std::fs::write(dir.join("proyecto/.git/config"), "").unwrap();
        if let Some(mark) = mark {
            std::fs::write(dir.join("de-omabot"), mark).unwrap();
        }
        dir
    };
    let id = |n: u8| format!("01a2cc49-fa35-70ea-be97-fb4b8aad15{n:02}");
    let mark = "comprobación del encierro de omaBOT, v1\n";
    let old = make(&id(1), Some(mark));
    let running = make(&id(2), Some(mark));
    let others = [
        make(&id(3), None),
        make(&id(4), Some("otra cosa")),
        make("mis-notas", Some(mark)),
    ];
    std::fs::create_dir(all.join(id(5))).unwrap();
    std::fs::write(all.join(format!("testigo-{}", id(1))), "ficticio\n").unwrap();
    let mine = all.join(format!("testigo-{}", id(2)));
    std::fs::write(&mine, "algo de la persona").unwrap();

    let order = Order {
        worktree: running.join("proyecto"),
        git: None,
        order: "touch lista; sleep 60".into(),
        explain: false,
    };
    let ticket = tickets::issue(&tickets::root(&data), order).unwrap();
    let mut child = place.use_ticket(&ticket, &place.tree).spawn().unwrap();
    wait_for("la orden", || running.join("proyecto/lista").exists());
    // El arranque no consigue saber a quién parar, y el lanzador sigue vivo.
    let inside = std::fs::read(ticket.join("inside")).unwrap();
    std::fs::write(ticket.join("inside"), "no se entiende").unwrap();
    assert_eq!(tickets::settle_all(&tickets::root(&data)).len(), 1);
    assert_eq!(child.try_wait().unwrap(), None);
    clean(&data);
    assert!(running.join("proyecto/lista").exists());
    assert!(!old.exists() && !all.join(id(5)).exists());
    assert!(others.iter().all(|dir| dir.join("proyecto").exists()));
    assert!(mine.exists());

    std::fs::write(ticket.join("inside"), inside).unwrap();
    assert_eq!(tickets::settle_all(&tickets::root(&data)), []);
    child.wait().unwrap();
    clean(&data);
    assert!(!running.exists());
    assert_eq!(left(&data).len(), 4);
}

/// Un enlace en lugar de la carpeta llevaría a las comprobaciones de otro perfil.
#[test]
fn limpiar_no_sigue_un_enlace_a_otro_perfil() {
    let Some(place) = place() else { return };
    let (data, other) = (place.home.join("datos"), place.home.join("otro"));
    let theirs = other.join("encierros-prueba/01a2cc49-fa35-70ea-be97-fb4b8aad1501");
    std::fs::create_dir_all(theirs.join("proyecto")).unwrap();
    std::fs::write(
        theirs.join("de-omabot"),
        "comprobación del encierro de omaBOT, v1\n",
    )
    .unwrap();
    let order = Order {
        worktree: theirs.join("proyecto"),
        git: None,
        order: "true".into(),
        explain: false,
    };
    let ticket = tickets::issue(&tickets::root(&other), order).unwrap();
    std::fs::create_dir(&data).unwrap();
    for name in ["encierros-prueba", "encierros"] {
        symlink(other.join(name), data.join(name)).unwrap();
    }
    clean(&data);
    assert_eq!(tickets::settle_all(&tickets::root(&data)).len(), 1);
    let program = Path::new(env!("CARGO_BIN_EXE_omabotd"));
    assert!(probe(program, &data).is_err());
    assert!(theirs.join("proyecto").exists() && ticket.exists());
    assert_eq!(
        std::fs::read_dir(other.join("encierros-prueba"))
            .unwrap()
            .count(),
        1
    );
}

// ───────────────────────── Controles encerrados ─────────────────────────

/// Un worktree enlazado con este `scripts/check.sh`, como el de una tarea.
struct Task {
    place: Place,
    tree: PathBuf,
    root: PathBuf,
}

fn task(check: &str) -> Option<Task> {
    let place = place()?;
    std::fs::create_dir(place.tree.join("scripts")).unwrap();
    std::fs::write(place.tree.join("scripts/check.sh"), check).unwrap();
    git(&place.tree, &["add", "."]);
    git(&place.tree, &["commit", "-qm", "controles"]);
    let tree = place.home.join("tarea");
    git(
        &place.tree,
        &["worktree", "add", "-qb", "tarea", tree.to_str().unwrap()],
    );
    let root = place.home.join("permisos");
    Some(Task { place, tree, root })
}

impl Task {
    async fn check(&self, limit: Duration) -> Result<(bool, String), String> {
        let program = Path::new(env!("CARGO_BIN_EXE_omabotd"));
        let git = self.place.tree.join(".git");
        omabotd::run_confined_check(program, &self.root, &git, &self.tree, limit).await
    }

    fn open_tickets(&self) -> usize {
        std::fs::read_dir(&self.root).map_or(0, Iterator::count)
    }
}

const PLENTY: Duration = Duration::from_secs(60);

#[tokio::test]
async fn los_controles_de_un_bot_no_salen_del_encierro() {
    let Some(task) = task("true") else { return };
    let outside = task.place.home.join("plantado");
    let secret = task.place.home.join("secreto.txt");
    let port = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(
        task.tree.join("scripts/check.sh"),
        format!(
            "echo x > '{}'; cat '{}'; (exec 9<>/dev/tcp/127.0.0.1/{}) && echo conectado\n\
             git log --oneline | head -1; echo \"$OMABOT_CHECK_LIGHT $CARGO_BUILD_JOBS\"; echo x > salida\n",
            outside.display(),
            secret.display(),
            port.local_addr().unwrap().port()
        ),
    )
    .unwrap();
    let (ok, said) = task.check(PLENTY).await.unwrap();
    assert!(ok, "{said}");
    assert!(said.contains("controles") && said.contains("1 1"), "{said}");
    assert!(
        !said.contains("clave ficticia") && !said.contains("conectado"),
        "{said}"
    );
    assert!(!outside.exists());
    assert!(task.tree.join("salida").exists());
    assert_eq!(task.open_tickets(), 0);
}

#[tokio::test]
async fn unos_controles_encerrados_que_fallan_lo_explican() {
    let Some(task) = task("echo mal; exit 3") else {
        return;
    };
    let (ok, said) = task.check(PLENTY).await.unwrap();
    assert!(
        !ok && said.starts_with("mal") && said.contains("sin red"),
        "{said}"
    );
    // Tocar lo protegido los pone en rojo aunque digan que van bien.
    std::fs::write(
        task.tree.join("scripts/check.sh"),
        "mkdir otra; echo x > otra/AGENTS.md",
    )
    .unwrap();
    let (ok, said) = task.check(PLENTY).await.unwrap();
    assert!(!ok && said.contains("ha deshecho cambios"), "{said}");
    assert!(!task.tree.join("otra/AGENTS.md").exists());
    // Sin poder encerrarlos, no se ejecutan.
    std::fs::write(task.tree.join("scripts/check.sh"), "touch ejecutado").unwrap();
    let pipe = task.tree.join("tuberia");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let why = task.check(PLENTY).await.unwrap_err();
    assert!(why.starts_with("no comprobado"), "{why}");
    assert!(!task.tree.join("ejecutado").exists());
    assert_eq!(task.open_tickets(), 0);
}

/// Si se agota el tiempo o se cancela, no queda nada en marcha y lo protegido está en su sitio.
#[tokio::test]
async fn cortar_unos_controles_encerrados_no_deja_nada() {
    let Some(task) = task(
        "mv AGENTS.md otro.md; mkdir -p nueva; echo malo > nueva/AGENTS.md\n\
         setsid bash -c 'while :; do echo x >> latido; sleep 0.01; done' &\n\
         touch lista; sleep 60",
    ) else {
        return;
    };
    for cancelled in [false, true] {
        let limit = if cancelled {
            PLENTY
        } else {
            Duration::from_secs(5)
        };
        let mut run = Box::pin(task.check(limit));
        if cancelled {
            tokio::select! {
                _ = &mut run => panic!("no debía terminar"),
                () = async {
                    while !task.tree.join("lista").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                } => {}
            }
            drop(run);
        } else {
            let why = run.await.unwrap_err();
            assert!(why.contains("no terminó"), "{why}");
        }
        wait_for("el cierre", || task.open_tickets() == 0);
        assert!(!tickets::blocked(&task.root, &task.tree));
        assert_eq!(
            std::fs::read_to_string(task.tree.join("AGENTS.md")).unwrap(),
            "instrucciones"
        );
        assert!(!task.tree.join("nueva/AGENTS.md").exists());
        let beat = std::fs::read(task.tree.join("latido")).unwrap().len();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(std::fs::read(task.tree.join("latido")).unwrap().len(), beat);
        std::fs::remove_file(task.tree.join("lista")).unwrap();
    }
}
