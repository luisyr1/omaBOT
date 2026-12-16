use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

const RETRY_DELAY: Duration = Duration::from_secs(30);

#[tokio::test]
async fn failed_probe_retries_after_the_delay_and_keeps_the_success() {
    let cache = ProbeCache::new();
    let start = Instant::now();
    let attempts = AtomicUsize::new(0);

    let failed = cache
        .get_or_probe(
            RETRY_DELAY,
            || start,
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err("transitorio")
            },
        )
        .await;
    assert_eq!(failed, Err("transitorio"));

    let skipped = cache
        .get_or_probe(
            RETRY_DELAY,
            || start + Duration::from_secs(29),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok("inesperado")
            },
        )
        .await;
    assert_eq!(skipped, Err("transitorio"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    let recovered = cache
        .get_or_probe(
            RETRY_DELAY,
            || start + RETRY_DELAY,
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok("límite aplicado")
            },
        )
        .await;
    assert_eq!(recovered, Ok(&"límite aplicado"));

    let cached = cache
        .get_or_probe(
            RETRY_DELAY,
            || start + RETRY_DELAY,
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err("no debe ejecutarse")
            },
        )
        .await;
    assert_eq!(cached, Ok(&"límite aplicado"));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn retry_delay_starts_when_the_probe_fails() {
    let cache = ProbeCache::<()>::new();
    let start = Instant::now();
    let clock = Mutex::new(start);
    let attempts = AtomicUsize::new(0);

    let failed = cache
        .get_or_probe(
            RETRY_DELAY,
            || *clock.lock().unwrap(),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                *clock.lock().unwrap() = start + Duration::from_secs(9);
                Err("lento")
            },
        )
        .await;
    assert_eq!(failed, Err("lento"));

    let too_soon = cache
        .get_or_probe(
            RETRY_DELAY,
            || start + Duration::from_secs(30),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
    assert_eq!(too_soon, Err("lento"));

    let retried = cache
        .get_or_probe(
            RETRY_DELAY,
            || start + Duration::from_secs(39),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
    assert_eq!(retried, Ok(&()));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn persistent_failure_does_not_retry_before_the_delay() {
    let cache = ProbeCache::<()>::new();
    let start = Instant::now();
    let attempts = AtomicUsize::new(0);

    for elapsed in [0, 1, 10, 29] {
        let failed = cache
            .get_or_probe(
                RETRY_DELAY,
                || start + Duration::from_secs(elapsed),
                || async {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    Err("sin systemd de usuario")
                },
            )
            .await;
        assert_eq!(failed, Err("sin systemd de usuario"));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    let command = tokio::process::Command::new("/bin/true");
    let (command, execution) = crate::process::Execution::fallback_linux(command);
    let (mut child, mut group) = execution.spawn(command).unwrap();
    assert!(group.wait(&mut child).await.unwrap().success());
}

#[tokio::test]
async fn concurrent_launches_share_a_failed_attempt() {
    let cache = ProbeCache::new();
    let start = Instant::now();
    let attempts = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let release_signal = Arc::clone(&entered);

    let release_task = tokio::spawn(async move {
        release_signal.notified().await;
        release.notify_one();
    });
    let first = cache.get_or_probe(
        RETRY_DELAY,
        || start,
        || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            entered.notify_one();
            release_task.await.unwrap();
            Err("systemd no responde")
        },
    );
    let second = cache.get_or_probe(
        RETRY_DELAY,
        || start,
        || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok("segundo intento inesperado")
        },
    );
    let (first, second) = tokio::join!(first, second);

    assert_eq!(first, Err("systemd no responde"));
    assert_eq!(second, Err("systemd no responde"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_probe_releases_candidates_and_delays_retries() {
    let cache = ProbeCache::<()>::new();
    let start = Instant::now();
    let clock = Mutex::new(start);
    let attempts = AtomicUsize::new(0);
    let started = Arc::new(tokio::sync::Notify::new());

    let candidate = cache.get_or_probe(
        RETRY_DELAY,
        || *clock.lock().unwrap(),
        || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    );
    tokio::pin!(candidate);
    {
        let started_probe = Arc::clone(&started);
        let first = cache.get_or_probe(
            RETRY_DELAY,
            || *clock.lock().unwrap(),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                started_probe.notify_one();
                std::future::pending::<Result<(), &'static str>>().await
            },
        );
        tokio::pin!(first);
        tokio::select! {
            result = &mut first => panic!("la sonda bloqueada terminó: {result:?}"),
            _ = started.notified() => {}
        }

        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(candidate.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        *clock.lock().unwrap() = start + Duration::from_secs(10);
    }
    assert_eq!(candidate.await, Err("sonda systemd interrumpida"));

    *clock.lock().unwrap() = start + Duration::from_secs(39);
    let cooled_down = cache
        .get_or_probe(
            RETRY_DELAY,
            || *clock.lock().unwrap(),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
    assert_eq!(cooled_down, Err("sonda systemd interrumpida"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    *clock.lock().unwrap() = start + Duration::from_secs(40);
    let retried = cache
        .get_or_probe(
            RETRY_DELAY,
            || *clock.lock().unwrap(),
            || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
    assert_eq!(retried, Ok(&()));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrent_launches_use_the_scope_after_a_delayed_success() {
    let cache = ProbeCache::new();
    let start = Instant::now();
    let launch = async |leader: bool| {
        let systemd = cache
            .get_or_probe(
                RETRY_DELAY,
                || start,
                || async {
                    assert!(leader, "solo el primer lanzamiento debe sondear");
                    tokio::task::yield_now().await;
                    Ok(Systemd {
                        runner: PathBuf::from("/gestor-simulado"),
                        ctl: PathBuf::from("/control-simulado"),
                        disable_expansion: false,
                        limits: Limits::default(),
                        slice: BOT_SLICE.into(),
                        cgroup_parent: None,
                    })
                },
            )
            .await
            .unwrap();
        let (command, scope) = systemd.wrap(&Command::new("/bin/true"), "prueba", false, false);
        assert_eq!(command.as_std().get_program(), "/gestor-simulado");
        assert!(
            command
                .as_std()
                .get_args()
                .any(|arg| arg == "--slice=omabotbots.slice")
        );
        assert!(scope.unit.ends_with(".scope"));
    };
    tokio::join!(biased; launch(true), launch(false), launch(false));
}
