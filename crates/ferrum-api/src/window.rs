use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use winit::window::Window;

pub struct WindowBuilder {
    pub(crate) label: String,
    title: String,
    width: f64,
    height: f64,
    resizable: bool,
}

impl WindowBuilder {
    pub fn new() -> Self {
        Self {
            label: "main".to_string(),
            title: "Ferrumite App".to_string(),
            width: 800.0,
            height: 600.0,
            resizable: true,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn inner_size(mut self, width: f64, height: f64) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Read-only accessors for the configured values. Used internally
    /// by `App::run` to derive the initial `WindowConfig` sent to the
    /// helper.
    pub fn get_label(&self) -> &str {
        &self.label
    }
    pub fn get_title(&self) -> &str {
        &self.title
    }
    pub fn get_width(&self) -> f64 {
        self.width
    }
    pub fn get_height(&self) -> f64 {
        self.height
    }
    pub fn is_resizable(&self) -> bool {
        self.resizable
    }
}

impl Default for WindowBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// A centralized, thread-safe registry that keeps track of active native windows in the application framework.
/// Enables label-based window management, mimicking Tauri v2 and Electron registry architectures.
#[derive(Debug, Clone)]
pub struct WindowRegistry {
    windows: Arc<Mutex<HashMap<String, Arc<Window>>>>,
}

impl WindowRegistry {
    /// Creates a new empty window registry.
    pub fn new() -> Self {
        Self {
            windows: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Registers an active winit Window with its unique identifier label.
    pub fn register(&self, label: String, window: Arc<Window>) {
        if let Ok(mut map) = self.windows.lock() {
            map.insert(label, window);
        }
    }

    /// Unregisters a window by its label, releasing references cleanly on teardown.
    pub fn unregister(&self, label: &str) {
        if let Ok(mut map) = self.windows.lock() {
            map.remove(label);
        }
    }

    /// Retrieves a cloned reference to a registered window by its label.
    pub fn get(&self, label: &str) -> Option<Arc<Window>> {
        if let Ok(map) = self.windows.lock() {
            map.get(label).cloned()
        } else {
            None
        }
    }

    /// Retrieves a cloned reference to a registered window by its winit WindowId.
    pub fn get_by_id(&self, id: &winit::window::WindowId) -> Option<Arc<Window>> {
        if let Ok(map) = self.windows.lock() {
            map.values().find(|w| w.id() == *id).cloned()
        } else {
            None
        }
    }

    /// Lists the labels of all currently registered active windows.
    pub fn list_labels(&self) -> Vec<String> {
        if let Ok(map) = self.windows.lock() {
            map.keys().cloned().collect()
        } else {
            Vec::new()
        }
    }
}

impl Default for WindowRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_builder_label_and_defaults() {
        let builder = WindowBuilder::new()
            .label("my-custom-window")
            .title("Custom Title")
            .inner_size(1024.0, 768.0)
            .resizable(false);

        assert_eq!(builder.label, "my-custom-window");
        assert_eq!(builder.title, "Custom Title");
        assert_eq!(builder.width, 1024.0);
        assert_eq!(builder.height, 768.0);
        assert!(!builder.resizable);
    }

    #[test]
    fn test_window_registry_operations() {
        let registry = WindowRegistry::new();
        assert_eq!(registry.list_labels().len(), 0);

        // We can't easily construct a mock winit Window in a headless unit test,
        // but we can verify the API structure compiles and registry handles option mapping.
        assert!(registry.get("nonexistent").is_none());
    }
}
