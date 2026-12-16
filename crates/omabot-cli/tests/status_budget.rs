//! Tiempo del proceso completo de `omabot status`, sin contar el arranque del daemon.

use std::time::{Duration, Instant};

use tokio::{process::Command, sync::oneshot, time::timeout};

#[path = "support/daemon.rs"]
mod test_daemon;

const WARMUP: usize = 5;
const SAMPLES: usize = 30;
// Margen de 20× para detectar regresiones grandes en debug y bajo carga.
const CI_LIMIT: Duration = Duration::from_millis(100);

#[tokio::test]
async fn status_ci_guard() {
    check_status(CI_LIMIT).await;
}

#[tokio::test]
#[ignore = "Medición estricta manual: ejecutar en release y en una máquina sin otra carga"]
async fn status_release_budget() {
    #[cfg(debug_assertions)]
    panic!("ejecuta la medición con --release");
    #[cfg(not(debug_assertions))]
    check_status(Duration::from_millis(5)).await;
}

async fn check_status(limit: Duration) {
    // Una ruta corta evita superar el límite de longitud del socket Unix.
    let dir = tempfile::Builder::new()
        .prefix("omastatus-")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = dir.path().join("d.sock");
    let daemon = test_daemon::bind_fake(dir.path(), socket.clone());
    let (stop, shutdown) = oneshot::channel();
    let serving = daemon.serve(async { shutdown.await.unwrap() });

    let measuring = async {
        let result = timeout(Duration::from_secs(20), async {
            let mut timings = Vec::with_capacity(SAMPLES);
            for sample in 0..WARMUP + SAMPLES {
                let mut cli = Command::new(env!("CARGO_BIN_EXE_omabot"));
                cli.arg("status")
                    .env_clear()
                    .env("HOME", dir.path())
                    .env("OMABOT_SOCKET", &socket)
                    .current_dir(dir.path())
                    .kill_on_drop(true);

                let start = Instant::now();
                let output = cli.output().await.expect("no se pudo ejecutar omabot");
                let elapsed = start.elapsed();
                assert!(output.status.success(), "{output:?}");
                assert!(
                    String::from_utf8_lossy(&output.stdout).contains("motor por defecto: fake"),
                    "respuesta inesperada: {output:?}"
                );
                if sample >= WARMUP {
                    timings.push(elapsed);
                }
            }
            timings
        })
        .await;
        stop.send(()).unwrap();
        result
    };

    let (result, served) = tokio::join!(measuring, serving);
    served.expect("falló el daemon aislado");
    let mut timings = result.expect("se agotó el plazo de las consultas de status");
    timings.sort_unstable();
    let median = (timings[SAMPLES / 2 - 1] + timings[SAMPLES / 2]) / 2;
    let range = (timings[0], timings[SAMPLES - 1]);
    eprintln!(
        "omabot status, {SAMPLES} muestras: mediana {median:.3?}, rango {:.3?}–{:.3?}",
        range.0, range.1
    );
    assert!(
        median < limit,
        "omabot status: mediana {median:.3?}, límite estricto {limit:?}"
    );
}
