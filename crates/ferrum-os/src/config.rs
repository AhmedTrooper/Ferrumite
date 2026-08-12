//! Externalizes limits and defaults to allow caller overrides without hardcoding values in the bridge.

/// Caps memory usage to prevent out-of-memory errors on large clipboard data.
pub const DEFAULT_CLIPBOARD_IMAGE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Prevents allocating massive image buffers by limiting total pixel count.
pub const DEFAULT_CLIPBOARD_IMAGE_MAX_PIXELS: u64 = 64_000_000;
/// Provides a fallback duration so notifications don't persist indefinitely.
pub const DEFAULT_NOTIFICATION_TIMEOUT_MS: u32 = 10_000;
/// Ensures dialogs always have a valid title if the caller omits one.
pub const DEFAULT_DIALOG_TITLE: &str = "Ferrumite";
/// Alerts users of high memory usage before hitting the hard limit rejection.
pub const DEFAULT_CLIPBOARD_IMAGE_WARNING_BYTES: usize = 16 * 1024 * 1024;

/// Groups configurations into a single struct to simplify state management across services.
#[derive(Debug, Clone)]
pub struct OsServiceConfig {
    /// Enforces max bytes to mitigate memory exhaustion vectors.
    pub max_clipboard_image_bytes: usize,
    /// Limits total pixels to bound memory allocation before the byte-size check.
    pub max_clipboard_image_pixels: u64,
    /// Sets a safe fallback to guarantee notifications eventually dismiss.
    pub default_notification_timeout_ms: u32,
    /// Required because some native APIs mandate a non-empty dialog title.
    pub default_dialog_title: String,
    /// Triggers a warning to help debug performance without failing the operation.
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
    /// Clamp to production-safe bounds (P-31: prevent zero or absurd limits from env).
    pub fn normalized(&self) -> Self {
        let mut c = self.clone();
        c.max_clipboard_image_bytes = c.max_clipboard_image_bytes.clamp(1024, 256 * 1024 * 1024);
        c.max_clipboard_image_pixels = c.max_clipboard_image_pixels.clamp(1024, 256_000_000);
        c.default_notification_timeout_ms = c.default_notification_timeout_ms.clamp(1000, 120_000);
        c.clipboard_image_byte_warning_threshold = c
            .clipboard_image_byte_warning_threshold
            .clamp(1024, c.max_clipboard_image_bytes);
        if c.default_dialog_title.trim().is_empty() {
            c.default_dialog_title = DEFAULT_DIALOG_TITLE.to_string();
        }
        c
    }

    /// Exposes configuration via environment variables for easy overriding in deployment.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_MAX_BYTES")
            && let Ok(n) = v.parse::<usize>()
        {
            cfg.max_clipboard_image_bytes = n;
        }
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_MAX_PIXELS")
            && let Ok(n) = v.parse::<u64>()
        {
            cfg.max_clipboard_image_pixels = n;
        }
        if let Ok(v) = std::env::var("FERRUM_OS_NOTIFICATION_TIMEOUT_MS")
            && let Ok(n) = v.parse::<u32>()
        {
            cfg.default_notification_timeout_ms = n;
        }
        if let Ok(v) = std::env::var("FERRUM_OS_DIALOG_TITLE")
            && !v.is_empty()
        {
            cfg.default_dialog_title = v;
        }
        if let Ok(v) = std::env::var("FERRUM_OS_CLIPBOARD_WARNING_BYTES")
            && let Ok(n) = v.parse::<usize>()
        {
            cfg.clipboard_image_byte_warning_threshold = n;
        }
        cfg
    }
}
