// Inside /crates/ferrum-core/src/menu.rs

use muda::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu, accelerator::Accelerator};
use serde::{Deserialize, Serialize};

/// JSON-serialisable menu item tree node for building application menus.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MenuItemConfig {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub accelerator: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub predefined: Option<String>,
    #[serde(default)]
    pub children: Option<Vec<MenuItemConfig>>,
}

/// Construct a `muda::Menu` from a slice of [`MenuItemConfig`].
pub fn build_muda_menu(items: &[MenuItemConfig]) -> Result<Menu, String> {
    let menu = Menu::new();
    for item in items {
        if let Some(sub) = build_menu_item(item)? {
            let _ = menu.append(&*sub);
        }
    }
    Ok(menu)
}

fn build_menu_item(item: &MenuItemConfig) -> Result<Option<Box<dyn muda::IsMenuItem>>, String> {
    if let Some(predef) = &item.predefined {
        let text = item.label.as_deref();
        let p_item: Box<dyn muda::IsMenuItem> = match predef.to_lowercase().as_str() {
            "separator" => Box::new(PredefinedMenuItem::separator()),
            "undo" => Box::new(PredefinedMenuItem::undo(text)),
            "redo" => Box::new(PredefinedMenuItem::redo(text)),
            "cut" => Box::new(PredefinedMenuItem::cut(text)),
            "copy" => Box::new(PredefinedMenuItem::copy(text)),
            "paste" => Box::new(PredefinedMenuItem::paste(text)),
            "select_all" | "selectall" => Box::new(PredefinedMenuItem::select_all(text)),
            "minimize" => Box::new(PredefinedMenuItem::minimize(text)),
            "hide" => Box::new(PredefinedMenuItem::hide(text)),
            "hide_others" | "hideothers" => Box::new(PredefinedMenuItem::hide_others(text)),
            "show_all" | "showall" => Box::new(PredefinedMenuItem::show_all(text)),
            "quit" => Box::new(PredefinedMenuItem::quit(text)),
            "about" => Box::new(PredefinedMenuItem::about(text, None)),
            "close_window" | "closewindow" => Box::new(PredefinedMenuItem::close_window(text)),
            _ => Box::new(PredefinedMenuItem::separator()),
        };
        return Ok(Some(p_item));
    }

    if let Some(children) = &item.children {
        let label = item.label.as_deref().unwrap_or("Menu");
        let enabled = item.enabled.unwrap_or(true);
        let submenu = Submenu::new(label, enabled);
        for child in children {
            if let Some(c_item) = build_menu_item(child)? {
                let _ = submenu.append(&*c_item);
            }
        }
        return Ok(Some(Box::new(submenu)));
    }

    if let Some(checked) = item.checked {
        let id = item
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let label = item.label.as_deref().unwrap_or("");
        let enabled = item.enabled.unwrap_or(true);
        let accel = item
            .accelerator
            .as_deref()
            .and_then(|a| a.parse::<Accelerator>().ok());
        let check_item = CheckMenuItem::with_id(id, label, enabled, checked, accel);
        return Ok(Some(Box::new(check_item)));
    }

    let id = item
        .id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let label = item.label.as_deref().unwrap_or("");
    let enabled = item.enabled.unwrap_or(true);
    let accel = item
        .accelerator
        .as_deref()
        .and_then(|a| a.parse::<Accelerator>().ok());
    let m_item = MenuItem::with_id(id, label, enabled, accel);
    Ok(Some(Box::new(m_item)))
}

/// Returns a default macOS Edit menu structure so Undo/Redo/Cut/Copy/Paste/SelectAll work in text fields.
pub fn build_default_macos_edit_menu() -> Vec<MenuItemConfig> {
    vec![MenuItemConfig {
        id: None,
        label: Some("Edit".to_string()),
        accelerator: None,
        enabled: Some(true),
        checked: None,
        predefined: None,
        children: Some(vec![
            MenuItemConfig {
                predefined: Some("undo".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("redo".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("separator".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("cut".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("copy".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("paste".to_string()),
                ..Default::default()
            },
            MenuItemConfig {
                predefined: Some("select_all".to_string()),
                ..Default::default()
            },
        ]),
    }]
}

/// Attach a [`muda::Menu`] to a winit window or the macOS application menu bar.
pub fn attach_menu_to_window(_menu: &Menu, _window: &winit::window::Window) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = menu.init_for_nsapp();
    }
    #[cfg(target_os = "windows")]
    {
        use winit::raw_window_handle::HasWindowHandle;
        if let Ok(handle) = window.window_handle() {
            if let winit::raw_window_handle::RawWindowHandle::Win32(win32_handle) = handle.as_raw()
            {
                let hwnd = win32_handle.hwnd.get();
                let _ = menu.init_for_hwnd(hwnd as _);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // On GTK / Linux, muda initializes for GTK windows when present.
        // We use init_for_nsapp on macOS and init_for_hwnd on Windows;
        // GTK window attachment is supported when a GTK handle is initialized.
    }
    Ok(())
}
