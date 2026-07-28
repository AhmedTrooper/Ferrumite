//! `UpdateManifest` wire-format + [`UpdaterConfig`] + [`ApplyStrategy`].
//!
//! The manifest is a JSON object the release server returns. Each
//! platform-specific updater applies its own subset of fields; the
//! [`UpdateManifest::signed_url`] is what gets streamed down by
//! [`crate::staging::download_bundle`].

use serde::{Deserialize, Serialize};

/// Wire format of the release-server manifest. Extra fields are
/// allowed (and ignored) for forward-compatibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub channel: String,
    /// `0.0.0` means "no minimum"; any other value forces the client
    /// to upgrade before reporting an update is available.
    #[serde(default)]
    pub min_supported: String,
    pub signed_url: String,
    pub signature_algo: String,
    pub signature_b64: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub mandatory: bool,
    /// Per-platform artifacts. The current platform's entry is
    /// selected at apply time.
    #[serde(default)]
    pub platforms: Vec<PlatformArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformArtifact {
    pub os: String,
    pub arch: String,
    pub signed_url: String,
    pub sha256: String,
    pub size_bytes: u64,
    /// `tar.gz` | `zip` | `raw`
    #[serde(default = "default_format")]
    pub format: String,
}

fn default_format() -> String {
    "tar.gz".into()
}

/// Strategy describing when the staged bundle gets promoted from
/// `.next-build/` to the live app directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyStrategy {
    /// Atomic swap on the next app launch. Simplest; the user just
    /// has to close + reopen.
    OnLaunch,
    /// Atomic swap when the user explicitly quits. Safe because the
    /// new code hasn't started executing yet.
    OnQuit,
    /// Stage only; the user must call `apply_now()` (which restarts
    /// the app) from JS. Use when "auto-update" feels intrusive.
    Manual,
}

impl Default for ApplyStrategy {
    fn default() -> Self {
        ApplyStrategy::OnQuit
    }
}

/// Phases of an update flow, surfaced to the JS shim via the
/// `ferrum-update-progress` event. Each phase maps to a stable
/// string identifier — never reuse a name once retired, because JS
/// listeners may branch on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdatePhase {
    /// Manifest fetched, signature verified, version comparison done.
    Checking,
    /// Downloading bytes; `downloaded` and `total` are meaningful.
    Downloading,
    /// Streamed bytes are being hashed.
    Verifying,
    /// Atomic swap running.
    Swapping,
    /// Update staged + restart pending.
    WaitingForRestart,
    /// New build launched, awaiting `mark_good`.
    AwaitingGoodBoot,
    /// Auto-rollback engaged.
    RollingBack,
    Done,
    Failed,
}

/// Per-app updater configuration. Sourced from `ferrum.config.json
/// -> updater` and read once at boot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdaterConfig {
    /// Update channel (`stable`, `beta`, `nightly`, ...). Free-form;
    /// the release server is responsible for partitioning manifests
    /// by channel.
    #[serde(default = "default_channel")]
    pub channel: String,
    /// Base64-encoded ed25519 public key that verifies manifest
    /// signatures. Anything not signed with the corresponding private
    /// key is rejected. The framework ships with an empty value —
    /// you must generate a key pair and store the public half here.
    #[serde(default)]
    pub pubkey_b64: String,
    /// Base URL of the release server. Concatenated with
    /// `"/manifest/{channel}.json"` to get the manifest and
    /// `"/bundle/{version}"` for the binary payload.
    #[serde(default)]
    pub endpoint: String,
    /// If `true`, the framework calls `check_for_update` immediately
    /// after the WebView reports its first frame. Default `true`.
    #[serde(default = "default_true")]
    pub check_on_launch: bool,
    /// Default apply strategy. JS may override per-update via
    /// `ferrum.updater.applyNow(strategy)`.
    #[serde(default)]
    pub auto_apply: ApplyStrategy,
    /// How long the new build can run without calling
    /// `mark_good()` before the registry rolls it back. Default
    /// 600 seconds (10 minutes). Set to `0` to disable.
    #[serde(default = "default_rollback_window")]
    pub rollback_window_secs: u64,
    /// When false, suppresses the "this build failed" experience for
    /// dev environments. Production should leave this at `true`.
    #[serde(default = "default_true")]
    pub enforce_signature: bool,
}

fn default_channel() -> String {
    "stable".into()
}

fn default_true() -> bool {
    true
}

fn default_rollback_window() -> u64 {
    600
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            channel: default_channel(),
            pubkey_b64: String::new(),
            endpoint: String::new(),
            check_on_launch: true,
            auto_apply: ApplyStrategy::OnQuit,
            rollback_window_secs: default_rollback_window(),
            enforce_signature: true,
        }
    }
}

/// Verify a manifest against a [`crate::verify::ManifestKeyring`].
/// Used by [`crate::check_for_update`] and unit tests.
pub fn verify_or_error(
    manifest: &UpdateManifest,
    keyring: &crate::verify::ManifestKeyring,
) -> Result<(), crate::UpdaterError> {
    crate::verify::verify_manifest_signature(manifest, keyring)
}
