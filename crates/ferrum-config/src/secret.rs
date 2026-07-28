//! OS keyring-backed secret store.
//!
//! On macOS, secrets go through the **Keychain**; on Windows, the
//! **Credential Manager**; on Linux, the **Secret Service** over D-Bus
//! (which fronts KWallet / GNOME Keyring / libsecret). The backend is
//! supplied by the [`keyring`] crate.
//!
//! The store is namespaced by a `service` identifier (e.g. the app
//! bundle id) so different apps on the same machine can't read each
//! other's secrets.

use std::sync::Arc;

use crate::error::{SecretError, SecretResult};

/// Cross-platform OS-keyring-backed secret store.
///
/// `service` should be a stable identifier for the app — typically the
/// reverse-DNS bundle id (`com.example.myapp`). Different services are
/// invisible to each other.
pub struct SecretStore {
    service: String,
}

impl SecretStore {
    /// Create a new store namespaced under `service`.
    pub fn new(service: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            service: service.into(),
        })
    }

    /// Read a secret. Returns `Err(SecretError::NotFound)` when the key
    /// isn't present.
    pub fn get(&self, key: &str) -> SecretResult<String> {
        let entry = keyring::Entry::new(&self.service, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        match entry.get_password() {
            Ok(s) => Ok(s),
            Err(keyring::Error::NoEntry) => Err(SecretError::NotFound(key.into())),
            Err(e) => Err(SecretError::Backend(e.to_string())),
        }
    }

    /// Write a secret, replacing any existing value under `key`.
    pub fn set(&self, key: &str, value: &str) -> SecretResult<()> {
        let entry = keyring::Entry::new(&self.service, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        entry
            .set_password(value)
            .map_err(|e| SecretError::Backend(e.to_string()))
    }

    /// Delete a secret. Returns `Err(SecretError::NotFound)` when the
    /// key isn't present.
    pub fn delete(&self, key: &str) -> SecretResult<()> {
        let entry = keyring::Entry::new(&self.service, key)
            .map_err(|e| SecretError::Backend(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Err(SecretError::NotFound(key.into())),
            Err(e) => Err(SecretError::Backend(e.to_string())),
        }
    }

    /// Service identifier this store is namespaced under.
    pub fn service(&self) -> &str {
        &self.service
    }
}
