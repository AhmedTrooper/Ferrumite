//! Window geometry state persistence and restoration logic (P-31).
//!
//! Provides data structures for window size, position, and maximized state,
//! persistence to `$APP_DATA/window-state.json`, and monitor clamping logic
//! to ensure windows are never restored off-screen or on disconnected displays.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Bounding rectangle for a physical display monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl MonitorRect {
    /// Returns true if the physical point `(px, py)` falls within this monitor's bounds.
    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && px < self.x + self.width as i32
            && py >= self.y
            && py < self.y + self.height as i32
    }
}

/// Saved window geometry (position, size, maximized status).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Compute the standard `$APP_DATA` directory for Ferrumite applications.
/// Overridden by `FERRUM_APP_DATA` if set.
pub fn app_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FERRUM_APP_DATA") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("ferrumite");
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join("Library/Application Support/ferrumite");
            }
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("ferrumite");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".local/share/ferrumite");
            }
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".ferrumite")
}

/// Full path to `$APP_DATA/window-state.json`.
pub fn window_state_file_path() -> PathBuf {
    app_data_dir().join("window-state.json")
}

/// Load per-label window geometries from disk.
pub fn load_window_states(path: &Path) -> HashMap<String, WindowGeometry> {
    if let Ok(bytes) = fs::read(path) {
        if let Ok(states) = serde_json::from_slice::<HashMap<String, WindowGeometry>>(&bytes) {
            return states;
        }
    }
    HashMap::new()
}

/// Write per-label window geometries to disk.
pub fn save_window_states(
    path: &Path,
    states: &HashMap<String, WindowGeometry>,
) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = serde_json::to_vec_pretty(states)?;
    fs::write(path, body)
}

/// Clamps window geometry to visible monitor bounds.
///
/// Rules:
/// 1. If `monitors` is empty, returns `saved` as-is.
/// 2. If `saved` position `(x, y)` lies inside a visible monitor, ensures width/height
///    fit inside that monitor and clamps `(x, y)` so the window title bar is visible.
/// 3. If `saved` position lies outside all active monitors (e.g. disconnected monitor
///    or off-screen coordinates), centers the window on `primary` (or the first monitor).
pub fn clamp_geometry_to_monitors(
    saved: &WindowGeometry,
    monitors: &[MonitorRect],
    primary: Option<MonitorRect>,
) -> WindowGeometry {
    if monitors.is_empty() {
        return saved.clone();
    }

    let min_w = 100u32;
    let min_h = 100u32;

    let target_mon = monitors
        .iter()
        .find(|m| m.contains_point(saved.x, saved.y))
        .copied();

    let mon = match target_mon {
        Some(m) => m,
        None => primary.unwrap_or(monitors[0]),
    };

    let clamped_w = saved.width.min(mon.width).max(min_w);
    let clamped_h = saved.height.min(mon.height).max(min_h);

    if target_mon.is_some() {
        let max_x = (mon.x + mon.width as i32 - clamped_w as i32).max(mon.x);
        let max_y = (mon.y + mon.height as i32 - clamped_h as i32).max(mon.y);
        let clamped_x = saved.x.clamp(mon.x, max_x);
        let clamped_y = saved.y.clamp(mon.y, max_y);
        WindowGeometry {
            x: clamped_x,
            y: clamped_y,
            width: clamped_w,
            height: clamped_h,
            maximized: saved.maximized,
        }
    } else {
        let center_x = mon.x + (mon.width as i32 - clamped_w as i32) / 2;
        let center_y = mon.y + (mon.height as i32 - clamped_h as i32) / 2;
        WindowGeometry {
            x: center_x,
            y: center_y,
            width: clamped_w,
            height: clamped_h,
            maximized: saved.maximized,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_geometry_serialization_round_trip() {
        let mut states = HashMap::new();
        states.insert(
            "main".to_string(),
            WindowGeometry {
                x: 100,
                y: 150,
                width: 1024,
                height: 768,
                maximized: true,
            },
        );

        let serialized = serde_json::to_string_pretty(&states).unwrap();
        let deserialized: HashMap<String, WindowGeometry> =
            serde_json::from_str(&serialized).unwrap();

        assert_eq!(states, deserialized);
    }

    #[test]
    fn test_clamp_geometry_normal() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let saved = WindowGeometry {
            x: 100,
            y: 100,
            width: 800,
            height: 600,
            maximized: false,
        };

        let clamped = clamp_geometry_to_monitors(&saved, &[primary], Some(primary));
        assert_eq!(clamped, saved);
    }

    #[test]
    fn test_clamp_geometry_offscreen_centered_on_primary() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let saved = WindowGeometry {
            x: 5000,
            y: 5000,
            width: 800,
            height: 600,
            maximized: false,
        };

        let clamped = clamp_geometry_to_monitors(&saved, &[primary], Some(primary));
        assert_eq!(clamped.width, 800);
        assert_eq!(clamped.height, 600);
        assert_eq!(clamped.x, (1920 - 800) / 2);
        assert_eq!(clamped.y, (1080 - 600) / 2);
    }

    #[test]
    fn test_clamp_geometry_disconnected_secondary_monitor() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Previously saved on a secondary monitor at x=2000, y=100
        let saved = WindowGeometry {
            x: 2000,
            y: 100,
            width: 1000,
            height: 700,
            maximized: false,
        };

        // Now secondary monitor is disconnected (monitors slice only has primary)
        let clamped = clamp_geometry_to_monitors(&saved, &[primary], Some(primary));
        assert_eq!(clamped.x, (1920 - 1000) / 2);
        assert_eq!(clamped.y, (1080 - 700) / 2);
    }

    #[test]
    fn test_clamp_geometry_oversized_window() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let saved = WindowGeometry {
            x: 10,
            y: 10,
            width: 2500,
            height: 1500,
            maximized: false,
        };

        let clamped = clamp_geometry_to_monitors(&saved, &[primary], Some(primary));
        assert_eq!(clamped.width, 1920);
        assert_eq!(clamped.height, 1080);
        assert_eq!(clamped.x, 0);
        assert_eq!(clamped.y, 0);
    }

    #[test]
    fn test_save_and_load_window_states_file() {
        let dir = std::env::temp_dir().join("ferrum_test_window_state_io");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("window-state.json");

        let mut states = HashMap::new();
        states.insert(
            "main".to_string(),
            WindowGeometry {
                x: 50,
                y: 50,
                width: 900,
                height: 600,
                maximized: false,
            },
        );

        save_window_states(&path, &states).unwrap();
        let loaded = load_window_states(&path);
        assert_eq!(states, loaded);

        let _ = fs::remove_dir_all(&dir);
    }
}
