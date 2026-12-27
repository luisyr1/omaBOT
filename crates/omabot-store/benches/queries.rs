use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use omabot_proto::{Author, ChannelId, Message};
use omabot_store::{SearchQuery, Store};
use std::hint::black_box;
use uuid::Uuid;

fn store_benchmarks(c: &mut Criterion) {
    c.bench_function("store_insert_message", |b| {
        b.iter_batched(
            || {
                let store = Store::open_in_memory().expect("open in-memory store");
                let channel = store.create_channel("benchmark").expect("create channel");
                (store, channel.id)
            },
            |(store, channel_id)| {
                let message = message(
                    Uuid::from_u128(2),
                    channel_id,
                    "benchmark insertion record",
                    1,
                );
                store
                    .insert_message(black_box(&message))
                    .expect("insert message")
            },
            BatchSize::SmallInput,
        )
    });

    let search_store = Store::open_in_memory().expect("open in-memory store");
    let channel_id = search_store
        .create_channel("benchmark")
        .expect("create channel")
        .id;
    for index in 0..1_000 {
        let seeded_message = message(
            Uuid::from_u128(index as u128 + 10),
            channel_id,
            &format!("benchmark search record {index}"),
            index,
        );
        search_store
            .insert_message(&seeded_message)
            .expect("seed search record");
        if index == 0 {
            let stored_message = search_store
                .get_message(seeded_message.id)
                .expect("query seeded message")
                .expect("find seeded message");
            assert_eq!(stored_message.channel_id, channel_id);
        }
    }
    c.bench_function("store_search_1000_messages", |b| {
        b.iter(|| {
            search_store
                .search(black_box(&SearchQuery {
                    fts: "benchmark",
                    limit: 20,
                    ..Default::default()
                }))
                .expect("search messages")
        })
    });
}

fn message(id: Uuid, channel_id: ChannelId, text: &str, created_at_ms: i64) -> Message {
    Message {
        id,
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        channel_id,
        author: Author::Human,
        text: text.into(),
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms,
        attachments: Vec::new(),
    }
}

criterion_group!(benches, store_benchmarks);
criterion_main!(benches);
