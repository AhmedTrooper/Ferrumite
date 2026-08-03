//! Persists and clamps window geometry to ensure visible restoration across app restarts and monitor changes.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Represents physical monitor bounds for bounds checking and coordinate clamping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl MonitorRect {
    /// Checks if a coordinate is within the monitor's bounds to verify visibility.
    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && px < self.x + self.width as i32
            && py >= self.y
            && py < self.y + self.height as i32
    }
}

/// Defines the restorable layout state for a window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Resolves the OS-specific application data directory for storing persistent state.
pub fn app_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FERRUM_APP_DATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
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
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("ferrumite");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home).join(".local/share/ferrumite");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".ferrumite")
}

/// Constructs the absolute path to the window state file to standardize persistence location.
pub fn window_state_file_path() -> PathBuf {
    app_data_dir().join("window-state.json")
}

/// Loads saved window states into memory to allow restoration during window creation.
pub fn load_window_states(path: &Path) -> HashMap<String, WindowGeometry> {
    if let Ok(bytes) = fs::read(path)
        && let Ok(states) = serde_json::from_slice::<HashMap<String, WindowGeometry>>(&bytes)
    {
        return states;
    }
    HashMap::new()
}

/// Flushes current window geometries to disk for persistence across application runs.
pub fn save_window_states(
    path: &Path,
    states: &HashMap<String, WindowGeometry>,
) -> Result<(), std::io::Error> {
    let body = serde_json::to_vec_pretty(states)?;
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "window-state path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;

    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&body)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;

    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;

    Ok(())
}

/// Adjusts restored window geometry against active monitors to prevent windows from opening off-screen.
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

    #[test]
    fn save_window_states_atomically_replaces_existing_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("window-state.json");
        fs::write(&path, br#"{"main":{"x":0}}"#).unwrap();

        let states = HashMap::from([(
            "main".to_string(),
            WindowGeometry {
                x: 25,
                y: 30,
                width: 1024,
                height: 768,
                maximized: true,
            },
        )]);

        save_window_states(&path, &states).unwrap();

        assert_eq!(load_window_states(&path), states);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
