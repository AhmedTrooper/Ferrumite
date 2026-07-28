//! Abstracts OS-specific process control to enable uniform cross-platform signal delivery and descendant discovery.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{collect_descendants, is_alive, send_signal};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{collect_descendants, is_alive, send_signal};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{collect_descendants, is_alive, send_signal};
