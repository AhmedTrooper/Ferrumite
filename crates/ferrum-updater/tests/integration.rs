use ferrum_updater::{
    ManifestKeyring, RollbackRegistry, UpdateManifest, download_bundle, rollback,
    verify_manifest_signature,
};
use httpmock::prelude::*;

use sha2::{Digest, Sha256};
use std::fs;
use tempfile::tempdir;

struct NullSink;
impl ferrum_updater::staging::ProgressSink for NullSink {
    fn on_phase(&self, _phase: ferrum_updater::UpdatePhase, _note: &str) {}
    fn on_bytes(&self, _downloaded: u64, _total: u64) {}
    fn on_error(&self, _err: &ferrum_updater::UpdaterError) {}
}

#[tokio::test]
async fn test_full_update_and_rollback_loop() {
    let dir = tempdir().unwrap();
    let app_dir = dir.path().join("app");
    let current_dir = app_dir.join("current");
    fs::create_dir_all(&current_dir).unwrap();

    // Fake current build
    fs::write(current_dir.join("main.exe"), b"v1").unwrap();
    fs::write(current_dir.join("ferrum-helper.exe"), b"v1-helper").unwrap();

    let server = MockServer::start();

    use ed25519_dalek::{SecretKey, Signer, SigningKey};
    let secret = [1u8; 32];
    let signing_key = SigningKey::from_bytes(&secret);
    let pubkey_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        signing_key.verifying_key().as_bytes(),
    );
    let keyring = ManifestKeyring::from_base64(&pubkey_b64).unwrap();

    // Synthesize the "raw" payload (v2)
    let payload_bytes = b"v2-raw-payload";
    let mut hasher = Sha256::new();
    hasher.update(payload_bytes);
    let payload_hash = hex::encode(hasher.finalize());

    // Serve the payload
    let mock_bundle = server.mock(|when, then| {
        when.method(GET).path("/bundle/2.0.0");
        then.status(200).body(payload_bytes);
    });

    // Construct manifest
    let mut manifest = UpdateManifest {
        version: "2.0.0".into(),
        channel: "stable".into(),
        min_supported: "1.0.0".into(),
        signed_url: format!("{}/bundle/2.0.0", server.base_url()),
        signature_algo: "ed25519".into(),
        signature_b64: "".into(),
        sha256: payload_hash.clone(),
        size_bytes: payload_bytes.len() as u64,
        release_notes: "V2 features".into(),
        mandatory: false,
        platforms: vec![],
    };

    let pre_image = ferrum_updater::verify::canonical_serialization(&manifest);
    let sig = signing_key.sign(&pre_image);
    manifest.signature_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, sig.to_bytes());

    // Verify signature to make sure our test synthesizes it correctly
    verify_manifest_signature(&manifest, &keyring).unwrap();

    let proxy_reg = std::sync::Arc::new(ferrum_net::ProxyRegistry::new());
    let proxy = proxy_reg.client(Some("test".to_string())).unwrap();
    let sink = NullSink;

    // 1. Download
    let (digest, size) = download_bundle(&manifest, &app_dir, &proxy, &sink)
        .await
        .unwrap();
    assert_eq!(digest, manifest.sha256);
    assert_eq!(size, manifest.size_bytes);

    // 2. Stage/Apply (simulating `apply_update_with_rollback_handshake`)
    // Because format is Raw (default since platforms is empty), the bundle replaces current directly.
    ferrum_updater::staging::apply_update_with_rollback_handshake(&manifest, &app_dir, &sink)
        .await
        .unwrap();

    assert!(app_dir.join(".previous-build").exists());
    assert!(app_dir.join("current/bundle").exists());

    // 3. Check initial boot state
    let (outcome, registry) = RollbackRegistry::open(&app_dir, "2.0.0");
    let state = registry.snapshot();
    assert!(!state.marked_good);

    // If watchdog expires without mark_good(), it automatically rolls back
    // by calling perform_rollback directly. We'll simulate this.
    ferrum_updater::rollback::perform_rollback(&app_dir)
        .await
        .unwrap();

    // Verify rollback restored v1
    assert!(app_dir.join("current/main.exe").exists());
    assert!(app_dir.join("current/ferrum-helper.exe").exists());
    assert_eq!(fs::read(app_dir.join("current/main.exe")).unwrap(), b"v1");
}
