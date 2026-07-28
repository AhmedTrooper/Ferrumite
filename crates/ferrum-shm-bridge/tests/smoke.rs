//! Smoke tests to verify the basic allocation, sharing, and freeing functionality of the SHM bridge.

use ferrum_shm_bridge::{ShmError, ShmRegistry};

fn fresh_registry() -> ShmRegistry {
    // Restrict max bytes to keep test allocations tiny and prevent unbounded segment creation.
    let r = ShmRegistry::new();
    r.set_max_bytes(1024 * 1024);
    r
}

#[test]
fn alloc_attach_share_read_free() {
    let producer = fresh_registry();
    let consumer = fresh_registry();

    let handle = producer.alloc(128).expect("alloc");
    producer
        .write(&handle.id, 0, b"ferrum-shm-bridge")
        .expect("write");

    let meta = producer.share(&handle.id).expect("share");
    let consumer_handle = consumer.attach(&meta.id).expect("attach");
    assert_eq!(consumer_handle.byte_len, handle.byte_len);

    let bytes = consumer.read(&meta.id, 0, 17).expect("read");
    assert_eq!(bytes, b"ferrum-shm-bridge".to_vec());

    consumer.free(&meta.id).expect("consumer free");
    assert!(!consumer.contains(&meta.id));
    producer.free(&handle.id).expect("producer free");
    assert!(!producer.contains(&handle.id));
}

#[test]
fn attach_missing_returns_not_found() {
    let reg = fresh_registry();
    let err = reg
        .attach("ferrum_shm_definitely_does_not_exist_42")
        .unwrap_err();
    assert!(matches!(err, ShmError::NotFound(_)));
}

#[test]
fn read_after_free_returns_not_found() {
    let reg = fresh_registry();
    let h = reg.alloc(64).expect("alloc");
    reg.free(&h.id).expect("free");
    let err = reg.read(&h.id, 0, 4).unwrap_err();
    assert!(matches!(err, ShmError::NotFound(_)));
}

#[test]
fn double_alloc_same_id_unique_ids() {
    let reg = fresh_registry();
    let a = reg.alloc(16).expect("a");
    let b = reg.alloc(16).expect("b");
    assert_ne!(a.id, b.id);
}

#[test]
fn wire_meta_roundtrip() {
    use ferrum_shm_bridge::ShmSegmentMeta;
    let meta = ShmSegmentMeta::new("ferrum_shm_meta_test", 4096, 1234, 7);
    let json = serde_json::to_string(&meta).expect("serialize");
    let back: ShmSegmentMeta = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, meta);
}
