//! Aggregate container for the three OS bridge services.

use std::sync::Arc;

use crate::clipboard::ClipboardService;
use crate::config::OsServiceConfig;
use crate::dialogs::DialogService;
use crate::notifications::NotificationService;
use crate::shell::ShellService;

/// Shared OS services. Construct once during
/// [`FerrumEngineCore::bootstrap`](https://docs.rs/ferrum-core/) and
/// keep behind an `Arc` so Rust API callers and JS invoke handlers share
/// the same configuration and notification event channel.
pub struct OsServices {
    pub notifications: Arc<NotificationService>,
    pub dialogs: Arc<DialogService>,
    pub clipboard: Arc<ClipboardService>,
    pub shell: Arc<ShellService>,
    pub config: Arc<OsServiceConfig>,
}

impl OsServices {
    /// Construct from an explicit config. This is the preferred path
    /// for applications that want deterministic limits / defaults.
    pub fn new(config: OsServiceConfig) -> Self {
        let config = Arc::new(config);
        Self {
            notifications: NotificationService::new(Arc::clone(&config)),
            dialogs: Arc::new(DialogService::new(Arc::clone(&config))),
            clipboard: Arc::new(ClipboardService::new(Arc::clone(&config))),
            shell: Arc::new(ShellService::new(Arc::clone(&config))),
            config,
        }
    }

    /// Construct using environment-variable overrides as a final
    /// fallback. See [`OsServiceConfig::from_env`] for the recognized
    /// variables.
    pub fn from_env() -> Self {
        Self::new(OsServiceConfig::from_env())
    }
}
