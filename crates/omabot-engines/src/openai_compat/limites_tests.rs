//! Integración de la cola y reintentos con un servidor HTTP de bucle local.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::{
    sync::Semaphore,
    time::{sleep, timeout},
};
use wiremock::{
    Mock, MockBuilder, MockServer, Request, ResponseTemplate,
    matchers::{body_json, method, path},
};

use crate::{Engine, EngineEvent, EngineStream, OpenAiCompatEngine, Turn};

const LIMITE: Duration = Duration::from_secs(8);
const SSE: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"bien\"}}]}\n\ndata: [DONE]\n\n";
const PARCIAL: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"parcial\"}}]}\n\n";

fn motor(servidor: &MockServer, semaforo: Arc<Semaphore>) -> OpenAiCompatEngine {
    let mut motor = OpenAiCompatEngine::new(&servidor.uri(), "modelo-sintetico", None).unwrap();
    motor.semaforo = semaforo;
    motor
}

fn turno(prompt: &str) -> Turn {
    Turn {
        prompt: prompt.into(),
        ..Turn::default()
    }
}

fn mock(prompt: &str) -> MockBuilder {
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_json(json!({
            "model":"modelo-sintetico",
            "stream":true,
            "stream_options":{"include_usage":true},
            "messages":[{"role":"user","content":prompt}],
        })))
}

fn sse(cuerpo: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(cuerpo, "text/event-stream")
}

async fn eventos(mut flujo: EngineStream) -> Vec<EngineEvent> {
    timeout(LIMITE, async {
        let mut salida = Vec::new();
        while let Some(evento) = flujo.next().await {
            salida.push(evento);
        }
        salida
    })
    .await
    .expect("el motor no cerró el flujo a tiempo")
}

async fn contar(servidor: &MockServer) -> usize {
    servidor
        .received_requests()
        .await
        .expect("registro de WireMock")
        .len()
}

async fn espera_peticiones(servidor: &MockServer, n: usize) {
    timeout(LIMITE, async {
        while contar(servidor).await < n {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no llegaron las peticiones esperadas");
}

#[tokio::test]
async fn api_429_respeta_retry_after_y_luego_entrega_200() {
    let servidor = MockServer::start().await;
    let motor = motor(&servidor, Arc::new(Semaphore::new(1)));
    let llamadas = AtomicUsize::new(0);
    mock("reintentar")
        .respond_with(move |_: &Request| {
            if llamadas.fetch_add(1, Ordering::SeqCst) == 0 {
                ResponseTemplate::new(429).insert_header("Retry-After", "1")
            } else {
                sse(SSE)
            }
        })
        .expect(2)
        .mount(&servidor)
        .await;
    let inicio = Instant::now();
    let salida = eventos(motor.start(turno("reintentar")).await.unwrap()).await;

    assert!(matches!(
        salida.first(),
        Some(EngineEvent::RateLimited { retry_in_ms: Some(1000), detail })
            if detail.contains("HTTP 429")
    ));
    assert!(matches!(
        salida.last(),
        Some(EngineEvent::Done { text, .. }) if text == "bien"
    ));
    assert!(inicio.elapsed() >= Duration::from_millis(950));
    assert_eq!(contar(&servidor).await, 2);
}

#[tokio::test]
async fn cuota_autenticacion_y_espera_larga_no_reintentan() {
    let servidor = MockServer::start().await;
    let motor = motor(&servidor, Arc::new(Semaphore::new(1)));
    for (prompt, respuesta, esperado) in [
        (
            "cuota",
            ResponseTemplate::new(429).set_body_json(json!({
                "error":{"code":"insufficient_quota", "message":"detalle omitido"}
            })),
            "cuota",
        ),
        ("credenciales", ResponseTemplate::new(401), "credenciales"),
        (
            "espera larga",
            ResponseTemplate::new(429).insert_header("Retry-After", "60"),
            "limitó",
        ),
    ] {
        mock(prompt)
            .respond_with(respuesta)
            .expect(1)
            .mount(&servidor)
            .await;
        let salida = eventos(motor.start(turno(prompt)).await.unwrap()).await;
        assert!(matches!(
            salida.last(),
            Some(EngineEvent::Error(error)) if error.contains(esperado)
        ));
        // Solo la cuota agotada es un límite de uso (el daemon espera al reinicio).
        assert_eq!(
            salida
                .iter()
                .any(|e| matches!(e, EngineEvent::UsageLimited { .. })),
            prompt == "cuota",
            "{prompt}: {salida:?}"
        );
        assert!(
            !salida.iter().any(
                |e| matches!(e, EngineEvent::Error(error) if error.contains("detalle omitido"))
            )
        );
    }
    assert_eq!(contar(&servidor).await, 3);
}

#[tokio::test]
async fn cuota_con_retry_after_anuncia_la_hora_del_reinicio() {
    let servidor = MockServer::start().await;
    let motor = motor(&servidor, Arc::new(Semaphore::new(1)));
    mock("cuota")
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "3600")
                .set_body_json(json!({"error":{"type":"insufficient_quota"}})),
        )
        .expect(1)
        .mount(&servidor)
        .await;
    let antes = crate::limits::now_ms();
    let salida = eventos(motor.start(turno("cuota")).await.unwrap()).await;
    let reinicio = salida.iter().find_map(|e| match e {
        EngineEvent::UsageLimited { resets_at_ms, .. } => *resets_at_ms,
        _ => None,
    });
    let reinicio = reinicio.expect("sin hora de reinicio");
    assert!((antes + 3_599_000..antes + 3_700_000).contains(&reinicio));
    assert!(matches!(salida.last(), Some(EngineEvent::Error(_))));
}

#[tokio::test]
async fn api_no_repite_una_peticion_que_ya_emitio_sse() {
    let servidor = MockServer::start().await;
    let motor = motor(&servidor, Arc::new(Semaphore::new(1)));
    mock("respuesta truncada")
        .respond_with(sse(PARCIAL))
        .expect(1)
        .mount(&servidor)
        .await;
    let salida = eventos(motor.start(turno("respuesta truncada")).await.unwrap()).await;

    assert!(salida.contains(&EngineEvent::Delta("parcial".into())));
    assert!(matches!(salida.last(), Some(EngineEvent::Error(_))));
    assert_eq!(contar(&servidor).await, 1);
}

#[tokio::test]
async fn cola_limita_turnos_entre_instancias_y_cancelar_libera_sitio() {
    let servidor = MockServer::start().await;
    let semaforo = Arc::new(Semaphore::new(2));
    let primero = motor(&servidor, semaforo.clone());
    let segundo = motor(&servidor, semaforo.clone());
    let tercero = motor(&servidor, semaforo);
    for prompt in ["primero", "segundo"] {
        mock(prompt)
            .respond_with(sse(SSE).set_delay(Duration::from_secs(30)))
            .expect(1)
            .mount(&servidor)
            .await;
    }
    mock("tercero")
        .respond_with(sse(SSE))
        .expect(1)
        .mount(&servidor)
        .await;

    let a = primero.start(turno("primero")).await.unwrap();
    let b = segundo.start(turno("segundo")).await.unwrap();
    espera_peticiones(&servidor, 2).await;
    let c = tercero.start(turno("tercero")).await.unwrap();
    assert!(
        timeout(Duration::from_millis(150), espera_peticiones(&servidor, 3))
            .await
            .is_err()
    );
    timeout(LIMITE, a.cancel()).await.unwrap();
    let salida = eventos(c).await;
    assert!(matches!(salida.last(), Some(EngineEvent::Done { .. })));
    assert_eq!(contar(&servidor).await, 3);
    timeout(LIMITE, b.cancel()).await.unwrap();
}

#[tokio::test]
async fn cancelar_una_espera_por_429_no_reintenta() {
    let servidor = MockServer::start().await;
    let motor = motor(&servidor, Arc::new(Semaphore::new(1)));
    mock("cancelar")
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "20"))
        .expect(1)
        .mount(&servidor)
        .await;
    mock("siguiente")
        .respond_with(sse(SSE))
        .expect(1)
        .mount(&servidor)
        .await;
    let mut a = motor.start(turno("cancelar")).await.unwrap();
    let aviso = timeout(LIMITE, a.next()).await.unwrap();
    assert!(matches!(
        aviso,
        Some(EngineEvent::RateLimited {
            retry_in_ms: Some(20_000),
            ..
        })
    ));
    timeout(LIMITE, a.cancel()).await.unwrap();
    let siguiente = eventos(motor.start(turno("siguiente")).await.unwrap()).await;
    assert!(matches!(siguiente.last(), Some(EngineEvent::Done { .. })));
    assert_eq!(contar(&servidor).await, 2);
}
