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

use crate::UpdaterError;
use crate::manifest::UpdateManifest;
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
    std::fs::rename(&next, &current)
        .map_err(|e| UpdaterError::Swap(format!("next → current: {e}")))?;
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

async fn extract_tar_gz(bundle: &Path, dest: &Path) -> Result<(), UpdaterError> {
    let file = std::fs::File::open(bundle)
        .map_err(|e| UpdaterError::Staging(format!("tar.gz open: {}", e)))?;
    let tar = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(tar);

    for entry in archive
        .entries()
        .map_err(|e| UpdaterError::Staging(format!("tar entries: {}", e)))?
    {
        let mut entry = entry.map_err(|e| UpdaterError::Staging(format!("tar entry: {}", e)))?;

        let raw_path_bytes = entry.path_bytes();
        let raw_path_str = String::from_utf8_lossy(&raw_path_bytes);
        println!("raw_path_str: {}", raw_path_str);

        if raw_path_str.contains("..") || raw_path_str.starts_with('/') {
            return Err(UpdaterError::Staging(
                "zip-slip path traversal attempt in tar.gz".into(),
            ));
        }

        entry
            .unpack_in(dest)
            .map_err(|e| UpdaterError::Staging(format!("tar unpack_in: {}", e)))?;
    }
    Ok(())
}

async fn extract_zip(bundle: &Path, dest: &Path) -> Result<(), UpdaterError> {
    let file = std::fs::File::open(bundle)
        .map_err(|e| UpdaterError::Staging(format!("zip open: {}", e)))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| UpdaterError::Staging(format!("zip archive: {}", e)))?;

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| UpdaterError::Staging(format!("zip index {}: {}", i, e)))?;
        let outpath = match file.enclosed_name() {
            Some(path) => path.to_owned(),
            None => {
                return Err(UpdaterError::Staging(
                    "zip-slip path traversal attempt in zip".into(),
                ));
            }
        };

        if outpath.is_absolute()
            || outpath
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(UpdaterError::Staging(
                "zip-slip path traversal attempt in zip".into(),
            ));
        }

        let outpath = dest.join(outpath);

        if file.name().ends_with('/') {
            std::fs::create_dir_all(&outpath)
                .map_err(|e| UpdaterError::Staging(format!("zip create_dir: {}", e)))?;
        } else {
            if let Some(p) = outpath.parent() {
                if !p.exists() {
                    std::fs::create_dir_all(&p)
                        .map_err(|e| UpdaterError::Staging(format!("zip parent dir: {}", e)))?;
                }
            }
            let mut outfile = std::fs::File::create(&outpath)
                .map_err(|e| UpdaterError::Staging(format!("zip create_file: {}", e)))?;
            std::io::copy(&mut file, &mut outfile)
                .map_err(|e| UpdaterError::Staging(format!("zip copy: {}", e)))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = file.unix_mode() {
                std::fs::set_permissions(&outpath, std::fs::Permissions::from_mode(mode))
                    .map_err(|e| UpdaterError::Staging(format!("zip chmod: {}", e)))?;
            }
        }
    }
    Ok(())
}

/// Reverse the most recent [`apply_update`]: move `current` back to
/// `.next-build`, and `.previous-build` back to `current`. Returns
/// `Ok(())` on success, `Err` if either side is missing.
pub async fn rollback(app_dir: &Path) -> Result<(), UpdaterError> {
    let current = app_dir.join("current");
    let next = stage_dir(app_dir);
    let previous = app_dir.join(".previous-build");
    if !previous.exists() {
        return Err(UpdaterError::Swap(
            "no previous build to roll back to".into(),
        ));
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
            eprintln!(
                "[updater] failed to remove staged dir '{}': {e}",
                next.display()
            );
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
    let (_, _registry) = crate::rollback::RollbackRegistry::open(app_dir, &manifest.version);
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

    #[tokio::test]
    async fn test_extract_tar_gz_valid_and_slip() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::fs;
        use std::io::Write;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let archive_path = dir.path().join("test.tar.gz");
        let extract_path = dir.path().join("extract");
        fs::create_dir(&extract_path).unwrap();

        let tar_gz = fs::File::create(&archive_path).unwrap();
        let mut encoder = GzEncoder::new(tar_gz, Compression::default());

        // File 1: valid/script.sh
        let mut header1 = tar::Header::new_gnu();
        header1.set_size(11);
        header1.set_mode(0o755);
        header1.set_path("valid/script.sh").unwrap();
        header1.set_cksum();
        encoder.write_all(header1.as_bytes()).unwrap();
        encoder.write_all(b"hello world").unwrap();
        let pad = [0u8; 512];
        encoder.write_all(&pad[0..512 - 11]).unwrap();

        // File 2: ../escape.txt
        let mut header2 = tar::Header::new_gnu();
        header2.set_size(5);
        header2.set_mode(0o644);

        let mut raw_header = header2.as_bytes().clone();
        let slip_path = b"../escape.txt\0";
        raw_header[0..slip_path.len()].copy_from_slice(slip_path);

        let mut cksum = 0;
        for (i, b) in raw_header.iter().enumerate() {
            if i >= 148 && i < 156 {
                cksum += 32;
            } else {
                cksum += *b as u32;
            }
        }
        let cksum_str = format!("{:06o}\0 ", cksum);
        raw_header[148..148 + 8].copy_from_slice(cksum_str.as_bytes());

        encoder.write_all(&raw_header).unwrap();
        encoder.write_all(b"haxor").unwrap();
        encoder.write_all(&pad[0..512 - 5]).unwrap();

        // EOF blocks
        encoder.write_all(&[0u8; 1024]).unwrap();
        encoder.finish().unwrap();

        let res = extract_tar_gz(&archive_path, &extract_path).await;
        assert!(res.is_err(), "should reject path traversal");
        let err_msg = res.unwrap_err().to_string();
        assert!(err_msg.contains("zip-slip path traversal attempt in tar.gz"));
    }

    #[tokio::test]
    async fn test_extract_zip_valid_and_slip() {
        use std::fs;
        use std::io::Write;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let archive_path = dir.path().join("test.zip");
        let extract_path = dir.path().join("extract");
        fs::create_dir(&extract_path).unwrap();

        let file = fs::File::create(&archive_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);

        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("valid/script.sh", options).unwrap();
        zip.write_all(b"hello world").unwrap();

        let options2 = zip::write::SimpleFileOptions::default();
        zip.start_file("../escape.txt", options2).unwrap();
        zip.write_all(b"haxor").unwrap();

        zip.finish().unwrap();

        let res = extract_zip(&archive_path, &extract_path).await;
        assert!(res.is_err(), "should reject path traversal");
        let err_msg = res.unwrap_err().to_string();
        assert!(err_msg.contains("zip-slip path traversal attempt in zip"));
    }

    #[tokio::test]
    async fn test_extract_tar_gz_valid_only() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::fs;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let archive_path = dir.path().join("test.tar.gz");
        let extract_path = dir.path().join("extract");
        fs::create_dir(&extract_path).unwrap();

        let tar_gz = fs::File::create(&archive_path).unwrap();
        let enc = GzEncoder::new(tar_gz, Compression::default());
        let mut tar = tar::Builder::new(enc);

        let mut header = tar::Header::new_gnu();
        header.set_size(11);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "valid/script.sh", b"hello world".as_ref())
            .unwrap();

        tar.into_inner().unwrap().finish().unwrap();

        extract_tar_gz(&archive_path, &extract_path).await.unwrap();
        let content = fs::read_to_string(extract_path.join("valid/script.sh")).unwrap();
        assert_eq!(content, "hello world");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(extract_path.join("valid/script.sh")).unwrap();
            assert_eq!(
                meta.permissions().mode() & 0o111,
                0o111,
                "executable bit preserved"
            );
        }
    }
}
