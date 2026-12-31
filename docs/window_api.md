# Capability-Based Window Control API

Ferrumite features a secure, declarative window manipulation API that maps physical `winit` OS window actions directly to the guest WebView viewport. To prevent malicious guest scripts from hijacking the user's host environment (e.g. freezing the window or initiating unauthorized fullscreen lockouts), **all window commands are strictly governed by the centralized configuration engine using capability permissions**.

---

## 1. Declaring Window Permissions (`ferrum.config.json`)

To authorize specific window commands for a guest application, register the corresponding permission identifier under `permissions.rules` in your `ferrum.config.json` file.

### Simple Configuration Example:
```json
{
  "permissions": {
    "rules": [
      {
        "identifier": "window:drag"
      },
      {
        "identifier": "window:minimize"
      },
      {
        "identifier": "window:close"
      }
    ]
  }
}
```

If a guest script attempts to execute a command that is not explicitly registered in the configuration (e.g. attempting to close the window without having the `"window:close"` identifier), the enforcer aborts the action instantly and rejects the frontend invoke Promise.

### Multi-Window Array Configuration:
Instead of a single window, developers can configure an array of initial windows to be spawned at startup under the `"windows"` key, similar to Tauri's configuration format. If this array is specified and not empty, the framework will dynamically instantiate all of them at boot. If it is omitted or empty, it will gracefully fall back to the legacy single `"window"` block:

```json
{
  "windows": [
    {
      "label": "main",
      "title": "Ferrumite Main",
      "width": 1024,
      "height": 768,
      "resizable": true,
      "visible": true,
      "decorations": true,
      "transparent": false,
      "fullscreen": false,
      "html_path": "ui/index.html"
    },
    {
      "label": "settings",
      "title": "Settings",
      "width": 600,
      "height": 450,
      "resizable": false,
      "visible": true,
      "decorations": true,
      "transparent": false,
      "fullscreen": false,
      "html_path": "ui/index.html"
    }
  ]
}
```

*   **Wildcard Authorization**: To allow all window commands globally, developers can register a single `"window:all"` rule.

---

## 2. Exposing Frameless Styles (`ferrum.config.json`)

To build high-end custom titlebars (similar to modern premium native platforms), configure the native frame decorations to be hidden and enable transparency channels:

```json
{
  "window": {
    "title": "My Custom App",
    "decorations": false,
    "transparent": true
  }
}
```

---

## 3. JavaScript Interface Reference

All window manipulation actions are routed asynchronously via standard `Promise` interfaces using `window.ferrum.invoke`.

### A. Drag-to-Move (`window:drag`)
Initiates OS-level drag manipulation on the window. Hook this event to the `mousedown` handler of your custom titlebar.

```javascript
document.getElementById('my-titlebar').addEventListener('mousedown', (e) => {
    // Avoid triggering drag when clicking on button controls
    if (e.target.tagName !== 'BUTTON' && window.ferrum) {
        window.ferrum.invoke('window:drag');
    }
});
```

### B. Minimize Window (`window:minimize`)
Minimizes the window viewport down to the desktop taskbar.
*   **Arguments**: `{ minimized: boolean }` (defaults to `true`)

```javascript
window.ferrum.invoke('window:minimize', { minimized: true });
```

### C. Maximize Window (`window:maximize`)
Toggles the maximized/fullscreen restoration scaling.
*   **Arguments** *(Optional)*: `{ maximized: boolean }`
*   **Smart Toggling**: If no `{ maximized }` parameter is passed, the framework automatically queries the OS window state and **toggles** maximize/restore, returning the new maximized status (`true` or `false`) to the resolved Promise.

```javascript
// Automatically toggles maximize state!
window.ferrum.invoke('window:maximize');

// Or force a specific state
window.ferrum.invoke('window:maximize', { maximized: true });
```

### D. Dynamically Set Title (`window:set_title`)
Overrides the text displayed on the active taskbar indicator.
*   **Arguments**: `{ title: string }`

```javascript
window.ferrum.invoke('window:set_title', { title: "New Viewport Title" });
```

### E. Borderless Fullscreen (`window:set_fullscreen`)
Toggles the window between borderless fullscreen and windowed mode.
*   **Arguments** *(Optional)*: `{ fullscreen: boolean }`
*   **Smart Toggling**: If no `{ fullscreen }` parameter is passed, the framework automatically queries the active state and **toggles** fullscreen, returning the new state (`true` or `false`) to the resolved Promise.

```javascript
// Automatically toggles fullscreen state!
window.ferrum.invoke('window:set_fullscreen');
```

### F. Resize Window Dimensions (`window:resize`)
Triggers logical layout adjustments on the host window thread.
*   **Arguments**: `{ width: number, height: number }`

```javascript
window.ferrum.invoke('window:resize', { width: 1280, height: 720 });
```

### G. Programmatic Window Presentation (`window:show` / `window:hide`)
Shows or hides the physical window viewport programmatically.

```javascript
// Hides the active viewport instantly (e.g., to run a background tray state)
window.ferrum.invoke('window:hide');

// Reveals the window context dynamically on trigger events
window.ferrum.invoke('window:show');
```

### H. Bring Window to Focus (`window:focus`)
Forces the host window viewport to grab the active OS window focus dynamically.

```javascript
window.ferrum.invoke('window:focus');
```

### I. Check Window Visibility Status (`window:is_visible`)
Queries the platform window manager for the current visibility state, returning a boolean `true` or `false` to the resolved Promise.

```javascript
const visible = await window.ferrum.invoke('window:is_visible');
console.log("Is active viewport visible?", visible);
```

### J. Close Window (`window:close`)
Closes an active window. By default, if no arguments are passed, the calling window itself will close.
*   **Arguments** *(Optional)*: `{ label: string }`
*   **Application Exit**: When all active windows are closed, the engine terminates and exits gracefully.

```javascript
// Closes the current active window executing the script
window.ferrum.invoke('window:close');

// Closes another window in the background by its label
window.ferrum.invoke('window:close', { label: 'settings' });
```

### K. Spawn Dynamic Window (`window:create`)
Spawns a new native window viewport dynamically at runtime.

*   **Arguments**:
    *   `label`: `string` - Unique identifier for the window viewport.
    *   `title`: `string` - OS window title.
    *   `width`: `number` (Logical pixels) - Initial window width (default `800.0`).
    *   `height`: `number` (Logical pixels) - Initial window height (default `600.0`).
    *   `html_path`: `string` - Relative path to the HTML source file.
    *   `decorations` / `decoration`: `boolean` - Show/hide native OS titlebars and borders. **Defaults to `true`** (renders native titlebar).
    *   `transparent`: `boolean` - Controls window transparency. Defaults to `false`.
    *   `resizable`: `boolean` - Controls whether window size can be adjusted. Defaults to `true`.
    *   `fullscreen`: `boolean` - Controls whether the window spawns in borderless fullscreen. Defaults to `false`.

#### Automated Layout Adaptability
When `decorations` is `true` (either explicitly passed or by default), the injected API automatically detects this and adjusts the DOM layout for convenience:
1. It hides any elements with `id="custom-titlebar"`.
2. It sets `document.body.style.paddingTop = "0px"`, seamlessly adapting the page structure to fit standard native titlebar window layout styles.

#### Layered Priority Resolution Matrix
To provide optimal developer controls, the framework resolves all window options (e.g. `decorations`, `transparent`, `resizable`, `width`, `height`, `title`, `html_path`) using a 3-layered priority cascading system:

1. **Priority 1 (Local dynamic JS invocation overrides)**: If an argument is explicitly specified in the `window:create` JS API call, it takes absolute precedence. This allows developers context-aware runtime control.
2. **Priority 2 (Static `ferrum.config.json` declarations)**: If omitted from the JS API call, the engine checks if the window's matching label exists inside the `windows` array in `ferrum.config.json`.
3. **Priority 3 (Global system defaults)**: If omitted from both the programmatic API call and the static JSON config, the engine cascades down to safe fallback framework defaults (e.g. `decorations = true`, `transparent = false`, `resizable = true`, `width = 800.0`, `height = 600.0`).

```javascript
window.ferrum.invoke('window:create', {
    label: 'settings',
    title: 'Settings Dialog',
    width: 600,
    height: 450,
    html_path: 'ui/index.html',
    decorations: true,     // Default is true; will show native OS title bar and hide '#custom-titlebar'
    transparent: false,
    resizable: true,
    fullscreen: false
});
```

### L. Always On Top (`window:always_on_top`)
Pins the window to always display above other windows.
*   **Arguments**: `{ always_on_top: boolean }`

```javascript
window.ferrum.invoke('window:always_on_top', { always_on_top: true });
```

### M. Set Window Icon (`window:set_icon`)
Changes the window icon at runtime using a file path or raw RGBA bytes.
*   **Arguments**: `{ path: string }` or `{ rgba: number[], width: number, height: number }`

```javascript
window.ferrum.invoke('window:set_icon', { path: "assets/icon.png" });
```

### N. Set Window Theme (`window:set_theme`)
Overrides the OS window theme (light/dark) for the window decorations.
*   **Arguments**: `{ theme: 'light' | 'dark' | 'system' | null }`

```javascript
window.ferrum.invoke('window:set_theme', { theme: "dark" });
```

### O. Get Window Position (`window:get_position`)
Retrieves the outer position of the window on the screen.

```javascript
const pos = await window.ferrum.invoke('window:get_position');
console.log("X:", pos.x, "Y:", pos.y);
```

### P. Get Window Size (`window:get_size`)
Retrieves the outer size of the window in logical pixels.

```javascript
const size = await window.ferrum.invoke('window:get_size');
console.log("Width:", size.width, "Height:", size.height);
```

---

## 4. Multi-Window Viewport Navigation Patterns

Using the dynamic create and close APIs, developers can achieve two major desktop viewport navigation flows:

### Pattern A: "Both Active" Mode (Multiple viewports open concurrently)
Spawns a secondary window (like a settings modal or dashboard view) while keeping the original window fully active in the background.

```javascript
// Click handler to open a settings pane next to the main window
document.getElementById('open-settings-btn').addEventListener('click', () => {
    window.ferrum.invoke('window:create', {
        label: 'settings',
        title: 'Settings',
        width: 600,
        height: 450,
        html_path: 'ui/index.html'
    });
});
```

### Pattern B: "Closing Current / Replacing" Mode (Transitioning from screen to screen)
Splits or removes the current active viewport and transitions the user to a completely fresh window view, ensuring zero residual resource overhead from the previous viewport.

```javascript
// Spawn the new screen, and upon successful creation, close the current screen
document.getElementById('transition-btn').addEventListener('click', () => {
    window.ferrum.invoke('window:create', {
        label: 'dashboard',
        title: 'User Dashboard',
        width: 1280,
        height: 800,
        html_path: 'ui/index.html'
    }).then(() => {
        // Safe to close the current transition/loading window now
        window.ferrum.invoke('window:close');
    });
});
```

---

## 4. How It Works Under the Hood

1.  **Resource-Loader Invoke Interception**: When JS calls `window.ferrum.invoke('window:...', args)`, the shim issues a locked `POST http://ferrum.invoke/?payload=...` request intercepted by `app_process.rs::load_web_resource` (validated via `invoke_transport::decode_request` and `security_policy::is_ipc_origin_permitted`), then forwards an `InvokeCommand` IPC packet to the Main process.
2.  **Capability Filtering in Main**: Main checks `enforcer().verify_caller_permission(...)` / `verify_generic_permission(cmd)`. If denied, Main returns a rejected `CommandResponse` with `"Permission denied"` immediately.
3.  **App Helper `winit` Execution**: If authorized, Main dispatches a `WindowCommand` (or `WindowCreate`) IPC packet back to `ferrum-helper --type=app`, which executes the window operation on the `winit` event-loop thread.

---

## 5. Rust-Side Window Registry & Custom Labeling API

To allow developers to identify, track, and manipulate multiple active window viewports programmatically, Ferrumite features a thread-safe registry mapping custom string **labels** directly to their active native `winit` window instances (mimicking the window registry topologies in Tauri v2 and Electron).

### A. Spawning a Window with a Custom Label

Configure a unique label on the `WindowBuilder` before booting the application context (defaults to `"main"`):

```rust
use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    // 1. Configure the window builder with a custom label
    let settings_window = WindowBuilder::new()
        .label("settings-view")
        .title("Settings Viewport")
        .inner_size(600.0, 400.0);

    let app = App::builder()
        .with_window(settings_window)
        .html_path("ui/settings.html")
        .build()
        .await?;

    app.run()
}
```

### B. Querying Registered Windows in Rust

You can dynamically lookup any active window instance by its label using the `App` handle from command handlers or external threads:

```rust
// Retrieve a cloned thread-safe reference to the Settings window
if let Some(window) = app.get_window("settings-view") {
    // Directly mutate or manipulate winit Window properties in Rust:
    window.set_resizable(true);
}
```

### C. Listing All Active Windows

To inspect or audit active window labels tracking cleanly inside the framework:

```rust
let active_labels = app.list_windows();
println!("Currently tracking {} active windows: {:?}", active_labels.len(), active_labels);
```

### D. Under the Hood: Multi-Viewport Event Routing

To support multiple concurrent active windows and viewports, the `AppRunner`'s `winit` event loop dynamically routes events:
1. **WindowId Extraction**: On every event (e.g. `RedrawRequested`, `Resized`, `CursorMoved`, `KeyboardInput`), the runner extracts the incoming winit `WindowId`.
2. **Context Resolution**: The runner performs a lookup against its internal registry maps (`webviews`, `rendering_contexts`, `window_bridges`) to retrieve the exact `WebView` viewport and GPU context matching that window.
3. **Targeted Dispatch**: Events are dispatched specifically to the targeted WebView, ensuring complete isolation and zero layout or input crossover between multiple open window viewports.
