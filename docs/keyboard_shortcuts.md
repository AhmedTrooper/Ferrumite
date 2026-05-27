# Dynamic & Custom Keyboard Shortcuts in Ferrumite

Ferrumite features a highly extensible, OS-agnostic keyboard shortcut mapping engine. Instead of hardcoding keys in the core loop, developers can dynamically parse, register, and handle custom shortcut key combinations.

---

## The Shortcut Mapping API

The `AppBuilder` provides a public `.register_shortcut(pattern, action)` method. This lets you bind string-based key combos to framework behaviors or custom Rust callbacks.

### How to use it:

```rust
use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_api::shortcut::{ShortcutAction, ShortcutManager};

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    let window = WindowBuilder::new()
        .title("My App");

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // 1. Map standard framework actions
        .register_shortcut("Ctrl+R", ShortcutAction::Reload)
        .register_shortcut("Ctrl+W", ShortcutAction::Close)
        .register_shortcut("F11", ShortcutAction::ToggleFullscreen)
        // 2. Map custom hooks for your app logic
        .register_shortcut("Ctrl+Shift+D", ShortcutAction::Custom("toggle-dev-menu".to_string()))
        .build()
        .await?;

    app.run()
}
```

---

## Supported Key Pattern Syntax

Key patterns are parsed dynamically as `+` separated strings. Spaces are ignored.

### 1. Modifiers (Case-Insensitive)
*   **Control**: `Ctrl`, `Control`
*   **Shift**: `Shift`
*   **Alt**: `Alt`
*   **Meta / Logo / OS Key**: `Meta`, `Super`, `Cmd`, `Command`, `Logo`

### 2. Standard Keys
*   **Function Keys**: `F1` through `F12`
*   **Named Keys**: `Escape` (or `Esc`), `Enter` (or `Return`), `Tab`, `Space`, `Backspace`, `Delete` (or `Del`), `Insert` (or `Ins`), `Home`, `End`, `PageUp` (or `PgUp`), `PageDown` (or `PgDn`)
*   **Directional Arrows**: `ArrowUp` (or `Up`), `ArrowDown` (or `Down`), `ArrowLeft` (or `Left`), `ArrowRight` (or `Right`)
*   **Single Characters**: Any printable character like `A` through `Z`, `0` through `9`, etc. (e.g. `Ctrl+Shift+R` or `Ctrl+1`). Character patterns are matched **case-insensitively**.

---

## Action Configurations

The `ShortcutAction` enum defines what happens when the shortcut is triggered:

| Enum Variant | Action Effect |
| :--- | :--- |
| `ShortcutAction::Reload` | Forces the active webview page viewport to refresh. |
| `ShortcutAction::ToggleFullscreen` | Toggles the native window state between borderless fullscreen and standard window mode. |
| `ShortcutAction::ExitFullscreen` | Restores standard window mode if the window is currently in fullscreen. |
| `ShortcutAction::Close` | Shuts down the process mesh, terminates running sandboxes, and closes the application gracefully. |
| `ShortcutAction::Custom(String)` | Dispatches an asynchronous `"shortcut-triggered"` event carrying the custom tag to the WebView. |

---

## Dynamic Custom Shortcuts (WebView Dispatch)

When a developer registers a custom shortcut (either programmatically or via `ferrum.config.json`), the framework converts the physical keyboard press captured by `winit` on the OS window thread into a decoupled asynchronous event dispatched natively into the WebView:

1. **Config Registration (`ferrum.config.json`)**:
   ```json
   "shortcuts": {
     "Ctrl+Shift+T": "theme-randomize"
   }
   ```

2. **JavaScript Event Listener**:
   Subscribe to `'ferrum-event'` globally to intercept triggered custom shortcuts:
   ```javascript
   window.addEventListener("ferrum-event", (e) => {
       const { event, data } = e.detail;
       
       if (event === "shortcut-triggered") {
           console.log(`Action shortcut triggered: ${data.action}`);
           
           if (data.action === "theme-randomize") {
               // Perform dynamic UI animations or updates!
               randomizeTheme();
           }
       }
   });
   ```

---

## Default Built-in Shortcuts

If you do not register any custom shortcuts, Ferrumite automatically populates the `ShortcutManager` with these baseline developer ergonomics:

*   `F5` or `Ctrl+R` ➔ **Reload**
*   `F11` ➔ **ToggleFullscreen**
*   `Escape` ➔ **ExitFullscreen**
