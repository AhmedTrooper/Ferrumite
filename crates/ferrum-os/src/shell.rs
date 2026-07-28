//! Shell service for cross-platform OS handoff (open URL, open path, show in folder).

use std::path::Path;
use std::sync::Arc;

use crate::config::OsServiceConfig;
use crate::error::{OsError, OsResult};

pub struct ShellService {
    _config: Arc<OsServiceConfig>,
}

impl ShellService {
    pub fn new(config: Arc<OsServiceConfig>) -> Self {
        Self { _config: config }
    }

    /// Open a URL (e.g. `https://example.com` or `mailto:user@example.com`) using the default OS application.
    pub fn open_url(&self, url: &str) -> OsResult<()> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return Err(OsError::InvalidArgument("URL cannot be empty".into()));
        }
        open::that(trimmed)
            .map_err(|e| OsError::Backend(format!("failed to open URL '{trimmed}': {e}")))?;
        Ok(())
    }

    /// Open a local path using the default OS application.
    pub fn open_path(&self, path: &Path) -> OsResult<()> {
        if !path.exists() {
            return Err(OsError::InvalidArgument(format!(
                "path does not exist: {}",
                path.display()
            )));
        }
        open::that(path).map_err(|e| {
            OsError::Backend(format!("failed to open path '{}': {e}", path.display()))
        })?;
        Ok(())
    }

    /// Reveal a local path in the native file manager (macOS Finder, Windows Explorer, Linux file manager).
    pub fn show_in_folder(&self, path: &Path) -> OsResult<()> {
        if !path.exists() {
            return Err(OsError::InvalidArgument(format!(
                "path does not exist: {}",
                path.display()
            )));
        }

        #[cfg(target_os = "macos")]
        {
            let status = std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .status()
                .map_err(|e| OsError::Backend(format!("failed to launch 'open -R': {e}")))?;
            if !status.success() {
                return Err(OsError::Backend(format!(
                    "macOS 'open -R' exited with code {:?}",
                    status.code()
                )));
            }
            return Ok(());
        }

        #[cfg(target_os = "windows")]
        {
            let path_str = path.display().to_string();
            let status = std::process::Command::new("explorer")
                .arg(format!("/select,\"{path_str}\""))
                .status()
                .map_err(|e| OsError::Backend(format!("failed to launch 'explorer': {e}")))?;
            if !status.success() {
                return Err(OsError::Backend(format!(
                    "Windows 'explorer' exited with code {:?}",
                    status.code()
                )));
            }
            return Ok(());
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let target_dir = if path.is_file() {
                path.parent().unwrap_or(path)
            } else {
                path
            };
            open::that(target_dir).map_err(|e| {
                OsError::Backend(format!(
                    "failed to open folder '{}': {e}",
                    target_dir.display()
                ))
            })?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_open_url_empty() {
        let config = Arc::new(OsServiceConfig::from_env());
        let service = ShellService::new(config);
        assert!(service.open_url("").is_err());
        assert!(service.open_url("   ").is_err());
    }

    #[test]
    fn test_open_path_nonexistent() {
        let config = Arc::new(OsServiceConfig::from_env());
        let service = ShellService::new(config);
        let path = Path::new("/nonexistent_path_ferrum_test_12345");
        assert!(service.open_path(path).is_err());
        assert!(service.show_in_folder(path).is_err());
    }
}
