//! Streaming bundle download + atomic-swap staging.
//!
//! ## Phases
//!
//! 1. **Download** (`Downloading`): stream the bundle from
//!    `manifest.signed_url` into `<app_dir>/.next-build/bundle`.
//!    Each chunk is (a) hashed incrementally and (b) forwarded to
//!    the caller via the [`ProgressSink`] so the JS shim can show a
//!    progress bar.
//! 2. **Verify** (`Verifying`): finalize the SHA-256, compare to
//!    `manifest.sha256`. If mismatched, delete the partial and report
//!    `UpdaterError::ChecksumMismatch`.
//! 3. **Swap** (`Swapping`): atomic rename
//!    `<app_dir>/current` ← `<app_dir>/.next-build` and
//!    `<app_dir>/.previous-build` ← the old `<app_dir>/current`.
//! 4. **AwaitingGoodBoot**: leave the active process running on the
//!    old build; the new build will be picked up at next launch.

use crate::manifest::UpdateManifest;
use crate::UpdaterError;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Callback sink for download/apply progress. The implementation in
/// `ferrum-core` translates each call into an `UpdateProgress` IPC
/// packet and dispatches it to the App process.
pub trait ProgressSink: Send {
    fn on_phase(&self, phase: crate::manifest::UpdatePhase, note: &str);
    fn on_bytes(&self, downloaded: u64, total: u64);
    fn on_error(&self, err: &UpdaterError);
}

/// No-op sink for tests and CLI-only paths.
pub struct NullSink;
impl ProgressSink for NullSink {
    fn on_phase(&self, _: crate::manifest::UpdatePhase, _: &str) {}
    fn on_bytes(&self, _: u64, _: u64) {}
    fn on_error(&self, _: &UpdaterError) {}
}

/// Format the release server ships. We support `tar.gz`, `zip`, and
/// `raw` (single executable or directory tree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleFormat {
    TarGz,
    Zip,
    Raw,
}

impl BundleFormat {
    pub fn from_str(s: &str) -> Self {
        match s {
            "zip" => BundleFormat::Zip,
            "raw" => BundleFormat::Raw,
            _ => BundleFormat::TarGz,
        }
    }
}

/// Path to the directory holding the staged-but-not-yet-active
/// bundle. Created on demand by [`download_bundle`].
pub fn stage_dir(app_dir: &Path) -> PathBuf {
    app_dir.join(".next-build")
}

/// Download the bundle from `manifest.signed_url` into
/// `<app_dir>/.next-build/bundle`. Streams the response body in
/// 64 KiB chunks; for each chunk the SHA-256 is updated and the
/// `sink.on_bytes` callback fires with cumulative progress.
///
/// Returns the final SHA-256 hex digest and the total bytes
/// downloaded (so the caller can compare to the manifest's expected
/// `size_bytes`).
pub async fn download_bundle(
    manifest: &UpdateManifest,
    app_dir: &Path,
    proxy: &ferrum_net::ProxyClient,
    sink: &dyn ProgressSink,
) -> Result<(String, u64), UpdaterError> {
    let dir = stage_dir(app_dir);
    std::fs::create_dir_all(&dir).map_err(|e| UpdaterError::Staging(e.to_string()))?;
    let dest = dir.join("bundle");
    // Truncate any prior partial.
    let _ = std::fs::remove_file(&dest);

    sink.on_phase(
        crate::manifest::UpdatePhase::Downloading,
        &format!("GET {}", manifest.signed_url),
    );

    let resp = proxy
        .get(&manifest.signed_url)
        .map_err(|e| UpdaterError::Download(e.to_string()))?
        .send()
        .await
        .map_err(|e| UpdaterError::Download(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(UpdaterError::Http(resp.status().as_u16()));
    }
    let total = resp.content_length().unwrap_or(manifest.size_bytes);
    sink.on_bytes(0, total);

    let mut hasher = Sha256::new();
    let mut file = tokio::fs::File::create(&dest)
        .await
        .map_err(|e| UpdaterError::Io(e.to_string()))?;
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| UpdaterError::Download(e.to_string()))?;
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|e| UpdaterError::Io(e.to_string()))?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        sink.on_bytes(downloaded, total);
    }
    tokio::io::AsyncWriteExt::shutdown(&mut file)
        .await
        .map_err(|e| UpdaterError::Io(e.to_string()))?;
    let digest = hex::encode(hasher.finalize());

    sink.on_phase(crate::manifest::UpdatePhase::Verifying, "sha256");

    if downloaded != manifest.size_bytes {
        return Err(UpdaterError::SizeMismatch {
            expected: manifest.size_bytes,
            actual: downloaded,
        });
    }
    if !digest.eq_ignore_ascii_case(&manifest.sha256) {
        let _ = std::fs::remove_file(&dest);
        return Err(UpdaterError::ChecksumMismatch {
            expected: manifest.sha256.clone(),
            actual: digest,
        });
    }
    Ok((digest, downloaded))
}

/// Promote the staged bundle to the live app directory. The actual
/// layout depends on the bundle format:
/// - `Raw`: rename `.next-build/bundle` → `current/bundle` and
///   overwrite the existing `current/bundle`.
/// - `TarGz` / `Zip`: extract on top of `current/`.
///
/// The previous `current/` is moved to `.previous-build/` so a
/// rollback is always possible until the new build calls
/// [`crate::rollback::RollbackRegistry::mark_good`].
pub async fn apply_update(
    manifest: &UpdateManifest,
    app_dir: &Path,
    sink: &dyn ProgressSink,
) -> Result<UpdateApplyOutcome, UpdaterError> {
    let current = app_dir.join("current");
    let next = stage_dir(app_dir);
    let previous = app_dir.join(".previous-build");
    sink.on_phase(crate::manifest::UpdatePhase::Swapping, "atomic rename");

    // Step 1: move current → previous (best-effort if missing).
    if current.exists() {
        // Ensure parent exists.
        if let Some(p) = previous.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if previous.exists() {
            let _ = std::fs::remove_dir_all(&previous);
        }
        std::fs::rename(&current, &previous)
            .map_err(|e| UpdaterError::Swap(format!("current → previous: {e}")))?;
    }
    // Step 2: rename .next-build → current.
    std::fs::rename(&next, &current).map_err(|e| UpdaterError::Swap(format!("next → current: {e}")))?;
    // Step 3: if the bundle is tar.gz / zip, extract on top.
    let fmt = manifest
        .platforms
        .first()
        .map(|p| BundleFormat::from_str(&p.format))
        .unwrap_or(BundleFormat::Raw);
    let bundle_path = current.join("bundle");
    if bundle_path.exists() {
        match fmt {
            BundleFormat::Raw => {
                // `bundle` *is* the payload; no extraction needed.
            }
            BundleFormat::TarGz => {
                extract_tar_gz(&bundle_path, &current).await?;
            }
            BundleFormat::Zip => {
                extract_zip(&bundle_path, &current).await?;
            }
        }
    }
    sink.on_phase(
        crate::manifest::UpdatePhase::WaitingForRestart,
        "staged; restart to activate",
    );
    Ok(UpdateApplyOutcome {
        previous: if previous.exists() {
            Some(previous)
        } else {
            None
        },
        current: current.clone(),
    })
}

#[derive(Debug, Clone)]
pub struct UpdateApplyOutcome {
    pub previous: Option<PathBuf>,
    pub current: PathBuf,
}

async fn extract_tar_gz(
    bundle: &Path,
    dest: &Path,
) -> Result<(), UpdaterError> {
    // We don't pull in a full tarball reader by default — the
    // standard `flate2` + manual deflate covers gzip-only, and the
    // `tar` crate is one line away. For the framework's first
    // release we leave this as a stub that returns an explicit
    // error; concrete apps can plug in their own extractor.
    let _ = (bundle, dest);
    Err(UpdaterError::Staging(
        "tar.gz extraction not bundled; provide your own extractor or use format=raw".into(),
    ))
}

async fn extract_zip(bundle: &Path, dest: &Path) -> Result<(), UpdaterError> {
    let _ = (bundle, dest);
    Err(UpdaterError::Staging(
        "zip extraction not bundled; provide your own extractor or use format=raw".into(),
    ))
}

/// Reverse the most recent [`apply_update`]: move `current` back to
/// `.next-build`, and `.previous-build` back to `current`. Returns
/// `Ok(())` on success, `Err` if either side is missing.
pub async fn rollback(app_dir: &Path) -> Result<(), UpdaterError> {
    let current = app_dir.join("current");
    let next = stage_dir(app_dir);
    let previous = app_dir.join(".previous-build");
    if !previous.exists() {
        return Err(UpdaterError::Swap("no previous build to roll back to".into()));
    }
    if current.exists() {
        let _ = std::fs::remove_dir_all(&next);
        std::fs::rename(&current, &next)
            .map_err(|e| UpdaterError::Swap(format!("current → next: {e}")))?;
    }
    std::fs::rename(&previous, &current)
        .map_err(|e| UpdaterError::Swap(format!("previous → current: {e}")))?;
    Ok(())
}

/// Best-effort cleanup of the staged-but-not-applied build directory.
/// Called on apply-failure to remove a half-finished bundle from
/// disk so the next `apply_update` starts clean. Errors are swallowed
/// — staging dir may legitimately not exist (first ever apply, or
/// already cleaned by a successful apply). P-19.
pub fn cleanup_staging(app_dir: &Path) {
    let next = stage_dir(app_dir);
    if next.exists() {
        if let Err(e) = std::fs::remove_dir_all(&next) {
            eprintln!("[updater] failed to remove staged dir '{}': {e}", next.display());
        }
    }
}

/// Promote the staged bundle AND register the pending boot with the
/// rollback registry.
///
/// This is the high-level "the new build is going to be active after
/// the next (or immediate) restart" entry point. It (1) calls
/// [`apply_update`] to do the actual file swap, and (2) records the
/// new build as the "pending boot" in [`crate::rollback::RollbackRegistry`]
/// so a crashloop can trigger an automatic revert. P-19.
///
/// Callers that *don't* use the rollback registry can keep calling
/// [`apply_update`] directly.
pub async fn apply_update_with_rollback_handshake(
    manifest: &UpdateManifest,
    app_dir: &Path,
    sink: &dyn ProgressSink,
) -> Result<UpdateApplyOutcome, UpdaterError> {
    let outcome = apply_update(manifest, app_dir, sink).await?;

    // Record the pending boot. The previous build's `.previous-build/`
    // is now in place; if the new build never calls `mark_good()` the
    // watchdog / next-launch logic will call `perform_rollback` and
    // restore it.
    let (_, _registry) =
        crate::rollback::RollbackRegistry::open(app_dir, &manifest.version);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_dir_is_well_known() {
        let app = PathBuf::from("/opt/myapp");
        assert_eq!(stage_dir(&app), app.join(".next-build"));
    }

    #[test]
    fn bundle_format_from_str_is_robust() {
        assert_eq!(BundleFormat::from_str("tar.gz"), BundleFormat::TarGz);
        assert_eq!(BundleFormat::from_str("zip"), BundleFormat::Zip);
        assert_eq!(BundleFormat::from_str("raw"), BundleFormat::Raw);
        assert_eq!(BundleFormat::from_str("garbage"), BundleFormat::TarGz);
    }

    #[test]
    fn null_sink_compiles_and_does_nothing() {
        let s = NullSink;
        s.on_phase(crate::manifest::UpdatePhase::Downloading, "");
        s.on_bytes(0, 0);
        s.on_error(&UpdaterError::Disabled);
    }
}