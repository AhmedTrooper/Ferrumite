//! Tunable configuration for the OS-bridge layer.
//!
//! All limits and defaults live here so callers can override them
//! explicitly. [`OsServiceConfig::from_env`] is the final fallback —
//! environment variables (`FERRUM_OS_CLIPBOARD_MAX_BYTES`,
//! `FERRUM_OS_CLIPBOARD_MAX_PIXELS`, `FERRUM_OS_NOTIFICATION_TIMEOUT_MS`,
//! `FERRUM_OS_DIALOG_TITLE`) are only consulted when no explicit config
//! was passed to [`crate::OsServices::new`].

/// Default maximum clipboard image byte size (32 MiB).
pub const DEFAULT_CLIPBOARD_IMAGE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Default maximum clipboard image resolution in pixels (64 megapixels).
pub const DEFAULT_CLIPBOARD_IMAGE_MAX_PIXELS: u64 = 64_000_000;
/// Default notification timeout when the caller doesn't supply one.
pub const DEFAULT_NOTIFICATION_TIMEOUT_MS: u32 = 10_000;
/// Default fallback dialog title when the caller doesn't supply one.
pub const DEFAULT_DIALOG_TITLE: &str = "Ferrumite";
/// Default byte size above which clipboard image operations emit a
/// `tracing::warn!` (but still succeed).
pub const DEFAULT_CLIPBOARD_IMAGE_WARNING_BYTES: usize = 16 * 1024 * 1024;

/// OS-bridge configuration. Construct via [`OsServiceConfig::default`]
/// or [`OsServiceConfig::from_env`] and override individual fields.
#[derive(Debug, Clone)]
pub struct OsServiceConfig {
    /// Reject clipboard images whose raw RGBA buffer exceeds this size.
    pub max_clipboard_image_bytes: usize,
    /// Reject clipboard images whose total pixel count exceeds this.
    /// Combined with the 4-byte-per-pixel factor this bounds memory use
    /// even before the byte-size cap is checked.
    pub max_clipboard_image_pixels: u64,
    /// Default `timeout_ms` applied to a [`crate::NotificationSpec`] that
    /// didn't supply one.
    pub default_notification_timeout_ms: u32,
    /// Default dialog title used when the caller didn't supply one.
    pub default_dialog_title: String,
    /// Emit a `tracing::warn!` when a clipboard image exceeds this size
    /// but still fits within `max_clipboard_image_bytes`.
    pub clipboard_image_byte_warning_threshold: usize,
}

impl Default for OsServiceConfig {
    fn default() -> Self {
        Self {
            max_clipboard_image_bytes: DEFAULT_CLIPBOARD_IMAGE_MAX_BYTES,
            max_clipboard_image_pixels: DEFAULT_CLIPBOARD_IMAGE_MAX_PIXELS,
            default_notification_timeout_ms: DEFAULT_NOTIFICATION_TIMEOUT_MS,
            default_dialog_title: DEFAULT_DIALOG_TITLE.to_string(),
            clipboard_image_byte_warning_threshold: DEFAULT_CLIPBOARD_IMAGE_WARNING_BYTES,
        }
    }
}

impl OsServiceConfig {
    /// Construct a config using environment variable overrides, falling
    /// back to the documented defaults when an env var is unset or
    /// malformed.
    ///
    /// Recognised variables:
    /// - `FERRUM_OS_CLIPBOARD_MAX_BYTES` — usize
    /// - `FERRUM_OS_CLIPBOARD_MAX_PIXELS` — u64
    /// - `FERRUM_OS_NOTIFICATION_TIMEOUT_MS` — u32
    /// - `FERRUM_OS_DIALOG_TITLE` — string
    /// - `FERRUM_OS_CLIPBOARD_WARNING_BYTES` — usize
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_MAX_BYTES") {
            if let Ok(n) = v.parse::<usize>() {
                cfg.max_clipboard_image_bytes = n;
            }
        }
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_MAX_PIXELS") {
            if let Ok(n) = v.parse::<u64>() {
                cfg.max_clipboard_image_pixels = n;
            }
        }
        if let Ok(v) = std::env::var("FERRUM_OS_NOTIFICATION_TIMEOUT_MS") {
            if let Ok(n) = v.parse::<u32>() {
                cfg.default_notification_timeout_ms = n;
            }
        }
        if let Ok(v) = std::env::var("FERRUM_OS_DIALOG_TITLE") {
            if !v.is_empty() {
                cfg.default_dialog_title = v;
            }
        }
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_WARNING_BYTES") {
            if let Ok(n) = v.parse::<usize>() {
                cfg.clipboard_image_byte_warning_threshold = n;
            }
        }
        cfg
    }
}