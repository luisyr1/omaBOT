//! Medición local de #109 con caché caliente y sin transporte ni concurrencia.
//! cargo test --release -p omabot-store --test history_latency -- --ignored --nocapture
//!
//! En una máquina sin carga, anota la revisión, el equipo y los valores p50, p95
//! y máximo de `list_messages` para 100 mensajes entre 100 000. Si el máximo
//! queda por debajo de 2 ms, las 200 muestras de esa ejecución cumplen la meta.
//! Los percentiles por sí solos no lo garantizan. El millón de eventos se mide
//! aparte. La prueba normal `history_reads_use_indexed_ranges` solo verifica
//! los planes de SQLite y no acredita tiempos.

use std::time::{Duration, Instant};

use omabot_proto::{Author, DEFAULT_EVENTS_LIMIT, Event, Message};
use omabot_store::{DB_FILE, Store};
use uuid::Uuid;

const MESSAGES: i64 = 100_000;
const EVENTS: i64 = 1_000_000;
const PAGE: usize = 100;
const CURSOR: i64 = EVENTS / 2;
const WARMUP: usize = 10;
const SAMPLES: usize = 200;

fn measure<T>(name: &str, run: impl Fn(usize) -> T, check: impl Fn(T)) {
    for i in 0..WARMUP {
        check(run(i));
    }
    let mut samples = [Duration::ZERO; SAMPLES];
    for (i, elapsed) in samples.iter_mut().enumerate() {
        let start = Instant::now();
        let result = run(WARMUP + i);
        *elapsed = start.elapsed();
        check(result);
    }
    samples.sort_unstable();
    let percentile = |p: usize| samples[samples.len() * p / 100 - 1];
    println!(
        "{name} ({WARMUP} de calentamiento, {} muestras) p50={:?}, p95={:?}, máximo={:?}",
        samples.len(),
        percentile(50),
        percentile(95),
        samples.last().unwrap()
    );
}

#[test]
#[ignore = "medición local con historial grande, sin umbral obligatorio"]
fn history_latency() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let channel = store.create_channel("historial").unwrap();
    let message = |i: i64| Message {
        id: Uuid::from_u128(i as u128),
        channel_id: channel.id,
        author: Author::Human,
        text: format!("Mensaje ficticio {i}"),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: i,
        attachments: vec![],
    };
    // Diez revisiones por mensaje, cada una identificable por su secuencia.
    let event = |seq: i64| {
        let mut message = message((seq - 1) / 10 + 1);
        message.text.push_str(&format!(" · revisión {seq}"));
        Event::MessageUpdated { message }
    };

    let start = Instant::now();
    for i in 1..=MESSAGES {
        store.insert_message(&message(i)).unwrap();
    }
    println!("Carga de {MESSAGES} mensajes en {:?}", start.elapsed());
    let start = Instant::now();
    for seq in 1..=EVENTS {
        store.append_event(&event(seq)).unwrap();
    }
    println!("Carga de {EVENTS} eventos en {:?}", start.elapsed());

    let db = rusqlite::Connection::open(dir.path().join(DB_FILE)).unwrap();
    let counts: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM messages), (SELECT count(*) FROM events)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (MESSAGES, EVENTS));
    drop(db);

    let expected: Vec<_> = (MESSAGES - PAGE as i64 + 1..=MESSAGES)
        .map(message)
        .collect();
    measure(
        "list_messages (100, meta < 2 ms)",
        |_| {
            let ch = store.find_channel("#historial").unwrap().unwrap();
            store.recent_messages(ch.id, PAGE).unwrap()
        },
        |messages| assert_eq!(messages, expected),
    );
    measure(
        &format!("events_after ({DEFAULT_EVENTS_LIMIT} desde {CURSOR})"),
        |_| {
            let rows = store
                .events_after(CURSOR, DEFAULT_EVENTS_LIMIT as usize)
                .unwrap();
            (rows, store.last_event_seq().unwrap())
        },
        |(rows, last)| {
            assert_eq!(last, EVENTS);
            assert_eq!(rows.len(), DEFAULT_EVENTS_LIMIT as usize);
            for (row, seq) in rows.iter().zip(CURSOR + 1..) {
                assert_eq!(row.seq, seq);
                assert_eq!(row.event, event(seq));
            }
        },
    );

    // Prepara también el calentamiento para cronometrar solo la inserción individual.
    let inserts: Vec<_> = (1..=WARMUP + SAMPLES)
        .map(|i| message(MESSAGES + i as i64))
        .collect();
    measure(
        "insert_message",
        |i| store.insert_message(&inserts[i]),
        |result| result.unwrap(),
    );

    drop(store);
    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(
        reopened.recent_messages(channel.id, inserts.len()).unwrap(),
        inserts
    );
}
