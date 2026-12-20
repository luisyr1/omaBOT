use criterion::{Criterion, criterion_group, criterion_main};
use omabot_proto::Request;
use std::hint::black_box;

fn protocol_serialization(c: &mut Criterion) {
    let request = Request::VerifyReceipts;
    let encoded = serde_json::to_vec(&request).expect("serialize request");
    c.bench_function("request_json_serialize", |b| {
        b.iter(|| serde_json::to_vec(black_box(&request)).expect("serialize request"))
    });
    c.bench_function("request_json_deserialize", |b| {
        b.iter(|| {
            serde_json::from_slice::<Request>(black_box(&encoded)).expect("deserialize request")
        })
    });
}

criterion_group!(benches, protocol_serialization);
criterion_main!(benches);
