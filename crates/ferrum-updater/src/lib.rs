//! `ferrum-updater` — signed-bundle auto-updater + rollback registry.
//!
//! ## Wire format
//!
//! The release server exposes two endpoints:
//! - `GET {endpoint}/manifest/{channel}.json` — a `UpdateManifest`
//!   describing the latest build for that channel.
//! - `GET {endpoint}/bundle/{version}` — the signed binary payload.
//!
//! Manifests are JSON objects with the following shape (extra fields
//! are ignored for forward-compat):
//!
//! ```json
//! {
//!   "version": "1.2.3",
//!   "channel": "stable",
//!   "min_supported": "1.0.0",
//!   "signed_url": "https://cdn.example.com/myapp/1.2.3.tar.gz",
//!   "signature_algo": "ed25519",
//!   "signature_b64": "BASE64...",
//!   "sha256": "HEX...",
//!   "size_bytes": 12345678,
//!   "release_notes": "Bug fixes",
//!   "mandatory": false
//! }
//! ```
//!
//! The `signature_b64` is the ed25519 signature over the canonical
//! JSON of all OTHER fields (`version`, `channel`, etc.) concatenated
//! in field-alphabetical order. See [`verify_manifest_signature`] for
//! the exact pre-image.
//!
//! ## Staging strategy
//!
//! Three apply strategies are supported, controlled by
//! [`ApplyStrategy`]:
//! - [`ApplyStrategy::OnLaunch`] — download + stage now, atomic-swap
//!   on next app launch (simplest; what most updaters do).
//! - [`ApplyStrategy::OnQuit`] — download + stage now, atomic-swap
//!   when the user closes the app.
//! - [`ApplyStrategy::Manual`] — download + stage now, leave a
//!   pending-update marker; JS calls [`Updater::apply_now`] when the
//!   user explicitly approves.
//!
//! In all three cases, the staged bundle lives in
//! `<app_dir>/.next-build/` and the live binary moves to
//! `<app_dir>/.previous-build/` so the rollback path is always
//! available until the new build marks itself "good".
//!
//! ## Rollback
//!
//! [`RollbackRegistry`] tracks per-build liveness. Each launch calls
//! [`RollbackRegistry::mark_boot`]; if the new build doesn't call
//! [`RollbackRegistry::mark_good`] within `rollback_window_secs`
//! seconds, the framework restores the previous binary and re-launches.
//! This handles the "I upgraded and now it crashes before showing a
//! window" case without human intervention.

pub mod manifest;
pub mod rollback;
pub mod staging;
pub mod verify;

pub use manifest::{ApplyStrategy, UpdaterConfig, UpdateManifest, UpdatePhase};
pub use rollback::{RollbackOpen, RollbackRegistry, RollbackState};
pub use runtime::{CallbackSink, UpdateProgressEvent, UpdaterRuntime};
pub use staging::{
    apply_update, apply_update_with_rollback_handshake, cleanup_staging, download_bundle, rollback,
    stage_dir, BundleFormat,
};
pub use verify::{verify_manifest_signature, ManifestKeyring};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ferrum_net::ProxyClient;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Convenience: build a [`ProxyClient`] from the bundle id and
/// perform the manifest HTTP fetch + signature verify in one shot.
/// Returns `Ok(None)` when the local version is already ≥ remote.
pub async fn check_for_update(
    cfg: &UpdaterConfig,
    current_version: &str,
    proxy: &ProxyClient,
) -> Result<Option<UpdateManifest>, UpdaterError> {
    if cfg.endpoint.is_empty() {
        return Ok(None);
    }
    let url = format!(
        "{}/manifest/{}.json",
        cfg.endpoint.trim_end_matches('/'),
        cfg.channel
    );
    let manifest = fetch_manifest(&url, proxy).await?;
    let keyring = ManifestKeyring::from_base64(&cfg.pubkey_b64)?;
    manifest::verify_or_error(&manifest, &keyring)?;
    // Skip if our version already satisfies the manifest.
    if !version_is_newer(&manifest.version, current_version) {
        return Ok(None);
    }
    if manifest.min_supported != "0.0.0"
        && !version_is_at_least(current_version, &manifest.min_supported)
    {
        return Err(UpdaterError::UnsupportedByManifest {
            current: current_version.into(),
            min_supported: manifest.min_supported.clone(),
        });
    }
    Ok(Some(manifest))
}

async fn fetch_manifest(
    url: &str,
    proxy: &ProxyClient,
) -> Result<UpdateManifest, UpdaterError> {
    let resp = proxy
        .get(url)
        .map_err(|e| UpdaterError::Network(e.to_string()))?
        .send()
        .await
        .map_err(|e| UpdaterError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(UpdaterError::Http(resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| UpdaterError::Network(e.to_string()))?;
    let manifest: UpdateManifest = serde_json::from_slice(&bytes)
        .map_err(|e| UpdaterError::BadManifest(e.to_string()))?;
    Ok(manifest)
}

/// Pure semver-style `a > b` comparison. Accepts dotted numeric
/// versions (`1.2.3`) and a tiny subset of pre-release tags
/// (`1.2.3-rc.1`). Returns `false` when `a` or `b` is malformed —
/// callers should validate inputs upstream.
pub fn version_is_newer(remote: &str, local: &str) -> bool {
    let (rmaj, rmin, rpatch) = parse_semver(remote);
    let (lmaj, lmin, lpatch) = parse_semver(local);
    if (rmaj, rmin, rpatch) > (lmaj, lmin, lpatch) {
        return true;
    }
    // Pre-release tag tie-break: a non-empty tag is "older" than the
    // same triplet without a tag.
    let r_has_tag = remote.contains('-');
    let l_has_tag = local.contains('-');
    (rmaj, rmin, rpatch) == (lmaj, lmin, lpatch) && r_has_tag && !l_has_tag
}

/// `local >= min`. Used to short-circuit when the server says
/// "everything below this version is end-of-life; install something
/// newer or stop bothering me".
pub fn version_is_at_least(local: &str, min: &str) -> bool {
    let (lmaj, lmin, lpatch) = parse_semver(local);
    let (mmaj, mmin, mpatch) = parse_semver(min);
    (lmaj, lmin, lpatch) >= (mmaj, mmin, mpatch)
}

fn parse_semver(v: &str) -> (u64, u64, u64) {
    // Strip pre-release / build metadata.
    let core = v.split('-').next().unwrap_or(v);
    let core = core.split('+').next().unwrap_or(core);
    let mut it = core.split('.');
    let maj = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let min = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (maj, min, patch)
}

/// Errors raised by the updater.
#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("updater disabled (no endpoint configured)")]
    Disabled,
    #[error("network error: {0}")]
    Network(String),
    #[error("server returned http {0}")]
    Http(u16),
    #[error("malformed manifest: {0}")]
    BadManifest(String),
    #[error("manifest signature did not verify: {0}")]
    BadSignature(String),
    #[error("pubkey is missing or malformed: {0}")]
    BadKey(String),
    #[error("manifest requires at least {min_supported}, we are {current}")]
    UnsupportedByManifest {
        current: String,
        min_supported: String,
    },
    #[error("staging directory error: {0}")]
    Staging(String),
    #[error("bundle download failed: {0}")]
    Download(String),
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("size mismatch: expected {expected}, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("atomic swap failed: {0}")]
    Swap(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("config error: {0}")]
    Config(String),
}

/// Public helper used by tests to base64-decode a pubkey without
/// exposing the rest of `ManifestKeyring`.
pub fn decode_pubkey_b64(s: &str) -> Result<Vec<u8>, UpdaterError> {
    BASE64
        .decode(s.trim())
        .map_err(|e| UpdaterError::BadKey(e.to_string()))
}

/// Re-export `serde` derive for downstream crates that want to embed
/// `UpdateManifest` in their own message types.
pub use serde::{Deserialize as ReDeserialize, Serialize as ReSerialize};

// Internal placeholder so unused-imports stay quiet when we add
// feature flags later.
#[allow(dead_code)]
fn _anchor<T: Serialize + for<'de> Deserialize<'de>>() -> Option<T> {
    None
}
// ── Runtime state (Main process) ───────────────────────────────────

mod runtime;
// `UpdaterRuntime` is re-exported via the `pub use runtime::{...}`
// block at the top of this file; no duplicate re-export here.
