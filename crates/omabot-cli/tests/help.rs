//! `--help` muestra la ayuda sin conectar al daemon, y un texto con «-» necesita `--`.

use std::os::unix::{
    net::UnixListener,
    process::{CommandExt, ExitStatusExt},
};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static SOCKET_ID: AtomicUsize = AtomicUsize::new(0);

/// Socket de mentira que escucha pero nunca contesta: si la CLI conecta, se nota.
/// Los campos se sueltan en orden: primero se cierra el socket y después se borra el
/// directorio (#455).
struct FakeSocket {
    listener: UnixListener,
    dir: tempfile::TempDir,
    socket_path: String,
}

impl FakeSocket {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("omabot-cli-{name}-"))
            .tempdir()
            .unwrap();
        // La ruta relativa corta evita superar SUN_LEN cuando el worktree tiene una ruta larga.
        let socket_path = format!(
            "omabot-{}-{}.sock",
            std::process::id(),
            SOCKET_ID.fetch_add(1, Ordering::Relaxed)
        );
        let listener = UnixListener::bind(&socket_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self {
            listener,
            dir,
            socket_path,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", &self.socket_path)
            .output()
            .unwrap()
    }

    fn run_with_lc_all(&self, args: &[&str], locale: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", &self.socket_path)
            .env("LC_ALL", locale)
            .output()
            .unwrap()
    }

    fn was_contacted(&self) -> bool {
        self.listener.accept().is_ok()
    }
}

impl Drop for FakeSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

#[test]
fn version_reports_build_identity_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let revision = match env!("OMABOT_BUILD_SHA") {
        "" => "revisión desconocida",
        sha => sha,
    };
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
            .arg(flag)
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", dir.path())
            .env("OMABOT_SOCKET", dir.path().join("unused.sock"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!("omabot {version} ({revision})\n").as_bytes()
        );
    }
}

#[test]
fn say_help_prints_usage_and_never_connects() {
    let sock = FakeSocket::new("help");
    for args in [
        &["say", "--help"][..],
        &["say", "-h"],
        &["say", "-c", "general", "--help"],
        &["run", "--help"],
        &["team", "apply", "--help"],
        &["tasks", "--help"],
        &["worktrees", "--help"],
        &["worktrees", "prune", "--help"],
        &["answer", "-h"],
        &["watch", "--help"],
        &["front", "--help"],
        &["logs", "--help"],
        &["service", "--help"],
        &["bandeja", "--help"],
        &["revisar-contactos", "--help"],
    ] {
        let out = sock.run_with_lc_all(args, "es_ES.UTF-8");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(stdout.contains("Uso:"), "{args:?}: {stdout}");
        assert!(stdout.contains(&format!("omabot {}", args[0])), "{stdout}");
    }
    assert!(!sock.was_contacted(), "la ayuda no debe conectar al daemon");
}

#[test]
fn bots_help_uses_selected_language_and_never_connects() {
    let sock = FakeSocket::new("bots-help");
    for (locale, args, expected_header) in [
        (
            "es_ES.UTF-8",
            &["bots", "--help"][..],
            "omabot bots — consulta los bots del equipo",
        ),
        (
            "en_US.UTF-8",
            &["bots", "--help"],
            "omabot bots — view the team's bots",
        ),
        (
            "es_ES.UTF-8",
            &["bots", "create", "-h"],
            "omabot bots create — crea un bot",
        ),
        (
            "en_US.UTF-8",
            &["bots", "create", "-h"],
            "omabot bots create — create a bot",
        ),
    ] {
        let out = sock.run_with_lc_all(args, locale);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{locale} {args:?}: {out:?}");
        assert!(stdout.starts_with(expected_header), "{locale}: {stdout}");
    }
    assert!(!sock.was_contacted(), "la ayuda no debe conectar al daemon");
}

#[test]
fn logs_help_uses_selected_language_and_never_connects() {
    let sock = FakeSocket::new("logs-help");
    for (flag, locale, expected) in [
        ("--help", "es_ES.UTF-8", "Uso: omabot logs"),
        ("-h", "es_ES.UTF-8", "Uso: omabot logs"),
        ("--help", "en_US.UTF-8", "Usage: omabot logs"),
        ("-h", "en_US.UTF-8", "Usage: omabot logs"),
    ] {
        let out = sock.run_with_lc_all(&["logs", flag], locale);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{locale} {flag}: {out:?}");
        assert!(stdout.contains(expected), "{locale} {flag}: {stdout}");
    }
    assert!(
        !sock.was_contacted(),
        "logs help must not connect to the daemon"
    );
}

/// `omabot revisar-contactos` solo lee el fichero y no enseña datos personales (#916).
#[test]
fn contacts_report_reads_a_local_csv_without_daemon_or_personal_data() {
    let sock = FakeSocket::new("contacts");
    let path = sock.dir.path().join("lista.csv");
    let csv = "correo;nombre;empresa;baja;permiso\nana@example.com;Anabel;Surtidora;no;sí\nmar@example.com;Marcela;Norteña;sí;sí\n";
    std::fs::write(&path, csv).unwrap();
    let broken = sock.dir.path().join("rota.csv");
    std::fs::write(&broken, format!("{csv}eva@example.com;Evarista\n")).unwrap();
    let (file, broken) = (path.to_str().unwrap(), broken.to_str().unwrap());
    let missing = sock.dir.path().join("no-existe.csv");
    let missing = missing.to_str().unwrap();
    let directory = sock.dir.path().to_str().unwrap();
    let assert_private = |out: &Output| {
        for stream in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(stream);
            for value in [
                "@",
                "Anabel",
                "Marcela",
                "Evarista",
                "Surtidora",
                "Norteña",
                directory,
            ] {
                assert!(!text.contains(value), "{value}: {text}");
            }
        }
    };

    let out = sock.run(&["revisar-contactos", file]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("- Contactos aptos: 1 "), "{stdout}");
    assert_private(&out);

    let out = sock.run(&["revisar-contactos", "--json", file]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["rows"][1]["exclusion_cause"], "unsubscribed");
    assert_private(&out);

    // Repetir el archivo no añade contactos; las filas se citan por lista y fila.
    let out = sock.run(&["revisar-contactos", file, file]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("todas las listas): 2\n"), "{stdout}");
    assert!(stdout.contains("| lista 2, fila 3 | 2 |"), "{stdout}");
    assert_private(&out);

    let out = sock.run(&["revisar-contactos", "--json", file, file, file]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["summary"]["unique_contacts"], 2);
    assert_eq!(json["summary"]["eligible_contacts"], 1);
    assert_eq!(json["rows"][5]["list"], 3);
    assert_private(&out);

    let six = [file; 6];
    let too_many: Vec<&str> = std::iter::once("revisar-contactos").chain(six).collect();
    for (args, expected) in [
        (&too_many[..], "como mucho 5 archivos"),
        (
            &["revisar-contactos", file, broken],
            "lista 2: no se pudo interpretar el archivo: Fila 4",
        ),
        (
            &["revisar-contactos", missing, file],
            "lista 1: no existe el archivo indicado",
        ),
        (
            &["revisar-contactos", missing][..],
            "no existe el archivo indicado",
        ),
        (
            &["revisar-contactos", broken],
            "Fila 4: número de columnas incorrecto",
        ),
        (&["revisar-contactos"], "uso: omabot revisar-contactos"),
    ] {
        let out = sock.run(args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
        assert_private(&out);
    }

    assert_eq!(std::fs::read_to_string(&path).unwrap(), csv);
    assert!(
        !sock.was_contacted(),
        "la revisión no debe conectar al daemon"
    );
}

/// `omabot informe-campana` solo lee el fichero: ni conecta con el daemon ni lo modifica (#917).
#[test]
fn campaign_report_reads_a_local_csv_without_daemon() {
    let sock = FakeSocket::new("campaign");
    let path = sock.dir.path().join("ventas.csv");
    let csv = "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,Invierno,1000,40,4,80,240,EUR\n";
    std::fs::write(&path, csv).unwrap();
    let file = path.to_str().unwrap();

    let out = sock.run(&["informe-campana", file]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout.contains("| 4,00 % | 10,00 % | 20,00 EUR | 3,00 |"),
        "{stdout}"
    );
    let directory = sock.dir.path().to_str().unwrap();
    assert!(!stdout.contains(directory), "no debe enseñar la ruta");

    let out = sock.run(&["informe-campana", "--json", file]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["cpa"]["valor"], 20.0);

    let missing = sock.dir.path().join("no-existe.csv");
    let missing = missing.to_str().unwrap();
    let out = sock.run(&["informe-campana", missing]);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no existe el archivo"), "{stderr}");
    assert!(!stderr.contains("no-existe.csv"), "{stderr}");

    let directory = sock.dir.path().to_str().unwrap();
    let out = sock.run(&["informe-campana", directory]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr, "omabot: el archivo no es un archivo normal\n");
    assert!(!stderr.contains(directory), "{stderr}");

    assert_eq!(std::fs::read_to_string(&path).unwrap(), csv);
    assert!(
        !sock.was_contacted(),
        "el informe no debe conectar al daemon"
    );
}

#[test]
fn net_sales_report_links_csvs_and_recalculates_spend_without_daemon() {
    let dir = tempfile::Builder::new()
        .prefix("omabot-net-sales-")
        .tempdir()
        .unwrap();
    let sales = dir.path().join("ventas.csv");
    let spend = dir.path().join("gasto.csv");
    std::fs::write(
        &sales,
        "date,campaign,revenue,returns,currency\n2026-01-01,Invierno,100,15,EUR\n",
    )
    .unwrap();
    std::fs::write(
        &spend,
        "date,campaign,spend,currency\n2026-01-01,Invierno,25,EUR\n",
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(["informe-ventas-netas", "--json"])
            .arg(&sales)
            .arg(&spend)
            .env("OMABOT_SOCKET", dir.path().join("socket-inexistente"))
            .output()
            .unwrap()
    };
    let first = run();
    assert!(first.status.success(), "{first:?}");
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first[0]["net_sales"]["valor"], 85.0);
    assert_eq!(first[0]["net_roas"]["valor"], 3.4);
    assert_eq!(first[0]["sales_period"]["date_start"], "2026-01-01");
    assert_eq!(first[0]["spend_period"]["date_end"], "2026-01-01");
    assert_eq!(first[0]["sales_sources"][0]["first_row"], 2);
    assert_eq!(first[0]["spend_sources"][0]["first_row"], 2);
    std::fs::write(
        &spend,
        "date,campaign,spend,currency\n2026-01-01,Invierno,50,EUR\n",
    )
    .unwrap();
    let second = run();
    assert!(second.status.success(), "{second:?}");
    let second: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second[0]["net_roas"]["valor"], 1.7);
}

#[test]
fn campaign_report_marks_missing_daily_rows_without_changing_totals() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", dir.path().join("socket-inexistente"))
            .output()
            .unwrap()
    };
    let path = dir.path().join("campana.csv");
    let csv = "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n2026-02-01,Invierno,1000,40,4,80,240,EUR\n2026-02-03,Invierno,2000,100,20,200,400,EUR\n";
    std::fs::write(&path, csv).unwrap();
    let file = path.to_str().unwrap();

    let out = run(&["informe-campana", file]);
    let markdown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(markdown.contains("periodo diario incompleto; sin filas para 2026-02-02"));
    assert!(markdown.contains("| 4,67 % | 17,14 % | 11,67 EUR | 2,29 |"));

    let out = run(&["informe-campana", "--json", file]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["missing_dates"], serde_json::json!(["2026-02-02"]));
    assert_eq!(json["impressions"], 3000);
    assert_eq!(json["clicks"], 140);
    assert_eq!(json["conversions"], 24);
    assert_eq!(json["incomplete_days"], serde_json::json!([]));

    let complete = dir.path().join("completa.csv");
    std::fs::write(
        &complete,
        "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n2026-02-01,Invierno,1000,40,4,80,240,EUR\n2026-02-02,Invierno,1000,50,5,100,200,EUR\n2026-02-03,Invierno,2000,100,20,200,400,EUR\n",
    )
    .unwrap();
    let complete = complete.to_str().unwrap();
    let out = run(&["informe-campana", "--json", complete]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json.get("missing_dates").is_none());

    let out = run(&["informe-campana", complete]);
    let markdown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        !markdown.contains("periodo diario incompleto"),
        "{markdown}"
    );

    let mut old_json = json.as_object().unwrap().clone();
    old_json.remove("missing_dates");
    let old: omabot_proto::campaign_report::CampaignMetrics =
        serde_json::from_value(old_json.into()).unwrap();
    assert!(old.missing_dates.is_empty());

    let extreme = dir.path().join("extremo.csv");
    std::fs::write(
        &extreme,
        "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n0000-01-01,Invierno,1,1,1,1,1,EUR\n9999-12-31,Invierno,1,1,1,1,1,EUR\n",
    )
    .unwrap();
    let extreme = extreme.to_str().unwrap();
    let out = run(&["informe-campana", extreme]);
    let markdown = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        markdown.contains("periodo demasiado largo para listar los días sin datos"),
        "{markdown}"
    );
    let out = run(&["informe-campana", "--json", extreme]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json.get("missing_dates").is_none());
    assert_eq!(json["missing_dates_truncated"], true);
}

#[test]
fn campaign_comparison_reads_two_local_csv_without_daemon() {
    let sock = FakeSocket::new("compare");
    let header = "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n";
    let write = |name: &str, row: &str| {
        let path = sock.dir.path().join(name);
        std::fs::write(&path, format!("{header}{row}\n")).unwrap();
        path.to_str().unwrap().to_string()
    };
    let previous = write("antes.csv", "2026-01-01,Invierno,1000,40,4,80,240,EUR");
    let current = write("ahora.csv", "2026-01-02,Invierno,2000,100,20,200,400,EUR");

    let out = sock.run(&["informe-campana", "--comparar", &previous, &current]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout.contains("| CPA | 20,00 EUR | 10,00 EUR | -10,00 EUR | -50,00 % |"),
        "{stdout}"
    );
    assert!(!stdout.contains(sock.dir.path().to_str().unwrap()));

    let out = sock.run(&[
        "informe-campana",
        "--comparar",
        &previous,
        &current,
        "--json",
    ]);
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let campaign = &json["campaigns"][0];
    assert_eq!(campaign["changes"][3]["metric"], "spend");
    assert_eq!(campaign["changes"][3]["difference"]["valor"], 120.0);
    assert_eq!(campaign["previous"]["sources"][0]["source"], "antes.csv");
    assert_eq!(campaign["current"]["sources"][0]["first_row"], 2);

    for (first, second, label) in [
        ("no-existe.csv", &*current, "el archivo anterior"),
        (&*previous, "no-existe.csv", "el archivo actual"),
    ] {
        let out = sock.run(&["informe-campana", "--comparar", first, second]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(&format!("no existe {label}")), "{stderr}");
        assert!(!stderr.contains("no-existe.csv"), "{stderr}");
    }

    let directory = sock.dir.path().to_str().unwrap();
    for (first, second, label) in [
        (directory, &*current, "el archivo anterior"),
        (&*previous, directory, "el archivo actual"),
    ] {
        let out = sock.run(&["informe-campana", "--comparar", first, second]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stderr, format!("omabot: {label} no es un archivo normal\n"));
        assert!(!stderr.contains(directory), "{stderr}");
    }
    assert!(
        !sock.was_contacted(),
        "la comparación no debe conectar al daemon"
    );
}

#[test]
fn search_report_compares_local_exports_without_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("antes.csv");
    let current = dir.path().join("ahora.csv");
    std::fs::write(
        &previous,
        "consulta,página,clics,impresiones\nzapatos,/a,2,100\n",
    )
    .unwrap();
    std::fs::write(
        &current,
        "consulta,página,clics,impresiones\nzapatos,/a,4,100\n",
    )
    .unwrap();
    let previous = previous.to_str().unwrap();
    let current = current.to_str().unwrap();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", dir.path().join("sin-daemon.sock"))
            .output()
            .unwrap()
    };
    let out = run(&["informe-busquedas", previous, current, "--umbral", "150"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout.contains("zapatos") && stdout.contains("muestra pequeña"),
        "{stdout}"
    );
    assert!(stdout.contains("2") && stdout.contains("4"), "{stdout}");
    assert!(!stdout.contains(dir.path().to_str().unwrap()));

    let out = run(&["informe-busquedas", previous, current, "--json"]);
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["comparisons"].as_array().unwrap().len(), 1);
    assert_eq!(json["comparisons"][0]["current"]["clicks"], 4);

    let before_many = dir.path().join("antes-muchas.csv");
    let after_many = dir.path().join("ahora-muchas.csv");
    let mut before_csv = String::from("consulta,página,clics,impresiones\n");
    let mut after_csv = String::from("consulta,página,clics,impresiones\n");
    for n in 0..201 {
        before_csv.push_str(&format!("q{n},/p,1,500\n"));
        after_csv.push_str(&format!("q{n},/p,{},500\n", n + 2));
    }
    std::fs::write(&before_many, before_csv).unwrap();
    std::fs::write(&after_many, after_csv).unwrap();
    let before_many = before_many.to_str().unwrap();
    let after_many = after_many.to_str().unwrap();
    let out = run(&["informe-busquedas", before_many, after_many]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("Se omiten 1 filas"), "{stdout}");
    assert!(stdout.contains("| q200 |"), "{stdout}");
    assert!(!stdout.contains("| q0 |"), "{stdout}");
    let out = run(&["informe-busquedas", before_many, after_many, "--json"]);
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["comparisons"].as_array().unwrap().len(), 201);

    let identifiable_path = "/ruta-identificativa/cliente-ficticio/no-existe.csv";
    for (first, second) in [
        (identifiable_path, after_many),
        (before_many, identifiable_path),
    ] {
        let out = run(&["informe-busquedas", first, second]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("no existe uno de los archivos indicados"),
            "{stderr}"
        );
        assert!(!stderr.contains(identifiable_path), "{stderr}");
    }

    let identifiable_option = "--cliente-ficticio-identificativo.csv";
    let out = run(&["informe-busquedas", identifiable_option, after_many]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("opción desconocida"), "{stderr}");
    assert!(!stderr.contains(identifiable_option), "{stderr}");
}

#[test]
fn search_report_filters_country_and_device_without_mixing_ctr_or_competition() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("antes.csv");
    let current = dir.path().join("ahora.csv");
    let before = "query,page,device,country,clicks,impressions\nshared,/a,desktop,ES,20,500\nshared,/b,desktop,ES,5,100\nshared,/mobile,mobile,ES,90,100\nshared,/fr,desktop,FR,99,100\n";
    let after = "query,page,device,country,clicks,impressions\nshared,/a,desktop,ES,10,500\nshared,/b,desktop,ES,5,100\nshared,/mobile,mobile,ES,90,100\nshared,/fr,desktop,FR,99,100\n";
    std::fs::write(&previous, before).unwrap();
    std::fs::write(&current, after).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args([
            "informe-busquedas",
            previous.to_str().unwrap(),
            current.to_str().unwrap(),
            "--dispositivo",
            "DESKTOP",
            "--pais",
            "es",
            "--json",
        ])
        .env("OMABOT_SOCKET", dir.path().join("sin-daemon.sock"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let comparisons = json["comparisons"].as_array().unwrap();
    assert_eq!(comparisons.len(), 2);
    let a = comparisons
        .iter()
        .find(|row| row["key"]["page"] == "/a")
        .unwrap();
    assert_eq!(a["previous"]["ctr"]["valor"], 0.04);
    assert_eq!(a["current"]["ctr"]["valor"], 0.02);
    assert_eq!(a["ctr_change_points"]["valor"], -2.0);
    assert_eq!(a["previous"]["sources"][0]["source"], "anterior");
    assert_eq!(a["current"]["sources"][0]["source"], "actual");
    assert_eq!(comparisons[0]["key"]["country"], "ES");
    assert_eq!(comparisons[0]["key"]["device"], "desktop");
    let competition = json["possible_internal_competition"].as_array().unwrap();
    assert_eq!(competition.len(), 1);
    assert_eq!(competition[0]["pages"].as_array().unwrap().len(), 2);

    let previous_without_dimensions = dir.path().join("sin-dimensiones.csv");
    std::fs::write(
        &previous_without_dimensions,
        "query,page,clicks,impressions\nq,/a,1,10\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args([
            "informe-busquedas",
            previous_without_dimensions.to_str().unwrap(),
            previous_without_dimensions.to_str().unwrap(),
            "--pais",
            "ES",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("el CSV no incluye ese dato"));
}

#[test]
fn search_report_reports_export_rows_and_possible_limit_in_markdown_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("cliente-ficticio-anterior.csv");
    let current = dir.path().join("cliente-ficticio-actual.csv");
    let mut before = String::from("consulta,página,clics,impresiones\n");
    for n in 0..1000 {
        before.push_str(&format!("q{n},/p,1,10\n"));
    }
    std::fs::write(&previous, before).unwrap();
    std::fs::write(
        &current,
        "consulta,página,clics,impresiones\nq0,/p,1,10\nnueva,/p,1,10\n",
    )
    .unwrap();
    let previous = previous.to_str().unwrap();
    let current = current.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", dir.path().join("sin-daemon.sock"))
            .output()
            .unwrap()
    };

    let out = run(&["informe-busquedas", previous, current]);
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Filas de datos: 1000 (anterior) y 2 (actual)"),
        "{stdout}"
    );
    assert!(
        stdout
            .contains("Combinaciones presentes solo en un periodo: 1000 (999 anterior, 1 actual)"),
        "{stdout}"
    );
    assert!(stdout.contains("Aviso: el archivo anterior tiene 1000 filas de datos; parece cortado por un límite de exportación y faltan filas."), "{stdout}");
    assert!(
        !stdout.contains("cliente-ficticio-anterior.csv")
            && !stdout.contains("cliente-ficticio-actual.csv")
            && !stdout.contains(dir.path().to_str().unwrap()),
        "{stdout}"
    );
    assert!(stdout.contains("Las sumas de este informe cubren solo las filas exportadas, no todo el tráfico del sitio"), "{stdout}");

    let out = run(&["informe-busquedas", previous, current, "--json"]);
    assert!(out.status.success(), "{out:?}");
    let json_text = String::from_utf8_lossy(&out.stdout);
    assert!(
        !json_text.contains("cliente-ficticio-anterior.csv")
            && !json_text.contains("cliente-ficticio-actual.csv")
            && !json_text.contains(dir.path().to_str().unwrap()),
        "{json_text}"
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let summary = &json["export_summary"];
    let comparisons = json["comparisons"].as_array().unwrap();
    assert!(comparisons.iter().all(|comparison| {
        comparison["previous"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|source| source["source"] == "anterior")
            && comparison["current"]["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|source| source["source"] == "actual")
    }));
    assert_eq!(summary["previous_rows"], 1000);
    assert_eq!(summary["current_rows"], 2);
    assert_eq!(summary["previous_only_combinations"], 999);
    assert_eq!(summary["current_only_combinations"], 1);
    assert_eq!(summary["combinations_in_only_one_period"], 1000);
    assert_eq!(summary["possibly_truncated_files"][0]["file"], "previous");
    assert_eq!(summary["possibly_truncated_files"][0]["rows"], 1000);
    assert!(
        summary["possibly_truncated_files"][0]["message"]
            .as_str()
            .unwrap()
            .contains("faltan filas")
    );
    assert!(
        summary["possibly_truncated_files"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("el archivo anterior")
    );
    let summary_text = summary.to_string();
    assert!(!summary_text.contains("cliente-ficticio-anterior.csv"));
    assert!(!summary_text.contains("cliente-ficticio-actual.csv"));
    assert_eq!(
        summary["coverage_note"],
        "Las sumas de este informe cubren solo las filas exportadas, no todo el tráfico del sitio"
    );
}

#[test]
fn search_report_exports_stable_private_formula_safe_tasks() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let previous = dir.path().join("previous.csv");
    let current = dir.path().join("current.csv");
    let previous_other = dir.path().join("previous-other.csv");
    let current_other = dir.path().join("current-other.csv");
    let before = "query,page,device,country,clicks,impressions\n\"=2\",/target,DESKTOP,USA,8,1000\n\"＝2\",/width-query,DESKTOP,USA,8,1000\nnormal-a,/a,DESKTOP,USA,100,1000\nnormal-b,/b,DESKTOP,USA,200,1000\nnormal-c,/c,DESKTOP,USA,300,1000\n";
    let after = "query,page,device,country,clicks,impressions\n\"=2\",/target,DESKTOP,USA,10,1000\n\"＝2\",\"＠/width-url\",DESKTOP,USA,10,1000\nnormal-a,/a,DESKTOP,USA,100,1000\nnormal-b,/b,DESKTOP,USA,200,1000\nnormal-c,/c,DESKTOP,USA,300,1000\n";
    std::fs::write(&previous, before).unwrap();
    std::fs::write(&current, after).unwrap();
    std::fs::write(&previous_other, before.replace("8,1000", "7,1000")).unwrap();
    std::fs::write(&current_other, after.replace("10,1000", "11,1000")).unwrap();

    let first_output = dir.path().join("tasks.csv");
    let second_output = dir.path().join("tasks-other.csv");
    let run = |before: &std::path::Path, after: &std::path::Path, output: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args([
                "informe-busquedas",
                before.to_str().unwrap(),
                after.to_str().unwrap(),
                "--exportar-tareas",
                output.to_str().unwrap(),
                "--revision",
                "2027-01-14",
            ])
            .output()
            .unwrap()
    };
    for (before, after, output) in [
        (&previous, &current, &first_output),
        (&previous_other, &current_other, &second_output),
    ] {
        let result = run(before, after, output);
        assert!(result.status.success(), "{result:?}");
    }
    let first = std::fs::read_to_string(&first_output).unwrap();
    let second = std::fs::read_to_string(&second_output).unwrap();
    let task_rows: Vec<_> = first.lines().skip(1).collect();
    assert_eq!(task_rows.len(), 2, "{first}");
    assert_eq!(
        task_rows[0].split(',').next(),
        second.lines().nth(1).unwrap().split(',').next()
    );
    assert_eq!(
        task_rows[0]
            .split(',')
            .next()
            .unwrap()
            .trim_matches('"')
            .len(),
        16
    );
    assert!(task_rows[0].contains("\"'=2\""), "{first}");
    assert!(first.contains("\"'＝2\""), "{first}");
    assert!(first.contains("\"'＠/width-url\""), "{first}");
    assert!(task_rows[0].contains("CTR 1,00%"), "{first}");
    assert!(task_rows[0].contains("el título o la descripción podrían no responder a la consulta"));
    assert!(task_rows[0].contains("revisar título y descripción"));
    assert!(task_rows[0].contains("CTR actual frente a la mediana del segmento"));
    assert!(task_rows[0].ends_with("2027-01-14\",\"ctr_bajo\""));
    assert_eq!(
        std::fs::metadata(&first_output)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    let result = run(&previous, &current, &first_output);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(!String::from_utf8_lossy(&result.stderr).contains(first_output.to_str().unwrap()));
    assert_eq!(std::fs::read_to_string(&first_output).unwrap(), first);
}

/// Sin daemon, las órdenes que se enseñan funcionan aunque `omabot` no esté en el PATH (#245).
#[test]
fn connection_errors_show_commands_that_work_in_a_new_terminal() {
    use std::os::unix::fs::PermissionsExt;

    let built = std::path::Path::new(env!("CARGO_BIN_EXE_omabot"))
        .canonicalize()
        .unwrap();
    // Junto al binario compilado, para poder enlazarlo: los enlaces duros no cruzan de disco.
    let dir = tempfile::tempdir_in(built.parent().unwrap()).unwrap();
    let bin = dir.path().join("mi app");
    std::fs::create_dir(&bin).unwrap();
    let (exe, daemon) = (bin.join("omabot"), bin.join("omabotd"));
    std::fs::hard_link(&built, &exe).unwrap();
    std::fs::write(&daemon, "").unwrap();
    std::fs::set_permissions(&daemon, std::fs::Permissions::from_mode(0o755)).unwrap();
    let quoted = |file: &std::path::Path| format!("'{}'", file.display());
    for (path, has_daemon, omabot, omabotd) in [
        (dir.path(), true, quoted(&exe), quoted(&daemon)),
        (bin.as_path(), true, "omabot".into(), "omabotd".into()),
        // Ni al lado ni en el PATH: no hay ruta que enseñar.
        (dir.path(), false, quoted(&exe), "omabotd".into()),
    ] {
        if !has_daemon {
            std::fs::remove_file(&daemon).unwrap();
        }
        let out = Command::new(&exe)
            .arg("status")
            .env("PATH", path)
            // Corta y fija: bajo `target` podría pasar del máximo de un socket y dar otro error.
            .env("OMABOT_SOCKET", "/no-existe/omabotd.sock")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{out:?}");
        assert!(
            stderr.contains(&format!("`{omabot} service install`")),
            "{stderr}"
        );
        assert!(
            stderr.contains(&format!("también puedes ejecutar `{omabotd}`.")),
            "{stderr}"
        );
    }
}

#[test]
fn closed_stdout_terminates_silently_with_sigpipe() {
    let (reader, writer) = std::io::pipe().unwrap();
    // Cerrar el lector antes de arrancar la CLI evita una carrera con `head`.
    drop(reader);
    let mut command = Command::new(env!("CARGO_BIN_EXE_omabot"));
    command.args(["say", "--help"]).stdout(Stdio::from(writer));
    // Rust puede heredar SIGPIPE ignorado desde el runner; fijarlo para esta prueba.
    // SAFETY: signal es seguro en pre_exec y usa constantes válidas de libc.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            Ok(())
        });
    }
    let out = command.output().unwrap();

    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.signal(), Some(libc::SIGPIPE), "{out:?}");
}

#[test]
fn text_starting_with_dash_needs_double_dash() {
    let sock = FakeSocket::new("dash");
    let out = sock.run(&["say", "-texto"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("opción desconocida") && stderr.contains("say -- -texto"),
        "{stderr}"
    );
    assert!(
        !sock.was_contacted(),
        "una opción desconocida no debe conectar"
    );

    // Con `--`, el texto sí se envía: la CLI intenta hablar con el daemon.
    let mut child = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["say", "--", "-texto", "--help"])
        .env("OMABOT_SOCKET", &sock.socket_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut contacted = false;
    for _ in 0..100 {
        if sock.was_contacted() {
            contacted = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(contacted, "`say -- -texto` debe conectar al daemon");
}

/// `omabot logs --file` lee los archivos rotados del daemon sin conectar con él.
#[test]
fn logs_reads_rotated_files_without_daemon() {
    let sock = FakeSocket::new("logs");
    let state = sock.dir.path().join("state");
    let logs = state.join("omabot/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("omabotd-2026-12-04-000.log"), "uno\ndos\n").unwrap();
    std::fs::write(logs.join("omabotd-2026-12-05-000.log"), "tres\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["logs", "--file", "-n", "2"])
        .env("OMABOT_SOCKET", &sock.socket_path)
        .env("XDG_STATE_HOME", &state)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "dos\ntres\n");
    assert!(!sock.was_contacted(), "logs no debe conectar al daemon");
}
