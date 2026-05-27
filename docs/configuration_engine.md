# Centralized Configuration Engine (`ferrum.config.json`)

Ferrumite features a unified, centralized JSON configuration model similar to `tauri.config.json` and `electron.config`. This lets you configure baseline window attributes, define capability-based access lists, and map shortcuts dynamically from a single configuration file without recompiling your Rust application.

---

## Configuration File Structure

Create a `ferrum.config.json` file in the root directory of your project. If this file is missing, Ferrumite automatically falls back to secure, sensible frame defaults.

### Configuration Schema Example:

```json
{
  "app": {
    "name": "My Desktop App",
    "version": "1.0.0"
  },
  "window": {
    "title": "My Application View",
    "width": 1024,
    "height": 768,
    "resizable": true,
    "visible": false,
    "decorations": true,
    "transparent": false,
    "fullscreen": false
  },
  "shortcuts": {
    "F5": "Reload",
    "Ctrl+R": "Reload",
    "F11": "ToggleFullscreen",
    "Escape": "ExitFullscreen",
    "Ctrl+W": "Close",
    "Ctrl+Shift+T": "custom-action-string"
  },
  "permissions": {
    "rules": [
      {
        "identifier": "fs:read",
        "allow": ["$APP_DATA/*", "/tmp/ferrumite"],
        "deny": [{"path": "$APP_DATA/secret.key"}]
      },
      {
        "identifier": "network:fetch",
        "allow": ["https://*.github.com", {"url": "https://api.ferrumite.dev", "methods": ["GET", "POST"]}]
      }
    ]
  }
}
```

---

## Eliminating the "White-Flash" Boot Stutter

One of the most persistent visual bugs in modern hybrid frameworks (like Electron/Tauri) is the "white flash" that occurs when a native window is spawned before its heavy HTML/JS DOM content is ready. 

Ferrumite resolves this natively inside the layout core using **First-Frame Auto-Reveal**:

1.  **Configure Hidden Start**: Set `"visible": false` under the `"window"` attribute block in `ferrum.config.json`.
2.  **Silent Background Bootstrap**: The native `winit` window spawns completely hidden, allowing Servo to initialize, read preloaded scripts/CSS, compile shaders, and perform layout calculations silently in the background.
3.  **Reveal on First Rendered Frame**: The moment Servo's `WebViewDelegate` notifies the engine that the first frame buffer is ready (`notify_new_frame_ready`), Ferrumite programmatically forces the window to reveal itself and focus.
4.  **Result**: The user sees a fully rendered, styled UI instantly, with **zero visual white flashes or layout jumps**.

---

## Central Configuration Properties

### 1. `window` Customizations
*   `title` (String): The text drawn on the title bar of the native window.
*   `width` / `height` (f64): The initial physical dimensions of the window.
*   `resizable` (Boolean): Enables or disables window sizing handles.
*   `visible` (Boolean): If `true`, displays window instantly on startup. If `false`, enables silent background bootstrap.
*   `decorations` (Boolean): If `false`, disables title bar and window borders (frameless window).
*   `transparent` (Boolean): Enables translucent rendering channels (supported on compatible compositor layers).
*   `fullscreen` (Boolean): Spawns the window in borderless fullscreen mode.

### 2. `shortcuts` Dynamic Bindings
Maps keyboard combinations to core `ShortcutAction` behaviors. All parsed shortcuts are registered case-insensitively.
*   `Reload`: Refreshes the active WebView viewport.
*   `ToggleFullscreen`: Switches the viewport layout between fullscreen and window mode.
*   `ExitFullscreen`: Restores standard mode if in fullscreen.
*   `Close`: Gracefully terminates processes and sandboxes.
*   `Any custom string`: Dispatches a custom tag back to your app event listener.

### 3. `permissions` Object-Based Capability Access Lists
Secures worker plugins by declaring structured, object-based/buffer-ready rules (fully aligned with Tauri v2 capability architectures). 

Each rule contains:
*   `identifier` (String): Unique permission identifier (e.g. `fs:read`, `network:fetch`).
*   `allow` (Array): A list of allowed target boundaries. Elements can be:
    *   **Simple Strings**: Standard wildcard rules (e.g., `"$APP_DATA/*"`, `"https://*.github.com"`).
    *   **Detailed Objects**: Key-value constraint dictionaries containing precise paths, HTTP method restrictions, or specific ports (e.g., `{"url": "https://api.ferrumite.dev", "methods": ["GET", "POST"]}`).
*   `deny` (Array): A list of explicitly blocked boundaries, overriding any overlapping `allow` rules for granular safety controls (e.g., blocking `"$APP_DATA/secret.key"` while allowing everything else in `$APP_DATA`).

---

## Dynamic Path Verification in the WASM Sandbox

The Centralized Capability Enforcer (`CentralizedCapabilityEnforcer`) dynamically protects filesystem assets inside sandboxed WASM Plugin Hosts:

1.  **Default Deny**: If a plugin attempts to invoke an `fs:` command not explicitly registered or matching an `allow` rule, it fails closed immediately.
2.  **Deny-Overrides-Allow**: Deny rules are strictly scrutinized before allowed entries. For instance, blocking `"$APP_DATA/secret.key"` while allowing everything else under `"$APP_DATA/*"` is guaranteed to abort leaks.
3.  **Variable Expansion**: Key variables like `$APP_DATA` expand dynamically to system-appropriate directory paths (e.g. `~/.local/share/ferrumite` on Linux).
4.  **Glob Wildcards**: Pattern components automatically match target paths recursively using standard globbing patterns (`*`).
