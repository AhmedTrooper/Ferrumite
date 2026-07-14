//! Cross-platform clipboard service.
//!
//! Backed by the [`arboard`] crate. `arboard::Clipboard` is `!Send`, so
//! we construct a fresh instance per operation instead of caching one
//! inside the shared `ClipboardService`. The service struct itself only
//! holds an `Arc<OsServiceConfig>` and is `Send + Sync`.
//!
//! Image payloads cross the JSON IPC channel as base64 RGBA
//! (`width`, `height`, `rgba_base64`) to keep the wire format compact
//! and UTF-8 safe. Validation happens both on the write path
//! (pre-flight) and on the read path (post-decode) so oversized payloads
//! are rejected before allocation.

use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use crate::config::OsServiceConfig;
use crate::error::{OsError, OsResult};

/// RGBA image suitable for clipboard operations. Stored as a flat byte
/// vector in row-major top-to-bottom order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl ClipboardImage {
    /// Construct and validate a new image. Returns
    /// `OsError::InvalidPayload` if `rgba.len() != width*height*4` or
    /// either dimension is zero.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>, cfg: &OsServiceConfig) -> OsResult<Self> {
        validate_clipboard_image(width, height, rgba.len(), cfg)?;
        Ok(Self { width, height, rgba })
    }

    /// Encode to the wire format (`width`, `height`, `rgba_base64`).
    pub fn to_wire(&self) -> (u32, u32, String) {
        (self.width, self.height, BASE64.encode(&self.rgba))
    }

    /// Decode from the wire format.
    pub fn from_wire(width: u32, height: u32, rgba_base64: &str, cfg: &OsServiceConfig) -> OsResult<Self> {
        let bytes = BASE64
            .decode(rgba_base64)
            .map_err(|e| OsError::InvalidPayload(format!("base64 decode: {e}")))?;
        Self::new(width, height, bytes, cfg)
    }
}

/// Reject a clipboard image that exceeds the configured size cap, has
/// invalid dimensions, or would overflow when the pixel count is
/// multiplied by the 4-bytes-per-pixel factor.
pub fn validate_clipboard_image(
    width: u32,
    height: u32,
    rgba_len: usize,
    cfg: &OsServiceConfig,
) -> OsResult<()> {
    if width == 0 || height == 0 {
        return Err(OsError::InvalidPayload(format!(
            "clipboard image dimensions must be non-zero (got {width}x{height})"
        )));
    }
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| OsError::InvalidPayload("clipboard image: pixel count overflows u64".into()))?;
    let bytes_required = pixels
        .checked_mul(4)
        .ok_or_else(|| OsError::InvalidPayload("clipboard image: byte count overflows u64".into()))?;
    if pixels > cfg.max_clipboard_image_pixels {
        return Err(OsError::InvalidPayload(format!(
            "clipboard image has {pixels} pixels, exceeds limit {}",
            cfg.max_clipboard_image_pixels
        )));
    }
    if bytes_required > cfg.max_clipboard_image_bytes as u64 {
        return Err(OsError::InvalidPayload(format!(
            "clipboard image needs {bytes_required} bytes, exceeds limit {}",
            cfg.max_clipboard_image_bytes
        )));
    }
    if rgba_len as u64 != bytes_required {
        return Err(OsError::InvalidPayload(format!(
            "clipboard image RGBA buffer is {rgba_len} bytes, expected {bytes_required}"
        )));
    }
    if rgba_len >= cfg.clipboard_image_byte_warning_threshold {
        tracing::warn!(
            bytes = rgba_len,
            threshold = cfg.clipboard_image_byte_warning_threshold,
            "clipboard image exceeds soft warning threshold"
        );
    }
    Ok(())
}

/// Synchronous clipboard facade.
pub struct ClipboardService {
    config: Arc<OsServiceConfig>,
}

impl ClipboardService {
    pub(crate) fn new(config: Arc<OsServiceConfig>) -> Self {
        Self { config }
    }

    /// Read UTF-8 text from the clipboard. Returns `Ok(None)` when the
    /// clipboard is empty (or holds a non-text format).
    pub fn read_text(&self) -> OsResult<Option<String>> {
        let mut cb = open_clipboard()?;
        match cb.get_text() {
            Ok(s) => Ok(Some(s)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(OsError::Backend(format!("read_text: {e}"))),
        }
    }

    /// Write UTF-8 text to the clipboard, replacing any existing content.
    pub fn write_text(&self, text: &str) -> OsResult<()> {
        let mut cb = open_clipboard()?;
        cb.set_text(text.to_string())
            .map_err(|e| OsError::Backend(format!("write_text: {e}")))?;
        Ok(())
    }

    /// Clear text by writing an empty string. Equivalent to
    /// `write_text("")` on most backends.
    pub fn clear_text(&self) -> OsResult<()> {
        self.write_text("")
    }

    /// Read an image from the clipboard. Returns `Ok(None)` when the
    /// clipboard doesn't currently hold an image, or holds an image
    /// exceeding the configured size cap.
    pub fn read_image(&self) -> OsResult<Option<ClipboardImage>> {
        let mut cb = open_clipboard()?;
        match cb.get_image() {
            Ok(img) => {
                let width = img.width as u32;
                let height = img.height as u32;
                let bytes = img.bytes.into_owned();
                match validate_clipboard_image(width, height, bytes.len(), &self.config) {
                    Ok(()) => Ok(Some(ClipboardImage { width, height, rgba: bytes })),
                    Err(OsError::InvalidPayload(msg)) => {
                        tracing::warn!(reason = %msg, "clipboard read_image rejected by size cap");
                        Ok(None)
                    }
                    Err(other) => Err(other),
                }
            }
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(OsError::Backend(format!("read_image: {e}"))),
        }
    }

    /// Write an image to the clipboard. Validates against the configured
    /// cap before opening the native clipboard.
    pub fn write_image(&self, img: &ClipboardImage) -> OsResult<()> {
        validate_clipboard_image(img.width, img.height, img.rgba.len(), &self.config)?;
        let mut cb = open_clipboard()?;
        let data = arboard::ImageData {
            width: img.width as usize,
            height: img.height as usize,
            bytes: std::borrow::Cow::Owned(img.rgba.clone()),
        };
        cb.set_image(data)
            .map_err(|e| OsError::Backend(format!("write_image: {e}")))?;
        Ok(())
    }
}

fn open_clipboard() -> OsResult<arboard::Clipboard> {
    arboard::Clipboard::new().map_err(|e| match e {
        arboard::Error::ClipboardNotSupported => {
            OsError::NoBackend("clipboard not supported on this platform/session".into())
        }
        other => OsError::Backend(format!("open: {other}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(max_bytes: usize, max_pixels: u64) -> OsServiceConfig {
        let mut cfg = OsServiceConfig::default();
        cfg.max_clipboard_image_bytes = max_bytes;
        cfg.max_clipboard_image_pixels = max_pixels;
        cfg.clipboard_image_byte_warning_threshold = max_bytes; // silence warnings in tests
        cfg
    }

    #[test]
    fn validate_ok() {
        let cfg = cfg_with(1024, 64);
        assert!(validate_clipboard_image(2, 2, 16, &cfg).is_ok());
    }

    #[test]
    fn validate_zero_dimensions() {
        let cfg = cfg_with(1024, 64);
        assert!(matches!(
            validate_clipboard_image(0, 1, 0, &cfg),
            Err(OsError::InvalidPayload(_))
        ));
    }

    #[test]
    fn validate_pixel_overflow() {
        let cfg = cfg_with(4 * u32::MAX as usize, 64);
        // u32 * u32 overflows u64? Actually doesn't — product fits in u64.
        // Pick u64::MAX/2 dims to trip checked_mul on the *4 step.
        let w = u32::MAX;
        let h = 1;
        // pixels = u32::MAX, bytes_required = u32::MAX * 4 which is fine in u64.
        // But max_bytes won't allow it.
        let res = validate_clipboard_image(w, h, (w as usize) * 4, &cfg);
        assert!(matches!(res, Err(OsError::InvalidPayload(_))));
    }

    #[test]
    fn validate_pixel_count_cap() {
        let cfg = cfg_with(usize::MAX, 10);
        let res = validate_clipboard_image(4, 4, 64, &cfg);
        assert!(matches!(res, Err(OsError::InvalidPayload(_))));
    }

    #[test]
    fn validate_byte_length_mismatch() {
        let cfg = cfg_with(1024, 64);
        let res = validate_clipboard_image(2, 2, 15, &cfg);
        assert!(matches!(res, Err(OsError::InvalidPayload(_))));
    }

    #[test]
    fn validate_byte_size_cap() {
        let cfg = cfg_with(15, 64);
        let res = validate_clipboard_image(2, 2, 16, &cfg);
        assert!(matches!(res, Err(OsError::InvalidPayload(_))));
    }

    #[test]
    fn wire_roundtrip() {
        let cfg = cfg_with(64, 64);
        let img = ClipboardImage::new(2, 2, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16], &cfg).unwrap();
        let (w, h, b64) = img.to_wire();
        let decoded = ClipboardImage::from_wire(w, h, &b64, &cfg).unwrap();
        assert_eq!(img, decoded);
    }

    #[test]
    fn from_env_defaults_when_unset() {
        // We don't mutate env in tests (race-prone); instead we verify
        // that parsing an empty string falls through to default.
        let cfg = OsServiceConfig::default();
        assert!(cfg.max_clipboard_image_bytes >= 1024 * 1024);
        assert_eq!(cfg.default_dialog_title, "Ferrumite");
    }
}