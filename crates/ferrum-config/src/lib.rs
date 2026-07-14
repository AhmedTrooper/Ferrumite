// Ferrum-config: persistent app configuration and OS-backed secret store.
//
// Public surface:
//
//   - [`ConfigStore`]    — typed, scoped, file-backed application config with
//                          live-reload from disk.
//   - [`SecretStore`]    — cross-platform OS keyring-backed secret store
//                          (macOS Keychain, Windows Credential Manager,
//                          Linux libsecret / KWallet via secret-service D-Bus
//                          with a plaintext fallback when neither is
//                          available, gated behind a runtime warning).
//   - [`Scope`]          — hierarchical scope identifier (Window / App /
//                          Global). Higher-priority scopes shadow lower.
//
// Both stores are framework-agnostic — the rest of Ferrumite wires them
// through the IPC router and JS shim, but they can also be used directly
// from Rust.

pub mod error;
pub mod scope;
pub mod store;
pub mod secret;

pub use error::{ConfigError, ConfigResult, SecretError, SecretResult};
pub use scope::Scope;
pub use store::{ConfigChangeOrigin, ConfigStore, ConfigValue, ConfigChange};
pub use secret::SecretStore;