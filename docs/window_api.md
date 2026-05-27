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

### G. Force Graceful Teardown (`window:close`)
Natively signals the multi-process engine mesh to tear down background task lists and terminate the desktop application gracefully.

```javascript
document.getElementById('close-btn').addEventListener('click', () => {
    window.ferrum.invoke('window:close');
});
```

---

## 4. How It Works Under the Hood

1.  **Direct Main-Thread Execution**: When a console packet with the `window:` namespace is parsed, the delegator bypasses the child-process IPC router completely to prevent routing latency.
2.  **Capability Filtering**: The payload is passed to `self.core.enforcer().verify_generic_permission(cmd)`. If the enforcer returns `false`, a rejected Promise containing a `"Permission denied"` string is returned immediately.
3.  **Winit Invocation**: The core issues thread-safe event loop execution calls straight onto `winit::window::Window`, which seamlessly signals the platform window manager.
